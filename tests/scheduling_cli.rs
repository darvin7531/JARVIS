use jarvis::storage::{SqliteStore, Task};
use std::process::Command;

#[test]
fn offline_scheduling_persists_and_refuses_unsafe_recovery() {
    let root = std::env::temp_dir().join(format!("jarvis-scheduling-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    for id in ["safe", "uncertain"] {
        store
            .create_task(
                &Task {
                    id: id.into(),
                    version: 1,
                    title: id.into(),
                },
                "created",
                &[],
            )
            .unwrap();
        store.enqueue_task(id, &format!("mock/{id}")).unwrap();
    }
    drop(store);
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["scheduling", "--workspace"])
            .arg(&root)
            .args(args)
            .output()
            .unwrap()
            .status
            .success()
    };
    let config = root.join("worker.json");
    let socket = root.join("daemon.sock");
    std::fs::write(
        &config,
        serde_json::json!({"store":root,"owners":[]}).to_string(),
    )
    .unwrap();
    let launch = || {
        let child = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["daemon", "--config"])
            .arg(&config)
            .arg("--socket")
            .arg(&socket)
            .spawn()
            .unwrap();
        let until = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !socket.exists() && std::time::Instant::now() < until {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(socket.exists());
        child
    };
    let stop = |mut child: std::process::Child| {
        assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGTERM) }, 0);
        assert!(child.wait().unwrap().success());
        assert!(!socket.exists());
    };
    stop(launch());
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute_batch("CREATE TRIGGER reject_capacity_audit BEFORE INSERT ON budget_audit WHEN NEW.kind='task_capacity' BEGIN SELECT RAISE(ABORT, 'audit failed'); END;").unwrap();
    assert!(!run(&["capacity", "2", "--workers-stopped"]));
    let before: i64 = db
        .query_row(
            "SELECT max_running FROM task_capacity WHERE id=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_ne!(before, 2);
    db.execute_batch("DROP TRIGGER reject_capacity_audit")
        .unwrap();
    drop(db);
    assert!(!run(&["capacity", "2"]));
    assert!(!run(&["capacity", "0", "--workers-stopped"]));
    assert!(run(&["capacity", "2", "--workers-stopped"]));
    assert!(run(&[
        "policy",
        "safe",
        "none",
        "true",
        "1",
        "--workers-stopped"
    ]));
    assert!(!run(&[
        "policy",
        "safe",
        "none",
        "true",
        "101",
        "--workers-stopped"
    ]));
    let daemon = launch();
    assert!(Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .arg("client")
        .arg("--socket")
        .arg(&socket)
        .arg("ping")
        .status()
        .unwrap()
        .success());
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let persisted: (i64, bool, i64) = db.query_row("SELECT c.max_running, q.foreground, q.retry_limit FROM task_capacity c JOIN task_queue q ON q.task_id='safe' WHERE c.id=1", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!(persisted, (2, true, 1));
    let audit: (i64, i64, i64) = db
        .query_row(
            "SELECT old_limit, new_limit, accounted FROM budget_audit WHERE kind='task_capacity'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(audit, (before, 2, 0));
    drop(db);
    stop(daemon);
    let mut store = SqliteStore::open(&root).unwrap();
    assert_eq!(store.task_capacity().unwrap(), 2);
    assert!(store.claim_task("safe").unwrap());
    assert!(!run(&[
        "policy",
        "safe",
        "none",
        "false",
        "1",
        "--workers-stopped"
    ]));
    drop(store);
    assert!(run(&["recover", "safe", "--workers-stopped"]));
    let mut store = SqliteStore::open(&root).unwrap();
    assert!(store.claim_task("safe").unwrap());
    drop(store);
    assert!(!run(&["recover", "safe", "--workers-stopped"]));
    let mut store = SqliteStore::open(&root).unwrap();
    assert!(store.claim_task("uncertain").unwrap());
    assert!(store.reserve_tokens(100, 10).unwrap().is_some());
    drop(store);
    assert!(!run(&["recover", "uncertain", "--workers-stopped"]));
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let policy: (Option<i64>, bool, i64) = db
        .query_row(
            "SELECT deadline, foreground, retry_limit FROM task_queue WHERE task_id='safe'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .unwrap();
    assert_eq!(policy, (None, true, 1));
    let events: i64 = db.query_row("SELECT count(*) FROM events WHERE task_id='safe' AND event LIKE '%task_policy_updated%'", [], |r| r.get(0)).unwrap();
    assert_eq!(events, 1);
    let locked: i64 = db
        .query_row(
            "SELECT count(*) FROM task_resource_locks WHERE task_id='uncertain'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(locked, 1);
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}
