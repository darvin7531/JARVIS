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
    let seed = rusqlite::Connection::open(path.join("jarvis.sqlite3")).unwrap();
    seed.execute("INSERT INTO mock_state(resource,value,data_class) VALUES ('mock/item','ready','public')", []).unwrap();
    drop(seed);
    let mut broker = Broker::with_approval(contract, SqliteStore::open(&path).unwrap(), "diagnostic".into(), "task".into(), 1).with_diagnostic_grant();
    let mut wrong: ToolRequest = serde_json::from_value(json!({"tool":"read","action":"read","resource":"mock/other","data_class":"public","arguments":{"text":""}})).unwrap();
    assert!(broker.call(&wrong).is_err());
    wrong.resource = "mock/item".into();
    wrong.data_class = DataClass::Sensitive;
    assert!(broker.call(&wrong).is_err());
    assert_eq!(broker.call(&request), Ok("ready".into()));
    assert_eq!(broker.call(&request), Ok("ready".into()));
    assert_eq!(broker.call(&request), Err(BrokerError::Denied));
    drop(broker);
    let db = rusqlite::Connection::open(path.join("jarvis.sqlite3")).unwrap();
    let state: (i64, i64, i64, i64) = db.query_row("SELECT (SELECT remaining FROM diagnostic_grants WHERE id='diagnostic'),(SELECT used FROM tool_budget),(SELECT count(*) FROM tool_executions WHERE pending=0),(SELECT count(*) FROM events WHERE event LIKE '%diagnostic_grant_consumed%')", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(state, (0,2,2,2));
    drop(db);
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn owner_runtime_uses_grant_for_multiple_reads() {
    use jarvis::tool_policy::{DataClass, ToolRequest};
    use std::{sync::atomic::AtomicBool, time::Duration};
    let root = std::env::temp_dir().join(format!("jarvis-grant-runtime-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    store.create_task(&Task { id: "task".into(), version: 1, title: "test".into() }, "created", &[]).unwrap();
    store.initialize_tool_budget(3).unwrap();
    let expires = SystemTime::now() + Duration::from_secs(300);
    let read = ToolRequest { tool: "read".into(), action: "read".into(), resource: "mock/item".into(), data_class: DataClass::Public, arguments: json!({"text":""}) };
    store.issue_diagnostic_grant("g", "task", 1, &read, expires, 3, &AtomicBool::new(false)).unwrap();
    drop(store);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute("INSERT INTO mock_state(resource,value,data_class) VALUES ('mock/item','ready','public')", []).unwrap();
    drop(db);
    let owner = json!({"store":root,"task":"task","revision":1,"approval":"first","read_approval":"verify","diagnostic_grant":"g","resource":"mock/item","data_class":"public","permitted_text":"","expected":"","expires_unix":expires.duration_since(UNIX_EPOCH).unwrap().as_secs(),"mode":"observe","context":"Observe and verify.","max_steps":3});
    let script = json!([{"kind":"tool","request":read},{"kind":"tool","request":read},{"kind":"claim","value":"ready"}]);
    let owner_path = root.join("owner.json");
    let script_path = root.join("script.json");
    std::fs::write(&owner_path, owner.to_string()).unwrap();
    std::fs::write(&script_path, script.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_jarvis")).args(["agent", "--owner"]).arg(owner_path).arg("--mock-response").arg(script_path).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let state: (i64,i64,i64) = db.query_row("SELECT (SELECT remaining FROM diagnostic_grants WHERE id='g'),(SELECT used FROM tool_budget),(SELECT count(*) FROM tool_executions WHERE pending=0)", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(state, (0,3,3));
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn concurrent_brokers_cannot_exceed_grant() {
    use jarvis::tool_policy::{Broker, DataClass, Scope, TaskContract, ToolRequest};
    use std::{sync::{Arc, Barrier, atomic::AtomicBool}, time::Duration};
    let root = std::env::temp_dir().join(format!("jarvis-grant-race-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    store.create_task(&Task { id: "task".into(), version: 1, title: "test".into() }, "created", &[]).unwrap();
    store.initialize_tool_budget(10).unwrap();
    let request: ToolRequest = serde_json::from_value(json!({"tool":"read","action":"read","resource":"mock/item","data_class":"public","arguments":{"text":""}})).unwrap();
    store.issue_diagnostic_grant("g", "task", 1, &request, SystemTime::now()+Duration::from_secs(300), 1, &AtomicBool::new(false)).unwrap();
    drop(store);
    let barrier = Arc::new(Barrier::new(3));
    let handles: Vec<_> = (0..2).map(|_| {
        let root = root.clone();
        let barrier = barrier.clone();
        std::thread::spawn(move || {
            let store = SqliteStore::open(&root).unwrap();
            let contract = TaskContract { scopes: vec![Scope::Read], tool: "read".into(), action: "read".into(), resource: "mock/item".into(), denied_resources: vec![], data_class: DataClass::Public, permitted_text: String::new(), expires_at: SystemTime::now()+Duration::from_secs(300) };
            let request: ToolRequest = serde_json::from_value(json!({"tool":"read","action":"read","resource":"mock/item","data_class":"public","arguments":{"text":""}})).unwrap();
            let mut broker = Broker::with_approval(contract, store, "g".into(), "task".into(), 1).with_diagnostic_grant();
            barrier.wait();
            broker.call(&request).is_ok()
        })
    }).collect();
    barrier.wait();
    assert_eq!(handles.into_iter().map(|h| h.join().unwrap()).filter(|ok| *ok).count(), 1);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let state: (i64,i64,i64) = db.query_row("SELECT (SELECT remaining FROM diagnostic_grants WHERE id='g'),(SELECT used FROM tool_budget),(SELECT count(*) FROM tool_executions)", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(state, (0,1,1));
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}
