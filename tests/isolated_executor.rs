use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{Broker, BrokerError, DataClass, Scope, TaskContract, ToolRequest};
use serde_json::json;
use std::time::{Duration, SystemTime};

fn reject_executor_approval(
    root: &std::path::Path,
    store: &mut SqliteStore,
    request: &ToolRequest,
    contract: &TaskContract,
) {
    use std::os::unix::fs::PermissionsExt;
    use std::process::{Command, Stdio};
    use std::time::{Instant, UNIX_EPOCH};
    let expires = (SystemTime::now() + Duration::from_secs(60))
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    store
        .create_tool_proposal("victim", "task", 1, request, contract, expires)
        .unwrap();
    let proposal = store.tool_proposal("victim").unwrap().unwrap();
    let config = root.join("worker.json");
    std::fs::write(&config, json!({"store": root, "owners": []}).to_string()).unwrap();
    let socket_dir =
        std::env::temp_dir().join(format!("jarvis-daemon-isolation-{}", std::process::id()));
    std::fs::DirBuilder::new().create(&socket_dir).unwrap();
    std::fs::set_permissions(&socket_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let socket = socket_dir.join("daemon.sock");
    struct Child(std::process::Child);
    impl Drop for Child {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _daemon = Child(
        Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["daemon", "--config"])
            .arg(config)
            .arg("--socket")
            .arg(&socket)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while !socket.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(socket.exists());
    // Deliberately make the socket reachable so this tests SO_PEERCRED, not just DAC.
    std::fs::set_permissions(&socket_dir, std::fs::Permissions::from_mode(0o711)).unwrap();
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o666)).unwrap();
    let wire = json!({"command":"proposal_approve", "task":"victim", "resource":serde_json::to_string(&proposal).unwrap()}).to_string();
    let program = "import socket,sys; s=socket.socket(socket.AF_UNIX); s.settimeout(2); s.connect(sys.argv[1]); s.sendall(sys.argv[2].encode()); s.shutdown(socket.SHUT_WR);\ntry: data=s.recv(1024)\nexcept ConnectionResetError: data=b''\nassert data == b''";
    let result = Command::new("sudo")
        .args(["-u", "jarvis-executor", "python3", "-c", program])
        .arg(&socket)
        .arg(wire)
        .status()
        .unwrap();
    assert!(result.success(), "executor bypassed approval channel");
    assert_eq!(
        store.tool_proposal("victim").unwrap().unwrap().status,
        "pending"
    );
}

