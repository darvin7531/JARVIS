use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{Broker, BrokerError, DataClass, Scope, TaskContract, ToolRequest};
use serde_json::json;
use std::time::{Duration, SystemTime};

#[test]
fn separate_uid_executor_read_requires_exact_approval_and_never_replays() {
    let root = std::env::temp_dir().join(format!("jarvis-isolation-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    store.create_task(&Task { id: "task".into(), version: 1, title: "fixture".into() }, "created", &[]).unwrap();
    store.initialize_tool_budget(2).unwrap();
    let request = ToolRequest { tool: "read".into(), action: "read".into(), resource: "mock/item".into(), data_class: DataClass::Public, arguments: json!({"text":""}) };
    store.issue_tool_approval("one", "task", 1, &request, SystemTime::now() + Duration::from_secs(60)).unwrap();
    let contract = TaskContract { scopes: vec![Scope::Read], tool: "read".into(), action: "read".into(), resource: "mock/item".into(), denied_resources: vec![], data_class: DataClass::Public, permitted_text: "".into(), expires_at: SystemTime::now() + Duration::from_secs(60) };
    let mut broker = Broker::with_approval(contract, store, "one".into(), "task".into(), 1);
    let mut forged = ToolRequest { resource: "mock/other".into(), ..request };
    assert_eq!(broker.call(&forged), Err(BrokerError::Denied));
    forged.resource = "mock/item".into();
    assert_eq!(broker.call(&forged), Ok("separate-uid fixture".into()));
    assert_eq!(broker.call(&forged), Err(BrokerError::Denied));
    let status = std::process::Command::new("sudo").args(["-u", "jarvis-executor", "test", "-r"]).arg(root.join("jarvis.sqlite3")).status().unwrap();
    assert!(!status.success(), "executor read the authority store");
    drop(broker);
    let mut store = SqliteStore::open(&root).unwrap();
    store.create_task(&Task { id: "crash".into(), version: 1, title: "crash".into() }, "created", &[]).unwrap();
    // The executor exits after receiving this already-approved request.
    let crash = ToolRequest { resource: "mock/crash".into(), ..forged };
    store.issue_tool_approval("crash", "crash", 1, &crash, SystemTime::now() + Duration::from_secs(60)).unwrap();
    let contract = TaskContract { scopes: vec![Scope::Read], tool: "read".into(), action: "read".into(), resource: "mock/crash".into(), denied_resources: vec![], data_class: DataClass::Public, permitted_text: "".into(), expires_at: SystemTime::now() + Duration::from_secs(60) };
    let mut broker = Broker::with_approval(contract, store, "crash".into(), "crash".into(), 1);
    assert_eq!(broker.call(&crash), Err(BrokerError::OutcomeUncertain));
    assert_eq!(broker.call(&crash), Err(BrokerError::ReconciliationRequired));
    drop(broker);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let state: (i64, i64) = db.query_row("SELECT (SELECT consumed FROM tool_approvals WHERE id='crash'), (SELECT pending FROM tool_executions WHERE approval_id='crash')", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(state, (1, 1));
}
