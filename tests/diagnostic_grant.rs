use jarvis::storage::{SqliteStore, Task};
use serde_json::json;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn owner_can_issue_bounded_mock_read_grant() {
    let path = std::env::temp_dir().join(format!("jarvis-grant-{}", std::process::id()));
    let mut store = SqliteStore::create(&path).unwrap();
    store.create_task(&Task { id: "task".into(), version: 1, title: "test".into() }, "created", &[]).unwrap();
    store.initialize_tool_budget(4).unwrap();
    drop(store);
    let expires = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() + 300;
    let input = path.join("grant.json");
    std::fs::write(&input, json!({"store":path,"task":"task","revision":1,"grant":"diagnostic","expires_unix":expires,"max_calls":2,"request":{"tool":"read","action":"read","resource":"mock/item","data_class":"public","arguments":{"text":""}}}).to_string()).unwrap();
    let decision = path.join("decision.txt");
    std::fs::write(&decision, b"approve\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["agent", "grant", "--input"])
        .arg(&input)
        .stdin(Stdio::from(std::fs::File::open(&decision).unwrap()))
        .stdout(Stdio::piped()).stderr(Stdio::piped())
        .output().unwrap();
    assert!(output.status.success(), "owner grant issuance unavailable: {}", String::from_utf8_lossy(&output.stderr));
    use jarvis::tool_policy::{Broker, BrokerError, DataClass, Scope, TaskContract, ToolRequest};
    use std::time::Duration;
    let request: ToolRequest = serde_json::from_value(json!({"tool":"read","action":"read","resource":"mock/item","data_class":"public","arguments":{"text":""}})).unwrap();
    let contract = TaskContract { scopes: vec![Scope::Read], tool: "read".into(), action: "read".into(), resource: "mock/item".into(), denied_resources: vec![], data_class: DataClass::Public, permitted_text: String::new(), expires_at: SystemTime::now() + Duration::from_secs(300) };
    let mut broker = Broker::with_approval(contract, SqliteStore::open(&path).unwrap(), "diagnostic".into(), "task".into(), 1).with_diagnostic_grant();
    let mut wrong: ToolRequest = serde_json::from_value(json!({"tool":"read","action":"read","resource":"mock/other","data_class":"public","arguments":{"text":""}})).unwrap();
    assert!(broker.call(&wrong).is_err());
    wrong.resource = "mock/item".into();
    wrong.data_class = DataClass::Sensitive;
    assert!(broker.call(&wrong).is_err());
    assert_eq!(broker.call(&request), Ok(String::new()));
    assert_eq!(broker.call(&request), Ok(String::new()));
    assert_eq!(broker.call(&request), Err(BrokerError::Denied));
    drop(broker);
    let db = rusqlite::Connection::open(path.join("jarvis.sqlite3")).unwrap();
    let state: (i64, i64, i64, i64) = db.query_row("SELECT (SELECT remaining FROM diagnostic_grants WHERE id='diagnostic'),(SELECT used FROM tool_budget),(SELECT count(*) FROM tool_executions WHERE pending=0),(SELECT count(*) FROM events WHERE event LIKE '%diagnostic_grant_consumed%')", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(state, (0,2,2,2));
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}
