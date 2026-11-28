use jarvis::storage::{RecoveryOutcome, SqliteStore, Task};
use rusqlite::Connection;

#[test]
fn closure_records_factual_outcomes_without_replay() {
    let dir = std::env::temp_dir().join(format!("jarvis-closure-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut store = SqliteStore::create(&dir).unwrap();
    for (id, outcome, expected) in [
        ("success", RecoveryOutcome::Succeeded, "succeeded"),
        ("cancel", RecoveryOutcome::Cancelled, "cancelled"),
    ] {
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
        store.enqueue_task(id, id).unwrap();
        assert!(store.claim_task(id).unwrap());
        store
            .close_recovered_task(id, outcome, "owner evidence")
            .unwrap();
        assert!(!store.recover_task(id).unwrap());
        assert!(!store.claim_task(id).unwrap());
        assert!(store.queue_resume(id, 1).is_err());
        assert!(store.enqueue_task(id, id).is_err());
        let db = Connection::open(dir.join("jarvis.sqlite3")).unwrap();
        let (state, event): (String, String) = db.query_row("SELECT q.state, e.event FROM task_queue q JOIN events e ON e.task_id=q.task_id WHERE q.task_id=?1 AND json_valid(e.event) AND json_extract(e.event, '$.type')='task_recovery_closed'", [id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(state, "closed");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&event).unwrap()["outcome"],
            expected
        );
    }
    store
        .create_task(
            &Task {
                id: "uncertain".into(),
                version: 1,
                title: "uncertain".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    store.enqueue_task("uncertain", "uncertain").unwrap();
    assert!(store.claim_task("uncertain").unwrap());
    assert!(store
        .close_recovered_task("uncertain", RecoveryOutcome::Unknown, "owner evidence")
        .is_err());
    let db = Connection::open(dir.join("jarvis.sqlite3")).unwrap();
    let state: (String, i64) = db.query_row("SELECT state, (SELECT count(*) FROM task_resource_locks WHERE task_id='uncertain') FROM task_queue WHERE task_id='uncertain'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(state, ("running".into(), 1));
    drop(db);
    drop(store);
    let _store = SqliteStore::open(&dir).unwrap();
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unknown_tool_and_agent_outcomes_keep_the_claim_quarantined() {
    use jarvis::storage::ReconciliationOutcome;
    let dir = std::env::temp_dir().join(format!("jarvis-unknown-chain-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut store = SqliteStore::create(&dir).unwrap();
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
    let claim = store.claim_task_identity("task").unwrap().unwrap();
    assert!(store
        .agent_step_with_claim("task", 1, 3, 2, Some(&claim))
        .unwrap());
    let db = Connection::open(dir.join("jarvis.sqlite3")).unwrap();
    db.execute_batch("INSERT INTO tool_approvals (id, task_id, revision, request, expires, consumed) VALUES ('write', 'task', 1, '{}', 1, 1); INSERT INTO tool_executions VALUES ('write', 1);").unwrap();
    assert!(store
        .reconcile_tool_execution("write", ReconciliationOutcome::Unknown)
        .is_err());
    assert!(store
        .reconcile_agent_runtime("task", 1, ReconciliationOutcome::Succeeded, "evidence")
        .is_err());
    assert!(store
        .close_recovered_task("task", RecoveryOutcome::Succeeded, "evidence")
        .is_err());
    let pending: i64 = db
        .query_row(
            "SELECT pending FROM tool_executions WHERE approval_id='write'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(pending, 1);
    store
        .reconcile_tool_execution("write", ReconciliationOutcome::Succeeded)
        .unwrap();
    assert!(store
        .reconcile_agent_runtime("task", 1, ReconciliationOutcome::Unknown, "evidence")
        .is_err());
    assert!(store
        .close_recovered_task("task", RecoveryOutcome::Succeeded, "evidence")
        .is_err());
    let state: (i64, String, i64) = db.query_row("SELECT (SELECT closed FROM agent_runtime WHERE task_id='task'), state, (SELECT count(*) FROM task_resource_locks WHERE task_id='task') FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!(state, (0, "running".into(), 1));
    let consumed: i64 = db
        .query_row(
            "SELECT consumed FROM tool_approvals WHERE id='write'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(consumed, 1);
    assert!(store
        .update_task(
            &Task {
                id: "task".into(),
                version: 2,
                title: "retry".into()
            },
            "retry"
        )
        .is_err());
    store
        .create_task(
            &Task {
                id: "other".into(),
                version: 1,
                title: "other".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    store.enqueue_task("other", "resource").unwrap();
    assert!(!store.claim_task("other").unwrap());
    drop(db);
    drop(store);
    let mut store = SqliteStore::open(&dir).unwrap();
    assert!(store
        .close_recovered_task("task", RecoveryOutcome::Succeeded, "evidence")
        .is_err());
    store
        .reconcile_agent_runtime("task", 1, ReconciliationOutcome::Failed, "evidence")
        .unwrap();
    store
        .close_recovered_task("task", RecoveryOutcome::Failed, "evidence")
        .unwrap();
    assert!(store.claim_task("other").unwrap());
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}
