use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{DataClass, Scope, TaskContract, ToolRequest};
use std::{
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

#[test]
fn submitted_decision_timeout_is_unknown_and_recoverable() {
    let root =
        std::env::temp_dir().join(format!("jarvis-decision-boundary-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut store = SqliteStore::create(&root).unwrap();
    store
        .create_task(
            &Task {
                id: "task".into(),
                version: 1,
                title: "task".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    let text = "hostile\u{1b}[2J\u{202e}approve";
    let request = ToolRequest {
        tool: "write".into(),
        action: "write".into(),
        resource: "mock/item".into(),
        data_class: DataClass::Public,
        arguments: serde_json::json!({"text":text}),
    };
    let contract = TaskContract {
        scopes: vec![Scope::Write],
        tool: "write".into(),
        action: "write".into(),
        resource: "mock/item".into(),
        denied_resources: vec![],
        data_class: DataClass::Public,
        permitted_text: text.into(),
        expires_at: SystemTime::now() + Duration::from_secs(300),
    };
    let expires = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 120;
    store
        .create_tool_proposal("one", "task", 1, &request, &contract, expires)
        .unwrap();
    for id in ["race", "expired"] {
        store
            .create_tool_proposal(id, "task", 1, &request, &contract, expires)
            .unwrap();
    }
    store
        .create_task(
            &Task {
                id: "cancel-task".into(),
                version: 1,
                title: "cancel".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    store
        .create_tool_proposal("cancel", "cancel-task", 1, &request, &contract, expires)
        .unwrap();
    store.enqueue_task("cancel-task", "mock/item").unwrap();
    store.queue_cancel("cancel-task", 1).unwrap();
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
    let mut client = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["agent", "proposal", "--socket"])
        .arg(&socket)
        .args(["--id", "one"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(client.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    assert!(!line.contains('\u{1b}') && !line.contains('\u{202e}'));
    assert!(line.contains("\\u001b") && line.contains("\\u{202e}"));
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    assert_eq!(unsafe { libc::kill(daemon.id() as i32, libc::SIGSTOP) }, 0);
    client
        .stdin
        .take()
        .unwrap()
        .write_all(b"approve\n")
        .unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(unsafe { libc::kill(client.id() as i32, libc::SIGTERM) }, 0);
    let output = client.wait_with_output().unwrap();
    assert_eq!(unsafe { libc::kill(daemon.id() as i32, libc::SIGCONT) }, 0);
    assert!(!output.status.success());
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("decision_unknown"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let until = Instant::now() + Duration::from_secs(5);
    loop {
        let status: String = db
            .query_row(
                "SELECT status FROM tool_proposals WHERE id='one'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        if status == "approved" {
            break;
        }
        assert!(
            Instant::now() < until,
            "decision was not committed: {status}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    let recovered = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["agent", "proposal", "--socket"])
        .arg(&socket)
        .args(["--id", "one"])
        .output()
        .unwrap();
    assert!(recovered.status.success());
    assert!(String::from_utf8_lossy(&recovered.stdout).contains("approved"));
    let snapshot = |id: &str| {
        let store = SqliteStore::open(&root).unwrap();
        serde_json::to_string(&store.tool_proposal(id).unwrap().unwrap()).unwrap()
    };
    let send = |id: &str, command: &str, snapshot: &str| {
        let mut stream = UnixStream::connect(&socket).unwrap();
        let body =
            serde_json::json!({"command": command, "task": id, "resource": snapshot}).to_string();
        stream.write_all(body.as_bytes()).unwrap();
        stream.shutdown(std::net::Shutdown::Write).unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    };
    let race = snapshot("race");
    std::thread::scope(|scope| {
        let a = scope.spawn(|| send("race", "proposal_approve", &race));
        let b = scope.spawn(|| send("race", "proposal_deny", &race));
        let results = [a.join().unwrap(), b.join().unwrap()];
        assert_eq!(results.iter().filter(|r| *r == "ok").count(), 1);
        assert_eq!(results.iter().filter(|r| *r == "error").count(), 1);
    });
    assert_eq!(send("race", "proposal_approve", &race), "error");
    db.execute("UPDATE tool_proposals SET expires=1 WHERE id='expired'", [])
        .unwrap();
    assert_eq!(
        send("expired", "proposal_approve", &snapshot("expired")),
        "error"
    );
    assert_eq!(
        send("cancel", "proposal_approve", &snapshot("cancel")),
        "error"
    );
    let count: i64 = db
        .query_row("SELECT count(*) FROM tool_approvals", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, 0);
    assert_eq!(unsafe { libc::kill(daemon.id() as i32, libc::SIGTERM) }, 0);
    assert!(daemon.wait().unwrap().success());
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}
