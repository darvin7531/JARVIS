use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{
    Broker, BrokerError, DataClass, Scope, TaskContract, ToolRequest, RUNNER_ENDPOINT,
    RUNNER_OPERATION_ID,
};
use std::time::{Duration, SystemTime};

#[test]
#[ignore = "requires disposable Actions namespace fixture"]
fn approved_runner_read_is_durable_and_single_use() {
    check_read(false);
}

#[test]
#[ignore = "requires disposable Actions namespace fixture"]
fn disconnected_read_stays_pending() {
    check_read(true);
}

fn check_read(disconnected: bool) {
    let root = std::env::temp_dir().join(format!("jarvis-runner-read-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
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
    let request = ToolRequest {
        tool: "runner_read".into(),
        action: "read".into(),
        resource: "fixture/item".into(),
        data_class: DataClass::Public,
        arguments: serde_json::json!({"text": RUNNER_OPERATION_ID, "endpoint": RUNNER_ENDPOINT}),
    };
    let expiry = SystemTime::now() + Duration::from_secs(60);
    store
        .issue_tool_approval("one", "task", 1, &request, expiry)
        .unwrap();
    let contract = TaskContract {
        scopes: vec![Scope::Read],
        tool: request.tool.clone(),
        action: request.action.clone(),
        resource: request.resource.clone(),
        denied_resources: vec![],
        data_class: DataClass::Public,
        permitted_text: RUNNER_OPERATION_ID.into(),
        expires_at: expiry,
    };
    let mut broker = Broker::with_approval(contract, store, "one".into(), "task".into(), 1);
    let mut request = request;
    request.arguments["text"] = "0".repeat(64).into();
    assert_eq!(broker.call(&request), Err(BrokerError::InvalidArguments));
    request.arguments["text"] = RUNNER_OPERATION_ID.into();
    assert_eq!(broker.executions(), 0);
    if disconnected {
        assert_eq!(broker.call(&request), Err(BrokerError::OutcomeUncertain));
    } else {
        assert_eq!(broker.call(&request), Ok("fixture value".into()));
    }
    assert_eq!(broker.executions(), 1);
    if !disconnected {
        assert_eq!(broker.call(&request), Err(BrokerError::Denied));
    }
    drop(broker);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let state: (i64, i64, i64) = db.query_row("SELECT (SELECT consumed FROM tool_approvals WHERE id='one'), (SELECT pending FROM tool_executions WHERE approval_id='one'), (SELECT used FROM tool_budget)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!(state, (1, i64::from(disconnected), 1));
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore = "requires disposable Actions namespace fixture"]
fn agent_verifies_approved_runner_read() {
    use std::time::UNIX_EPOCH;
    let root = std::env::temp_dir().join(format!("jarvis-runner-agent-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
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
    let request = ToolRequest {
        tool: "runner_read".into(),
        action: "read".into(),
        resource: "fixture/item".into(),
        data_class: DataClass::Public,
        arguments: serde_json::json!({"text": RUNNER_OPERATION_ID, "endpoint": RUNNER_ENDPOINT}),
    };
    let expiry = SystemTime::now() + Duration::from_secs(60);
    store
        .issue_tool_approval("one", "task", 1, &request, expiry)
        .unwrap();
    drop(store);
    let owner = serde_json::json!({"store":root,"task":"task","revision":1,"approval":"one","read_approval":"verify","read_tool":"runner_read","resource":"fixture/item","data_class":"public","permitted_text":"","expected":"","expires_unix":expiry.duration_since(UNIX_EPOCH).unwrap().as_secs(),"mode":"observe","context":"Read the fixture","max_steps":2});
    let script = serde_json::json!([{ "kind":"tool", "request":request }, { "kind":"claim", "value":"fixture value" }]);
    std::fs::write(root.join("owner.json"), owner.to_string()).unwrap();
    std::fs::write(root.join("script.json"), script.to_string()).unwrap();
    let output = std::process::Command::new("/agent")
        .stdin(std::process::Stdio::inherit())
        .args(["agent", "--owner"])
        .arg(root.join("owner.json"))
        .arg("--mock-response")
        .arg(root.join("script.json"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["status"], "verified");
    assert_eq!(report["observed"], "fixture value");
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let state: (i64, i64, i64) = db.query_row("SELECT (SELECT consumed FROM tool_approvals WHERE id='one'), (SELECT pending FROM tool_executions WHERE approval_id='one'), (SELECT used FROM tool_budget)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!(state, (1, 0, 1));
    let digest: String = db.query_row("SELECT json_extract(event,'$.evidence_sha256') FROM events WHERE json_valid(event) AND json_extract(event,'$.status')='verified'", [], |r| r.get(0)).unwrap();
    assert_eq!(
        Some(digest),
        jarvis::tool_policy::verify_runner_evidence(&request, "fixture value")
    );
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}
