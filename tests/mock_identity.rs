use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{
    validate_request, BrokerError, DataClass, Scope, TaskContract, ToolRequest,
};
use serde_json::json;
use std::time::{Duration, SystemTime};

#[test]
fn mock_identity_is_exact_and_legacy_locks_fail_closed() {
    let path = std::env::temp_dir().join(format!("jarvis-identity-{}", std::process::id()));
    let mut store = SqliteStore::create(&path).unwrap();
    for id in ["one", "two", "other", "legacy"] {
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
    }
    let expires = SystemTime::now() + Duration::from_secs(120);
    let mut request = ToolRequest {
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/item".into(),
        data_class: DataClass::Public,
        arguments: json!({"text": ""}),
    };
    let mut contract = TaskContract {
        scopes: vec![Scope::Read],
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/item".into(),
        denied_resources: vec![],
        data_class: DataClass::Public,
        permitted_text: String::new(),
        expires_at: expires,
    };
    assert!(validate_request(&contract, &request).is_ok());
    for alias in [
        "mock//item",
        "mock/./item",
        "mock/a/../item",
        "mock/%69tem",
        "./mock/item",
        "mock/item/",
    ] {
        request.resource = alias.into();
        contract.resource = alias.into();
        assert_eq!(
            validate_request(&contract, &request),
            Err(BrokerError::InvalidResource)
        );
        assert!(store
            .issue_tool_approval("bad", "one", 1, &request, expires)
            .is_err());
    }
    assert!(store.enqueue_task("one", "mock/./item").is_err());
    store.enqueue_task("one", "mock/item").unwrap();
    store.enqueue_task("two", "mock/item").unwrap();
    store.enqueue_task("other", "mock/other").unwrap();
    store.enqueue_task("legacy", "opaque").unwrap();
    store.initialize_tool_budget(2).unwrap();
    store.set_task_capacity(3).unwrap();
    let claim = store.claim_task_identity("one").unwrap().unwrap();
    assert!(!store.claim_task("two").unwrap());
    drop(store);
    let db = rusqlite::Connection::open(path.join("jarvis.sqlite3")).unwrap();
    db.execute(
        "UPDATE task_queue SET resource='mock/./item', state='running' WHERE task_id='legacy'",
        [],
    )
    .unwrap();
    db.execute(
        "INSERT INTO task_resource_locks(resource, task_id) VALUES('mock/./item', 'legacy')",
        [],
    )
    .unwrap();
    drop(db);
    let mut store = SqliteStore::open(&path).unwrap();
    assert!(!store.claim_task("two").unwrap());
    assert!(!store.claim_task("other").unwrap());
    request.resource = "mock/item".into();
    contract.resource = "mock/item".into();
    assert!(store
        .issue_tool_approval("good", "one", 1, &request, expires)
        .is_ok());
    let mut broker =
        jarvis::tool_policy::Broker::with_approval(contract, store, "good".into(), "one".into(), 1)
            .with_claim(claim);
    assert_eq!(broker.call(&request), Err(BrokerError::Denied));
    drop(broker);
    std::fs::remove_dir_all(path).unwrap();
}
