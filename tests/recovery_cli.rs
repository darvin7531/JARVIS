use jarvis::storage::{SqliteStore, Task};
use std::io::Write;
use std::process::{Command, Stdio};

#[test]
fn owner_reconciles_only_after_explicit_confirmation() {
    let dir = std::env::temp_dir().join(format!("jarvis-recovery-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let workspace = dir.join("store");
    let mut store = SqliteStore::create(&workspace).unwrap();
    store
        .create_task(
            &Task {
                id: "task".into(),
                version: 1,
                title: "task".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    store.enqueue_task("task", "resource").unwrap();
    assert!(store.claim_task("task").unwrap());
    drop(store);
    let input = dir.join("input.json");
    std::fs::write(&input, serde_json::json!({"operation":"close", "store":workspace, "task":"task", "outcome":"unknown", "evidence":"inspected"}).to_string()).unwrap();
    for (answer, success) in [
        ("no\n", false),
        ("reconcile\n", true),
        ("reconcile\n", false),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["agent", "reconcile", "--input"])
            .arg(&input)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .take()
            .unwrap()
            .write_all(answer.as_bytes())
            .unwrap();
        assert_eq!(child.wait_with_output().unwrap().status.success(), success);
    }
    let db = rusqlite::Connection::open(workspace.join("jarvis.sqlite3")).unwrap();
    let (state, outcome): (String, String) = db.query_row("SELECT q.state, json_extract(e.event, '$.outcome') FROM task_queue q JOIN events e ON q.task_id=e.task_id WHERE q.task_id='task' AND json_valid(e.event) AND json_extract(e.event, '$.type')='task_recovery_closed'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!((state.as_str(), outcome.as_str()), ("closed", "unknown"));
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}
