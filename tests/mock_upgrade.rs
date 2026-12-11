use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{
    validate_request, Broker, BrokerError, DataClass, Scope, TaskContract, ToolRequest,
};
use serde_json::json;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

#[test]
fn legacy_mock_requires_explicit_safe_migration() {
    let root = std::env::temp_dir().join(format!("jarvis-mock-upgrade-{}", std::process::id()));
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
    drop(store);
    let db = rusqlite::Connection::open(workspace.join("jarvis.sqlite3")).unwrap();
    let old = json!({"tool":"read","action":"read","resource":"task/item","data_class":"sensitive","arguments":{"text":""}}).to_string();
    db.execute("INSERT INTO mock_state(resource,value,data_class) VALUES ('task/item','old value','sensitive')", []).unwrap();
    db.execute("INSERT INTO tool_approvals(id,task_id,revision,request,expires) VALUES ('old','task',1,?1,4102444800)", [&old]).unwrap();
    drop(db);
    let mut request: ToolRequest = serde_json::from_str(&old).unwrap();
    let mut contract = TaskContract {
        scopes: vec![Scope::Read],
        tool: "read".into(),
        action: "read".into(),
        resource: "task/item".into(),
        denied_resources: vec![],
        data_class: DataClass::Sensitive,
        permitted_text: String::new(),
        expires_at: SystemTime::now() + Duration::from_secs(120),
    };
    assert_eq!(
        validate_request(&contract, &request),
        Err(BrokerError::InvalidResource)
    );
    let input = root.join("migration.json");
    std::fs::write(&input, json!({"operation":"mock_migrate","store":workspace,"task":"task","from":"task/item","to":"mock/item"}).to_string()).unwrap();
    let run = |answer: &str| {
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
    assert!(!run("no\n"));
    assert!(!run("reconcile\n"));
    let db = rusqlite::Connection::open(workspace.join("jarvis.sqlite3")).unwrap();
    let saved: (String, String) = db
        .query_row(
            "SELECT value,data_class FROM mock_state WHERE resource='task/item'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(saved, ("old value".into(), "sensitive".into()));
    db.execute("UPDATE tool_approvals SET expires=1 WHERE id='old'", [])
        .unwrap();
    std::fs::write(&input, json!({"operation":"mock_migrate","store":workspace,"task":"task","from":"task/item","to":"mock/item","data_class":"public"}).to_string()).unwrap();
    assert!(!run("reconcile\n"));
    std::fs::write(&input, json!({"operation":"mock_migrate","store":workspace,"task":"task","from":"task/item","to":"mock/item"}).to_string()).unwrap();
    db.execute(
        "INSERT INTO mock_state(resource,value,data_class) VALUES ('mock/item','other','public')",
        [],
    )
    .unwrap();
    drop(db);
    assert!(!run("reconcile\n"));
    let db = rusqlite::Connection::open(workspace.join("jarvis.sqlite3")).unwrap();
    db.execute("DELETE FROM mock_state WHERE resource='mock/item'", [])
        .unwrap();
    drop(db);
    assert!(run("reconcile\n"));
    let db = rusqlite::Connection::open(workspace.join("jarvis.sqlite3")).unwrap();
    let migrated: (String, String) = db
        .query_row(
            "SELECT value,data_class FROM mock_state WHERE resource='mock/item'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(migrated, saved);
    let (saved_request, consumed): (String, i64) = db
        .query_row(
            "SELECT request,consumed FROM tool_approvals WHERE id='old'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((saved_request, consumed), (old, 0));
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM mock_state WHERE resource='task/item'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
    drop(db);
    request.resource = "mock/item".into();
    contract.resource = "mock/item".into();
    let mut store = SqliteStore::open(&workspace).unwrap();
    store.initialize_tool_budget(1).unwrap();
    store
        .issue_tool_approval("new", "task", 1, &request, contract.expires_at)
        .unwrap();
    let mut broker = Broker::with_approval(contract, store, "new".into(), "task".into(), 1);
    assert_eq!(broker.call(&request), Ok("old value".into()));
    drop(broker);
    std::fs::remove_dir_all(root).unwrap();
}
