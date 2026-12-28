use jarvis::storage::{SqliteStore, Task};
use rusqlite::Connection;
use std::fs;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::Path;
use std::process::Command;

fn run(action: &str, paths: &[&Path], success: bool) -> String {
    let out = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .arg(action)
        .args(paths)
        .output()
        .unwrap();
    let msg = String::from_utf8([out.stdout, out.stderr].concat()).unwrap();
    assert!(!msg.contains("DO_NOT_LOG"));
    assert_eq!(out.status.success(), success, "{action}: {msg}");
    msg
}

#[test]
fn private_setup_is_inert_and_doctor_never_fixes_or_migrates() {
    let root = std::env::temp_dir().join(format!("jarvis-setup-{}", std::process::id()));
    run("setup", &[&root], true);
    let worker = root.join("worker.json");
    let db = root.join("jarvis.sqlite3");
    let original = fs::read(&worker).unwrap();
    let config: serde_json::Value = serde_json::from_slice(&original).unwrap();
    assert_eq!(config["owners"], serde_json::json!([]));
    assert_eq!(
        config["store"],
        root.canonicalize().unwrap().to_str().unwrap()
    );
    for path in [
        &worker,
        &root.join("local-only"),
        &db,
        &root.join("memory.sqlite3"),
    ] {
        assert_eq!(path.metadata().unwrap().mode() & 0o077, 0);
    }
    let usage = SqliteStore::open(&root).unwrap().center_usage().unwrap();
    assert_eq!(usage["tool"]["limit"], 0);
    run("setup", &[&root], false);
    run("doctor", &[&root], true);
    fs::set_permissions(&worker, fs::Permissions::from_mode(0o644)).unwrap();
    run("doctor", &[&root], false);
    assert_eq!(worker.metadata().unwrap().mode() & 0o777, 0o644);
    fs::remove_file(&worker).unwrap();
    symlink(&db, &worker).unwrap();
    run("doctor", &[&root], false);
    fs::remove_file(&worker).unwrap();
    fs::write(&worker, br#"{"store":"DO_NOT_LOG","owners":[]}"#).unwrap();
    fs::set_permissions(&worker, fs::Permissions::from_mode(0o600)).unwrap();
    run("doctor", &[&root], false);
    fs::write(&worker, original).unwrap();
    let sql = Connection::open(&db).unwrap();
    sql.execute_batch("PRAGMA user_version=999").unwrap();
    run("doctor", &[&root], false);
    run("migrate", &[&root], false);
    assert_eq!(
        sql.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        999
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn malformed_memory_backup_does_not_block_the_first_valid_backup() {
    let root = std::env::temp_dir().join(format!("jarvis-bad-backup-{}", std::process::id()));
    run("setup", &[&root], true);
    let backup = Path::new("backup");
    run("memory", &[backup, &root, Path::new("extra")], false);
    assert!(!root.join("memory.recovery").exists());
    run("memory", &[backup, &root], true);
    run("doctor", &[&root], true);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn doctor_rejects_an_incomplete_memory_journal_without_repairing_it() {
    let root = std::env::temp_dir().join(format!("jarvis-incomplete-{}", std::process::id()));
    run("setup", &[&root], true);
    run("memory", &[Path::new("backup"), &root], true);
    run("doctor", &[&root], true);
    let journal = Connection::open(root.join("memory.recovery")).unwrap();
    journal.execute_batch("DROP TABLE saved").unwrap();
    assert!(run("doctor", &[&root], false).contains("check_memory"));
    assert!(journal.prepare("SELECT * FROM saved").is_err());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rolling_memory_recovery_keeps_private_modes_under_a_normal_login_umask() {
    use std::os::unix::process::CommandExt;
    let root = std::env::temp_dir().join(format!("jarvis-rolling-{}", std::process::id()));
    run("setup", &[&root], true);
    let memory = |op: &str, extra: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_jarvis"));
        cmd.args(["memory", op]).arg(&root).args(extra);
        unsafe {
            cmd.pre_exec(|| {
                libc::umask(0o022);
                Ok(())
            });
        }
        let result = cmd.output().unwrap();
        assert!(result.status.success());
        result.stdout
    };
    memory("alias", &["alpha", "station"]);
    let receipt: serde_json::Value = serde_json::from_slice(&memory("backup", &[])).unwrap();
    run("doctor", &[&root], true);
    fs::remove_file(root.join("memory.sqlite3")).unwrap();
    run("doctor", &[&root], false);
    memory("restore", &[receipt["digest"].as_str().unwrap()]);
    run("doctor", &[&root], true);
    memory("search", &["station", "retained"]);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn restore_only_accepts_pending_core_snapshots_and_never_replaces_a_workspace() {
    let parent = std::env::temp_dir().join(format!("jarvis-rescue-{}", std::process::id()));
    fs::create_dir(&parent).unwrap();
    let root = parent.join("work");
    let saved = parent.join("snapshot");
    let copy = parent.join("copy");
    run("setup", &[&root], true);
    let mut store = SqliteStore::open(&root).unwrap();
    let task = Task {
        id: "old".into(),
        version: 1,
        title: "DO_NOT_LOG".into(),
    };
    store.create_task(&task, "created", &[]).unwrap();
    store.enqueue_task("old", "mock/item").unwrap();
    drop(store);
    run("restore", &[&root, &copy], false);
    assert!(!copy.exists());
    run("backup", &[&root, &saved], true);
    run("backup", &[&root, &saved], false);
    run("restore", &[&saved, &root], false);
    run("restore", &[&saved, &copy], true);
    assert!(!saved.join("worker.json").exists());
    assert!(copy.join("local-only").exists());
    assert!(run("doctor", &[&copy], false).contains("reconciliation_required"));
    let restored = SqliteStore::open(&copy).unwrap();
    assert_eq!(restored.task("old").unwrap(), Some(task));
    assert_eq!(restored.events("old").unwrap()[0], "created");
    let db = Connection::open(copy.join("jarvis.sqlite3")).unwrap();
    let held: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM task_restore_quarantine WHERE task_id='old')",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(held);
    run("doctor", &[&root], true);
    fs::remove_dir_all(parent).unwrap();
}
