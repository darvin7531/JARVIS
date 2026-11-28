use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{DataClass, Scope, TaskContract, ToolRequest};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn contract() -> TaskContract {
    TaskContract {
        scopes: vec![Scope::Write],
        tool: "write".into(),
        action: "write".into(),
        resource: "mock/item".into(),
        denied_resources: vec![],
        data_class: DataClass::Public,
        permitted_text: "hello".into(),
        expires_at: SystemTime::now() + Duration::from_secs(300),
    }
}

fn request() -> ToolRequest {
    ToolRequest {
        tool: "write".into(),
        action: "write".into(),
        resource: "mock/item".into(),
        data_class: DataClass::Public,
        arguments: serde_json::json!({"text":"hello"}),
    }
}

#[test]
fn proposal_survives_restart_and_decision_is_bound_and_single_use() {
    let dir = std::env::temp_dir().join(format!("jarvis-proposal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let expires = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 120;
    let mut store = SqliteStore::create(&dir).unwrap();
    let task = Task {
        id: "task".into(),
        version: 1,
        title: "title".into(),
    };
    store.create_task(&task, "created", &[]).unwrap();
    store
        .create_tool_proposal("one", "task", 1, &request(), &contract(), expires)
        .unwrap();
    drop(store);
    let mut store = SqliteStore::open(&dir).unwrap();
    let mut saved = store.tool_proposal("one").unwrap().unwrap();
    assert_eq!(saved.status, "pending");
    assert_eq!(saved.request, serde_json::to_string(&request()).unwrap());
    saved.contract.push('x');
    assert!(store.decide_tool_proposal(&saved, true).is_err());
    saved = store.tool_proposal("one").unwrap().unwrap();
    store.decide_tool_proposal(&saved, true).unwrap();
    assert!(store.decide_tool_proposal(&saved, true).is_err());
    drop(store);
    let store = SqliteStore::open(&dir).unwrap();
    assert_eq!(
        store.tool_proposal("one").unwrap().unwrap().status,
        "approved"
    );
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}
