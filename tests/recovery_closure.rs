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
