use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{Broker, DataClass, Scope, TaskContract, ToolRequest};
use serde_json::json;
use std::{
    process::{Command, Stdio},
    sync::atomic::AtomicBool,
    time::{Duration, SystemTime},
};

#[test]
fn owner_revoke_stops_subsequent_reads_and_audits_without_refund() {
    let root = std::env::temp_dir().join(format!("jarvis-revoke-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    store
        .create_task(
            &Task {
                id: "task".into(),
                version: 1,
                title: "test".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    store.initialize_tool_budget(4).unwrap();
    let request: ToolRequest = serde_json::from_value(json!({"tool":"read","action":"read","resource":"mock/item","data_class":"public","arguments":{"text":""}})).unwrap();
    let expires = SystemTime::now() + Duration::from_secs(300);
    store
        .issue_diagnostic_grant(
            "g",
            "task",
            1,
            &request,
            expires,
            3,
            &AtomicBool::new(false),
        )
        .unwrap();
    let contract = || TaskContract {
        scopes: vec![Scope::Read],
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/item".into(),
        denied_resources: vec![],
        data_class: DataClass::Public,
        permitted_text: String::new(),
        expires_at: expires,
    };
    let mut broker = Broker::with_approval(contract(), store, "g".into(), "task".into(), 1)
        .with_diagnostic_grant();
    assert!(broker.call(&request).is_ok());
    drop(broker);
    let input = root.join("revoke.json");
    let decision = root.join("decision");
    std::fs::write(&decision, b"approve\n").unwrap();
    let revoke = |task: &str, revision: i64, grant: &str| {
        std::fs::write(
            &input,
            json!({"store":root,"task":task,"revision":revision,"grant":grant}).to_string(),
        )
        .unwrap();
        Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["agent", "revoke-grant", "--input"])
            .arg(&input)
            .stdin(Stdio::from(std::fs::File::open(&decision).unwrap()))
            .output()
            .unwrap()
    };
    for (task, revision, id) in [("other", 1, "g"), ("task", 2, "g"), ("task", 1, "missing")] {
        assert!(!revoke(task, revision, id).status.success());
    }
    std::fs::write(&decision, b"deny\n").unwrap();
    assert!(!revoke("task", 1, "g").status.success());
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let before: (i64,i64) = db.query_row("SELECT (SELECT remaining FROM diagnostic_grants WHERE id='g'),(SELECT count(*) FROM events WHERE event LIKE '%diagnostic_grant_revoked%')", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(before, (2, 0));
    drop(db);
    std::fs::write(&decision, b"approve\n").unwrap();
    let result = revoke("task", 1, "g");
    assert!(
        result.status.success(),
        "revocation unavailable: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let mut broker = Broker::with_approval(
        contract(),
        SqliteStore::open(&root).unwrap(),
        "g".into(),
        "task".into(),
        1,
    )
    .with_diagnostic_grant();
    assert!(broker.call(&request).is_err());
    drop(broker);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let state: (i64,i64,i64,i64) = db.query_row("SELECT (SELECT remaining FROM diagnostic_grants WHERE id='g'),(SELECT used FROM tool_budget),(SELECT count(*) FROM tool_executions),(SELECT count(*) FROM events WHERE event LIKE '%diagnostic_grant_revoked%')", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(state, (0, 1, 1, 1));
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn audit_failure_and_cancel_roll_back_revocation() {
    let root = std::env::temp_dir().join(format!("jarvis-revoke-rollback-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    store
        .create_task(
            &Task {
                id: "task".into(),
                version: 1,
                title: "test".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    let request: ToolRequest = serde_json::from_value(json!({"tool":"read","action":"read","resource":"mock/item","data_class":"public","arguments":{"text":""}})).unwrap();
    store
        .issue_diagnostic_grant(
            "g",
            "task",
            1,
            &request,
            SystemTime::now() + Duration::from_secs(300),
            3,
            &AtomicBool::new(false),
        )
        .unwrap();
    assert!(store
        .revoke_diagnostic_grant("g", "task", 1, &AtomicBool::new(true))
        .is_err());
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute_batch("CREATE TRIGGER reject_revoke BEFORE INSERT ON events WHEN NEW.event LIKE '%diagnostic_grant_revoked%' BEGIN SELECT RAISE(ABORT, 'rejected'); END;").unwrap();
    assert!(store
        .revoke_diagnostic_grant("g", "task", 1, &AtomicBool::new(false))
        .is_err());
    db.execute_batch("DROP TRIGGER reject_revoke").unwrap();
    drop(store);
    let store = SqliteStore::open(&root).unwrap();
    drop(store);
    let state: (i64,i64) = db.query_row("SELECT (SELECT remaining FROM diagnostic_grants WHERE id='g'),(SELECT count(*) FROM events WHERE event LIKE '%diagnostic_grant_revoked%')", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(state, (3, 0));
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}
