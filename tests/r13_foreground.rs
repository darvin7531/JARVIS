use jarvis::storage::{SqliteStore, StorageError, Task};
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

#[test]
fn voice_is_exclusive_workspace_local_and_released_without_destructors() {
    if let Some(root) = std::env::var_os("JARVIS_TEST_VOICE_OWNER") {
        let _turn = SqliteStore::voice_foreground(Path::new(&root)).unwrap();
        std::process::exit(42);
    }
    let root = std::env::temp_dir().join(format!("jarvis-voice-lock-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    let other = SqliteStore::create(&root.join("other")).unwrap();
    let lock = root.join("voice.lock");
    assert!(!store.foreground_pending().unwrap());
    assert!(!lock.exists());
    let turn = SqliteStore::voice_foreground(&root).unwrap();
    let mode = fs::metadata(&lock).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert!(store.foreground_pending().unwrap());
    assert!(!other.foreground_pending().unwrap());
    assert!(matches!(
        SqliteStore::voice_foreground(&root),
        Err(StorageError::Busy)
    ));
    assert!(!store
        .admit_consolidation(&"a".repeat(64), || panic!("reduced during voice"))
        .unwrap());
    assert!(store.queue_status().unwrap().is_empty());
    store
        .create_task(
            &Task {
                id: "background".into(),
                version: 1,
                title: "background".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    store.enqueue_task("background", "mock/item").unwrap();
    assert!(store.claim_inference_task("background").unwrap().is_none());
    drop(turn);
    assert!(!store.foreground_pending().unwrap());
    let status = Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "voice_is_exclusive_workspace_local_and_released_without_destructors",
        ])
        .env("JARVIS_TEST_VOICE_OWNER", &root)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(42));
    assert!(!store.foreground_pending().unwrap());
    drop(SqliteStore::voice_foreground(&root).unwrap());
    assert!(store.claim_inference_task("background").unwrap().is_some());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn unsafe_lock_entries_fail_closed() {
    let root = std::env::temp_dir().join(format!("jarvis-voice-path-{}", std::process::id()));
    let store = SqliteStore::create(&root).unwrap();
    let alias = root.join("alias");
    symlink(&root, &alias).unwrap();
    assert!(SqliteStore::voice_foreground(&alias).is_err());
    let lock = root.join("voice.lock");
    let target = root.join("target");
    fs::write(&target, b"unchanged").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    symlink(&target, &lock).unwrap();
    let denied = || {
        assert!(SqliteStore::voice_foreground(&root).is_err());
        assert!(store.foreground_pending().is_err());
    };
    denied();
    fs::remove_file(&lock).unwrap();
    fs::hard_link(&target, &lock).unwrap();
    denied();
    fs::remove_file(&lock).unwrap();
    fs::write(&lock, []).unwrap();
    fs::set_permissions(&lock, fs::Permissions::from_mode(0o644)).unwrap();
    denied();
    assert_eq!(fs::read(target).unwrap(), b"unchanged");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn x09_voice_during_dream_preserves_checkpoint_and_defers_inference() {
    let root = std::env::temp_dir().join(format!("jarvis-voice-dream-{}", std::process::id()));
    let store = SqliteStore::create(&root).unwrap();
    let memory = |op: &str, args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["memory", op])
            .arg(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        if out.stdout.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&out.stdout).unwrap()
        }
    };
    memory("init", &[]);
    for (host, alias) in [("alpha", "one"), ("beta", "two")] {
        memory("alias", &[host, alias]);
        memory("persona", &[host, "enable"]);
    }
    for rev in ["1", "2"] {
        memory(
            "persona",
            &["alpha", "feedback", rev, "detail", "brief", "positive"],
        );
    }
    let checkpoint = |host: &str| memory("persona", &[host, "checkpoint"]);
    let model = root.join("model.json");
    let config = root.join("worker.json");
    let profile = json!({
        "models":[{"name":"local","tier":"t1","capabilities":["text"],"allowed_data":["internal"],
            "trusted_local":true,"trusted_no_truncation":true,"port":1}],
        "budget":{"workspace":root,"limit_tokens":1000,"max_input_tokens":512}
    });
    fs::write(&model, profile.to_string()).unwrap();
    let worker = json!({"store":root,"owners":[],"consolidate":["beta","alpha"],
        "reflection_model":model});
    fs::write(&config, worker.to_string()).unwrap();
    let mut idle = Command::new(env!("CARGO_BIN_EXE_jarvis"));
    idle.args(["worker", "--once", "--config"]).arg(&config);
    assert!(idle.status().unwrap().success());
    let first = checkpoint("beta");
    assert_eq!(first["revision"], 1);
    assert!(checkpoint("alpha").is_null());

    // Hold the memory commit after queue close, before the worker can dispatch reflection.
    let reader = rusqlite::Connection::open(root.join("memory.sqlite3")).unwrap();
    reader
        .execute_batch("BEGIN; SELECT * FROM persona_checkpoint;")
        .unwrap();
    let mut child = idle.spawn().unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    while store.queue_status().unwrap() != [(String::from("closed"), 2)] {
        assert!(child.try_wait().unwrap().is_none());
        assert!(Instant::now() < deadline, "dream did not close its claim");
        std::thread::sleep(Duration::from_millis(5));
    }
    let turn = SqliteStore::voice_foreground(&root).unwrap();
    reader.execute_batch("ROLLBACK").unwrap();
    assert!(child.wait().unwrap().success());
    let saved = checkpoint("alpha");
    assert_eq!(saved["revision"], 3);
    assert_eq!(saved["suggestions"]["detail"], "brief");
    assert_eq!(saved["reflection"], "deferred");
    assert_eq!(checkpoint("beta"), first);
    assert!(store.pending_inference().unwrap().is_empty());
    memory("persona", &["beta", "set", "1", "language", "ru"]);
    let policy = root.join("proactive.json");
    let rules = json!({"rules":[{"id":"sleep","budget":1,
        "trigger":{"kind":"schedule","at_ms":1},"action":{"kind":"dream","host":"beta"}}]});
    fs::write(&policy, rules.to_string()).unwrap();
    fs::set_permissions(policy, fs::Permissions::from_mode(0o600)).unwrap();
    let tick = || {
        let out = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["proactive", "tick"])
            .arg(&root)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    assert_eq!(tick()["status"], "foreground");
    assert!(idle.status().unwrap().success());
    assert_eq!(checkpoint("alpha"), saved);
    assert!(checkpoint("beta").is_null());
    assert_eq!(store.queue_status().unwrap(), [(String::from("closed"), 2)]);
    drop(turn);
    assert!(idle.status().unwrap().success());
    assert_eq!(checkpoint("beta")["preferences"]["language"], "ru");
    assert_eq!(tick()["status"], "consolidated");
    assert_eq!(checkpoint("alpha"), saved);
    assert_eq!(store.queue_status().unwrap(), [(String::from("closed"), 3)]);
    fs::remove_dir_all(root).unwrap();
}
