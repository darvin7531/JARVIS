use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{Broker, DataClass, Scope, TaskContract, ToolRequest};
use serde_json::json;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

#[test]
fn owner_attests_unclassified_mock_atomically() {
    let root = std::env::temp_dir().join(format!("jarvis-attest-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let workspace = root.join("store");
    let mut store = SqliteStore::create(&workspace).unwrap();
    store
        .create_task(
            &Task {
                id: "task".into(),
                version: 1,
                title: "fixture".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    store.initialize_tool_budget(4).unwrap();
    drop(store);
    let db = rusqlite::Connection::open(workspace.join("jarvis.sqlite3")).unwrap();
    db.execute(
        "INSERT INTO mock_state VALUES ('task/legacy','legacy secret',NULL)",
        [],
    )
    .unwrap();
    let input = root.join("input.json");
    let run = |class: Option<&str>, answer: &str| {
        let mut payload = json!({"operation":"mock_migrate","store":workspace,"task":"task","from":"task/legacy","to":"mock/legacy"});
        if let Some(class) = class {
            payload["data_class"] = json!(class);
        }
        std::fs::write(&input, payload.to_string()).unwrap();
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
        child.wait_with_output().unwrap().status.success()
    };
    assert!(!run(None, "reconcile\n"));
    assert!(!run(Some("invalid"), "reconcile\n"));
    assert!(!run(Some("sensitive"), "no\n"));
    db.execute(
        "INSERT INTO mock_state VALUES ('mock/legacy','other','public')",
        [],
    )
    .unwrap();
    assert!(!run(Some("sensitive"), "reconcile\n"));
    db.execute("DELETE FROM mock_state WHERE resource='mock/legacy'", [])
        .unwrap();
    db.execute_batch("CREATE TRIGGER reject_mock_audit BEFORE INSERT ON events WHEN NEW.event LIKE '%legacy_mock_migrated%' BEGIN SELECT RAISE(ABORT, 'audit failure'); END;").unwrap();
    assert!(!run(Some("sensitive"), "reconcile\n"));
    let row: (String, Option<String>) = db
        .query_row(
            "SELECT value,data_class FROM mock_state WHERE resource='task/legacy'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(row, ("legacy secret".into(), None));
    db.execute_batch("DROP TRIGGER reject_mock_audit").unwrap();
    assert!(run(Some("sensitive"), "reconcile\n"));
    assert!(!run(Some("sensitive"), "reconcile\n"));
    let event: String = db
        .query_row(
            "SELECT event FROM events WHERE event LIKE '%legacy_mock_migrated%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&event).unwrap()["attested_data_class"],
        "sensitive"
    );
    drop(db);
    let request = ToolRequest {
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/legacy".into(),
        data_class: DataClass::Sensitive,
        arguments: json!({"text":""}),
    };
    let contract = TaskContract {
        scopes: vec![Scope::Read],
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/legacy".into(),
        denied_resources: vec![],
        data_class: DataClass::Sensitive,
        permitted_text: String::new(),
        expires_at: SystemTime::now() + Duration::from_secs(120),
    };
    let mut store = SqliteStore::open(&workspace).unwrap();
    store
        .issue_tool_approval("fresh", "task", 1, &request, contract.expires_at)
        .unwrap();
    let mut broker = Broker::with_approval(contract, store, "fresh".into(), "task".into(), 1);
    assert_eq!(broker.call(&request), Ok("legacy secret".into()));
    drop(broker);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn owner_attests_canonical_unclassified_mock_in_place() {
    let root = std::env::temp_dir().join(format!("jarvis-attest-in-place-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let workspace = root.join("store");
    let mut store = SqliteStore::create(&workspace).unwrap();
    store
        .create_task(
            &Task {
                id: "task".into(),
                version: 1,
                title: "fixture".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    store.initialize_tool_budget(1).unwrap();
    drop(store);
    let db = rusqlite::Connection::open(workspace.join("jarvis.sqlite3")).unwrap();
    db.execute(
        "INSERT INTO mock_state VALUES ('mock/legacy','legacy secret',NULL)",
        [],
    )
    .unwrap();
    let input = root.join("input.json");
    let run = |class: Option<&str>| {
        let mut payload = json!({"operation":"mock_migrate","store":workspace,"task":"task","from":"mock/legacy","to":"mock/legacy"});
        if let Some(class) = class {
            payload["data_class"] = json!(class);
        }
        std::fs::write(&input, payload.to_string()).unwrap();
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
            .write_all(b"reconcile\n")
            .unwrap();
        child.wait_with_output().unwrap().status.success()
    };
    assert!(!run(None));
    assert!(run(Some("sensitive")));
    assert!(!run(Some("sensitive")));
    assert!(!run(Some("public")));
    let row: (String, String) = db
        .query_row(
            "SELECT value,data_class FROM mock_state WHERE resource='mock/legacy'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(row, ("legacy secret".into(), "sensitive".into()));
    let events: i64 = db
        .query_row(
            "SELECT count(*) FROM events WHERE event LIKE '%legacy_mock_migrated%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(events, 1);
    drop(db);
    let request = ToolRequest {
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/legacy".into(),
        data_class: DataClass::Sensitive,
        arguments: json!({"text":""}),
    };
    let contract = TaskContract {
        scopes: vec![Scope::Read],
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/legacy".into(),
        denied_resources: vec![],
        data_class: DataClass::Sensitive,
        permitted_text: String::new(),
        expires_at: SystemTime::now() + Duration::from_secs(120),
    };
    let mut store = SqliteStore::open(&workspace).unwrap();
    store
        .issue_tool_approval("fresh", "task", 1, &request, contract.expires_at)
        .unwrap();
    let mut broker = Broker::with_approval(contract, store, "fresh".into(), "task".into(), 1);
    assert_eq!(broker.call(&request), Ok("legacy secret".into()));
    drop(broker);
    std::fs::remove_dir_all(root).unwrap();
}