#[test]
#[ignore = "requires provisioned separate-UID executor on disposable CI"]
fn separate_uid_executor_read_requires_exact_approval_and_never_replays() {
    let root = std::env::temp_dir().join(format!("jarvis-isolation-{}", std::process::id()));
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
    store.initialize_tool_budget(4).unwrap();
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
    let attack_contract = TaskContract {
        scopes: vec![Scope::Read],
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/item".into(),
        denied_resources: vec![],
        data_class: DataClass::Public,
        permitted_text: "".into(),
        expires_at: SystemTime::now() + Duration::from_secs(60),
    };
    reject_executor_approval(&root, &mut store, &request, &attack_contract);
    let attack = "import socket,sys; s=socket.socket(socket.AF_UNIX); s.settimeout(2); s.connect(sys.argv[1]); s.sendall(sys.argv[2].encode()); s.shutdown(socket.SHUT_WR);\ntry: data=s.recv(1024)\nexcept ConnectionResetError: data=b''\nassert data == b''";
    let status = std::process::Command::new("sudo")
        .args(["-u", "jarvis-executor", "python3", "-c", attack])
        .arg(std::env::var_os("JARVIS_EXECUTOR_SOCKET").unwrap())
        .arg(serde_json::to_string(&request).unwrap())
        .status()
        .unwrap();
    assert!(
        status.success(),
        "executor accepted a request from a non-core UID"
    );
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
    let mut forged = ToolRequest {
        resource: "mock/other".into(),
        ..request
    };
    assert_eq!(broker.call(&forged), Err(BrokerError::Denied));
    forged.resource = "mock/item".into();
    assert_eq!(broker.call(&forged), Ok("separate-uid fixture".into()));
    assert_eq!(broker.call(&forged), Err(BrokerError::Denied));
    // A socket owned by the core UID must not be sent an authorized request.
    let fake_path =
        std::env::temp_dir().join(format!("jarvis-fake-executor-{}", std::process::id()));
    let listener = std::os::unix::net::UnixListener::bind(&fake_path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let fake = std::thread::spawn(move || {
        use std::io::Read;
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let (mut stream, _) = loop {
            match listener.accept() {
                Ok(pair) => break pair,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(e) => panic!("fake executor did not receive connection: {e}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut byte = [0];
        stream.read(&mut byte).unwrap()
    });
    let original_socket = std::env::var_os("JARVIS_EXECUTOR_SOCKET").unwrap();
    std::env::set_var("JARVIS_EXECUTOR_SOCKET", &fake_path);
    let spoof_root =
        std::env::temp_dir().join(format!("jarvis-spoof-store-{}", std::process::id()));
    let mut spoof_store = SqliteStore::create(&spoof_root).unwrap();
    spoof_store
        .create_task(
            &Task {
                id: "spoof".into(),
                version: 1,
                title: "spoof".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    spoof_store.initialize_tool_budget(1).unwrap();
    spoof_store
        .issue_tool_approval(
            "spoof",
            "spoof",
            1,
            &forged,
            SystemTime::now() + Duration::from_secs(60),
        )
        .unwrap();
    let spoof_contract = TaskContract {
        scopes: vec![Scope::Read],
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/item".into(),
        denied_resources: vec![],
        data_class: DataClass::Public,
        permitted_text: "".into(),
        expires_at: SystemTime::now() + Duration::from_secs(60),
    };
    let mut spoof_broker = Broker::with_approval(
        spoof_contract,
        spoof_store,
        "spoof".into(),
        "spoof".into(),
        1,
    );
    assert_eq!(
        spoof_broker.call(&forged),
        Err(BrokerError::OutcomeUncertain)
    );
    assert_eq!(
        fake.join().unwrap(),
        0,
        "request leaked to an unauthenticated peer"
    );
    std::env::set_var("JARVIS_EXECUTOR_SOCKET", original_socket);
    let status = std::process::Command::new("sudo")
        .args(["-u", "jarvis-executor", "test", "-r"])
        .arg(root.join("jarvis.sqlite3"))
        .status()
        .unwrap();
    assert!(!status.success(), "executor read the authority store");
    let status = std::process::Command::new("sudo")
        .args(["-u", "jarvis-executor", "test", "-w"])
        .arg(root.join("jarvis.sqlite3"))
        .status()
        .unwrap();
    assert!(!status.success(), "executor wrote the authority store");
    drop(broker);
    let mut store = SqliteStore::open(&root).unwrap();
    let expires = SystemTime::now() + Duration::from_secs(60);
    store
        .issue_diagnostic_grant(
            "grant-distinct",
            "task",
            1,
            &forged,
            expires,
            2,
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();
    let grant_contract = || TaskContract {
        scopes: vec![Scope::Read],
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/item".into(),
        denied_resources: vec![],
        data_class: DataClass::Public,
        permitted_text: "".into(),
        expires_at: expires,
    };
    let mut grant_broker = Broker::with_approval(
        grant_contract(),
        store,
        "grant-distinct".into(),
        "task".into(),
        1,
    )
    .with_diagnostic_grant();
    let wrong = ToolRequest {
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/other".into(),
        data_class: DataClass::Public,
        arguments: json!({"text":""}),
    };
    assert_eq!(grant_broker.call(&wrong), Err(BrokerError::Denied));
    assert_eq!(
        grant_broker.call(&forged),
        Ok("separate-uid fixture".into()),
        "diagnostic grant must dispatch to separate UID"
    );
    drop(grant_broker);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let (approval, pending): (String, i64) = db
        .query_row(
            "SELECT approval_id,pending FROM tool_executions WHERE approval_id LIKE 'grant-use:%'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_ne!(approval, "grant-distinct");
    assert_eq!(pending, 0);
    drop(db);
    let log_path = std::env::var_os("JARVIS_EXECUTOR_REQUEST_LOG").unwrap();
    let before = std::fs::read(&log_path).unwrap();
    let mut store = SqliteStore::open(&root).unwrap();
    store
        .revoke_diagnostic_grant(
            "grant-distinct",
            "task",
            1,
            &std::sync::atomic::AtomicBool::new(false),
        )
        .unwrap();
    let mut grant_broker = Broker::with_approval(
        grant_contract(),
        store,
        "grant-distinct".into(),
        "task".into(),
        1,
    )
    .with_diagnostic_grant();
    assert_eq!(grant_broker.call(&forged), Err(BrokerError::Denied));
    assert_eq!(
        std::fs::read(&log_path).unwrap(),
        before,
        "revoked grant dispatched a request"
    );
    drop(grant_broker);
    let mut store = SqliteStore::open(&root).unwrap();
    store
        .create_task(
            &Task {
                id: "crash".into(),
                version: 1,
                title: "crash".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    // The executor exits after receiving this already-approved request.
    let crash = ToolRequest {
        resource: "mock/crash".into(),
        ..forged
    };
    store
        .issue_tool_approval(
            "crash",
            "crash",
            1,
            &crash,
            SystemTime::now() + Duration::from_secs(60),
        )
        .unwrap();
    let contract = TaskContract {
        scopes: vec![Scope::Read],
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/crash".into(),
        denied_resources: vec![],
        data_class: DataClass::Public,
        permitted_text: "".into(),
        expires_at: SystemTime::now() + Duration::from_secs(60),
    };
    let mut broker = Broker::with_approval(contract, store, "crash".into(), "crash".into(), 1);
    assert_eq!(broker.call(&crash), Err(BrokerError::OutcomeUncertain));
    assert_eq!(
        broker.call(&crash),
        Err(BrokerError::ReconciliationRequired)
    );
    drop(broker);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let state: (i64, i64) = db.query_row("SELECT (SELECT consumed FROM tool_approvals WHERE id='crash'), (SELECT pending FROM tool_executions WHERE approval_id='crash')", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(state, (1, 1));
    drop(db);
    let contract = TaskContract {
        scopes: vec![Scope::Read],
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/crash".into(),
        denied_resources: vec![],
        data_class: DataClass::Public,
        permitted_text: "".into(),
        expires_at: SystemTime::now() + Duration::from_secs(60),
    };
    let mut restarted = Broker::with_approval(
        contract,
        SqliteStore::open(&root).unwrap(),
        "crash".into(),
        "crash".into(),
        1,
    );
    assert_eq!(
        restarted.call(&crash),
        Err(BrokerError::ReconciliationRequired)
    );
    drop(restarted);
    let snapshot = root.join("snapshot");
    let source = SqliteStore::open(&root).unwrap();
    source.backup(&snapshot).unwrap();
    drop(source);
    let mut snapshot_store = SqliteStore::open(&snapshot).unwrap();
    snapshot_store
        .reconcile_restore_marker(0, 0, 1, "checked synthetic crash")
        .unwrap();
    let contract = TaskContract {
        scopes: vec![Scope::Read],
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/crash".into(),
        denied_resources: vec![],
        data_class: DataClass::Public,
        permitted_text: "".into(),
        expires_at: SystemTime::now() + Duration::from_secs(60),
    };
    let mut restored =
        Broker::with_approval(contract, snapshot_store, "crash".into(), "crash".into(), 1);
    assert!(matches!(
        restored.call(&crash),
        Err(BrokerError::ReconciliationRequired | BrokerError::Denied)
    ));
    let secret_dir =
        std::path::PathBuf::from(std::env::var_os("JARVIS_TEST_SECRET_STORE").unwrap());
    let secret = jarvis::secret_store::SecretStore::open(&secret_dir)
        .unwrap()
        .read(&jarvis::secret_store::CredentialRef::parse("fixture").unwrap())
        .unwrap();
    assert_eq!(secret.expose(), b"synthetic-cross-boundary-secret-9f2d");
    let log =
        std::fs::read_to_string(std::env::var_os("JARVIS_EXECUTOR_REQUEST_LOG").unwrap()).unwrap();
    assert_eq!(
        log.lines()
            .filter(|line| line.contains("mock/crash"))
            .count(),
        1
    );
    assert!(!log.contains("synthetic-cross-boundary-secret-9f2d"));
}
