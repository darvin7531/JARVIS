use serde_json::{json, Value};
use std::process::Command;

#[test]
fn preferences_require_consent_and_owner_resolution_across_restarts() {
    let root = std::env::temp_dir().join(format!("jarvis-persona-{}", std::process::id()));
    let call = |action: &str, args: &[&str], ok: bool| {
        let out = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["memory", action])
            .arg(&root)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.success(), ok, "{args:?}: {out:?}");
        if ok && !out.stdout.is_empty() {
            serde_json::from_slice::<Value>(&out.stdout).unwrap()
        } else {
            Value::Null
        }
    };
    let mut store = jarvis::storage::SqliteStore::create(&root).unwrap();
    let config = root.join("worker.json");
    std::fs::write(
        &config,
        json!({"store":root,"owners":[],"consolidate":["one","two"]}).to_string(),
    )
    .unwrap();
    let idle = || {
        let output = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["worker", "--once", "--config"])
            .arg(&config)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    call("init", &[], true);
    call("alias", &["alpha", "one"], true);
    call("alias", &["beta", "two"], true);
    let remote = root.join("remote.json");
    let model = json!({"name":"remote","tier":"t1","capabilities":["text"],
        "allowed_data":["public"],"trusted_no_truncation":true,"port":1});
    let mut local = model.clone();
    local["name"] = json!("local");
    local["trusted_local"] = json!(true);
    std::fs::write(&remote, json!({"models":[local,model]}).to_string()).unwrap();
    let denied = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["chat", "--config"])
        .arg(&remote)
        .args(["--persona", "one", "hello"])
        .output()
        .unwrap();
    assert!(!denied.status.success());
    assert_eq!(denied.stderr, b"{\"error\":\"data_not_allowed\"}\n");
    let run = |args: &[&str]| call("persona", &[&["one"][..], args].concat(), true);
    assert_eq!(run(&["show"])["enabled"], false);
    call("persona", &["one", "set", "0", "detail", "brief"], false);
    run(&["enable"]);
    call("persona", &["one", "set", "1", "policy", "allow"], false);
    run(&["feedback", "1", "detail", "brief", "positive"]);
    assert_eq!(run(&["consolidate"])["suggestions"], json!({}));
    run(&["feedback", "2", "detail", "brief", "positive"]);
    let report = run(&["consolidate"]);
    assert_eq!(report["suggestions"]["detail"], "brief");
    assert_eq!(run(&["consolidate"]), report);
    assert_eq!(run(&["context"])["preferences"], json!({}));
    store
        .create_task(
            &jarvis::storage::Task {
                id: "primary".into(),
                version: 1,
                title: "primary".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    store.enqueue_task("primary", "mock/item").unwrap();
    store.set_task_policy("primary", None, true, 0).unwrap();
    idle();
    assert_eq!(run(&["checkpoint"]), Value::Null);
    store.queue_cancel("primary", 1).unwrap();
    call("persona", &["two", "enable"], true);
    idle();
    assert_eq!(run(&["checkpoint"]), report);
    assert_eq!(call("persona", &["two", "checkpoint"], true), Value::Null);
    idle();
    idle();
    assert_eq!(call("persona", &["two", "checkpoint"], true)["revision"], 1);
    assert!(store
        .queue_status()
        .unwrap()
        .contains(&("closed".into(), 2)));
    call("persona", &["two", "disable"], true);
    idle();
    assert_eq!(call("persona", &["two", "checkpoint"], true), Value::Null);
    let reflection = root.join("reflection.json");
    std::fs::write(
        &reflection,
        json!({"store":root,"owners":[],"consolidate":["one"],"reflection_model":remote})
            .to_string(),
    )
    .unwrap();
    let rejected = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["worker", "--once", "--config"])
        .arg(&reflection)
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert_eq!(run(&["checkpoint"]), report);
    run(&["set", "3", "detail", "brief"]);
    assert_eq!(run(&["checkpoint"]), Value::Null);
    let context = call("persona", &["alpha", "context"], true);
    assert_eq!(context["preferences"]["detail"], "brief");
    assert_eq!(call("persona", &["two", "context"], true), Value::Null);
    let current = run(&["context", "detail", "detailed"]);
    assert_eq!(current["preferences"]["detail"], "detailed");
    assert_eq!(run(&["context"]), context);
    run(&["feedback", "4", "detail", "brief", "negative"]);
    assert_eq!(run(&["context"])["preferences"], json!({}));
    assert_eq!(run(&["consolidate"])["conflicts"], json!(["detail"]));
    call("persona", &["one", "set", "4", "detail", "brief"], false);
    run(&["set", "5", "detail", "detailed"]);
    assert_eq!(run(&["consolidate"])["conflicts"], json!([]));
    assert_eq!(run(&["context"])["preferences"]["detail"], "detailed");
    run(&["set", "6", "language", "ru"]);
    idle();
    assert_eq!(run(&["checkpoint"])["preferences"]["language"], "ru");
    assert_eq!(
        run(&["context", "language", "en"])["preferences"]["language"],
        "en"
    );
    assert_eq!(run(&["context"])["preferences"]["language"], "ru");
    run(&["set", "7", "language", "en"]);
    assert_eq!(run(&["checkpoint"]), Value::Null);
    idle();
    assert_eq!(run(&["checkpoint"])["preferences"]["language"], "en");
    run(&["forget", "8", "language"]);
    idle();
    assert!(run(&["checkpoint"])["preferences"]
        .get("language")
        .is_none());
    run(&["disable"]);
    assert_eq!(run(&["context"]), Value::Null);
    run(&["enable"]);
    assert_eq!(run(&["context"])["preferences"], json!({}));
    call("persona", &["one", "set", "1", "detail", "brief"], false);
    std::fs::remove_dir_all(root).unwrap();
}
