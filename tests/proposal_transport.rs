use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{DataClass, Scope, TaskContract, ToolRequest};
use std::{
    io::Write,
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[test]
fn maximum_escape_heavy_proposal_can_be_decided_through_daemon() {
    check_proposal(false);
}

#[test]
fn policy_valid_escape_heavy_proposal_can_be_decided_through_daemon() {
    check_proposal(true);
}

fn check_proposal(policy_valid: bool) {
    let root = std::env::temp_dir().join(format!(
        "proposal-transport-{}-{policy_valid}",
        std::process::id()
    ));
    let mut store = SqliteStore::create(&root).unwrap();
    let task = "\u{1}".repeat(1024);
    store
        .create_task(
            &Task {
                id: task.clone(),
                version: 1,
                title: "test".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    let expires = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 300;
    let mut request = ToolRequest {
        tool: "write".into(),
        action: "write".into(),
        resource: "mock/item".into(),
        data_class: DataClass::Public,
        arguments: serde_json::json!({"text": ""}),
    };
    let base = serde_json::to_string(&request).unwrap().len();
    if !policy_valid {
        request.arguments = serde_json::json!({"text": "\\".repeat((65536 - base) / 2)});
    }
    let mut contract = TaskContract {
        scopes: vec![Scope::Write],
        tool: "write".into(),
        action: "write".into(),
        resource: "mock/item".into(),
        denied_resources: vec![],
        data_class: DataClass::Public,
        permitted_text: String::new(),
        expires_at: UNIX_EPOCH + Duration::from_secs(expires as u64),
    };
    if policy_valid {
        contract.denied_resources.push(String::new());
    }
    let base = serde_json::json!({"scopes":["write"], "tool":contract.tool, "action":contract.action, "resource":contract.resource, "denied_resources":contract.denied_resources, "data_class":contract.data_class, "permitted_text":contract.permitted_text, "expires_at":expires}).to_string().len();
    if policy_valid {
        contract.denied_resources[0] = "\\".repeat((65536 - base) / 2);
        assert!(jarvis::tool_policy::validate_request(&contract, &request).is_ok());
    } else {
        contract.permitted_text = "\\".repeat((65536 - base) / 2);
    }
    let id = "\\".repeat(1024);
    store
        .create_tool_proposal(&id, &task, 1, &request, &contract, expires)
        .unwrap();
    let too_long = "x".repeat(1025);
    store
        .create_task(
            &Task {
                id: too_long.clone(),
                version: 1,
                title: "test".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    assert!(store
        .create_tool_proposal("oversize-task", &too_long, 1, &request, &contract, expires)
        .is_err());
    if !policy_valid {
        request.arguments = serde_json::json!({"text": "\\".repeat(65536)});
        assert!(store
            .create_tool_proposal("too-large-request", &task, 1, &request, &contract, expires)
            .is_err());
    }
    let proposal = store.tool_proposal(&id).unwrap().unwrap();
    if !policy_valid {
        assert!((65535..=65536).contains(&proposal.request.len()));
    }
    assert!((65535..=65536).contains(&proposal.contract.len()));
    let snapshot = serde_json::to_string(&proposal).unwrap();
    let wire = serde_json::json!({"command":"proposal_approve", "task":id, "resource":snapshot})
        .to_string();
    assert!(wire.len() > 262144, "wire length {}", wire.len());
    drop(store);
    let socket = root.join("daemon.sock");
    let config = root.join("worker.json");
    std::fs::write(
        &config,
        serde_json::json!({"store":root,"owners":[]}).to_string(),
    )
    .unwrap();
    let mut daemon = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["daemon", "--config"])
        .arg(&config)
        .arg("--socket")
        .arg(&socket)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(10);
    while !socket.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(socket.exists());
    let mut cli = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["agent", "proposal", "--socket"])
        .arg(&socket)
        .arg("--id")
        .arg(&id)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    cli.stdin.take().unwrap().write_all(b"approve\n").unwrap();
    let result = cli.wait_with_output().unwrap();
    use std::io::Read;
    let mut oversized = std::os::unix::net::UnixStream::connect(&socket).unwrap();
    oversized
        .set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    oversized
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut payload = b"{\"command\":\"ping\",\"task\":\"\",\"resource\":\"\"}".to_vec();
    payload.resize(1024 * 1024 + 1, b' ');
    let _ = oversized.write_all(&payload);
    let _ = oversized.shutdown(std::net::Shutdown::Write);
    let mut response = String::new();
    let _ = oversized.read_to_string(&mut response);
    assert_ne!(response, "ok");
    drop(oversized);
    let ping = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["client", "--socket"])
        .arg(&socket)
        .arg("ping")
        .output()
        .unwrap();
    assert!(ping.status.success());
    unsafe {
        libc::kill(daemon.id() as i32, libc::SIGTERM);
    }
    assert!(daemon.wait().unwrap().success());
    assert!(
        result.status.success(),
        "wire {}: {}",
        wire.len(),
        String::from_utf8_lossy(&result.stderr)
    );
    let store = SqliteStore::open(&root).unwrap();
    assert_eq!(
        store.tool_proposal(&id).unwrap().unwrap().status,
        "approved"
    );
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}
