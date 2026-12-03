use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{Broker, BrokerError, DataClass, Scope, TaskContract, ToolRequest};
use serde_json::json;
use std::os::fd::AsRawFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::time::{Duration, Instant, SystemTime};

#[test]
#[ignore = "requires provisioned disposable CI"]
fn saturated_connect_is_bounded() {
    let path = std::env::temp_dir().join(format!("jarvis-full-socket-{}", std::process::id()));
    let listener = UnixListener::bind(&path).unwrap();
    assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0);
    let _queued = UnixStream::connect(&path).unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--ignored",
            "--exact",
            "saturated_connect_worker",
            "--nocapture",
        ])
        .env("JARVIS_TEST_SOCKET", &path)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    assert!(
        status.is_some_and(|s| s.success()),
        "broker blocked connecting to full socket"
    );
}

#[test]
#[ignore = "helper for saturated_connect_is_bounded"]
fn saturated_connect_worker() {
    let Some(path) = std::env::var_os("JARVIS_TEST_SOCKET") else {
        return;
    };
    std::env::set_var("JARVIS_EXECUTOR_SOCKET", path);
    let root = std::env::temp_dir().join(format!("jarvis-full-store-{}", std::process::id()));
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
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/item".into(),
        data_class: DataClass::Public,
        arguments: json!({"text":""}),
    };
    store
        .issue_tool_approval(
            "one",
            "task",
            1,
            &request,
            SystemTime::now() + Duration::from_secs(60),
        )
        .unwrap();
    let contract = TaskContract {
        scopes: vec![Scope::Read],
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/item".into(),
        denied_resources: vec![],
        data_class: DataClass::Public,
        permitted_text: "".into(),
        expires_at: SystemTime::now() + Duration::from_secs(60),
    };
    let mut broker = Broker::with_approval(contract, store, "one".into(), "task".into(), 1);
    assert_eq!(broker.call(&request), Err(BrokerError::OutcomeUncertain));
    assert_eq!(
        broker.call(&request),
        Err(BrokerError::ReconciliationRequired)
    );
}
