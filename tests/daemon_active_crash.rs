use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{DataClass, ToolRequest};
use serde_json::json;
use std::{
    io::Read,
    net::TcpListener,
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Process(Child);
impl Drop for Process {
    fn drop(&mut self) {
        // The daemon can leave a worker behind when it dies unexpectedly.
        let _ = unsafe { libc::kill(-(self.0.id() as i32), libc::SIGKILL) };
        let _ = self.0.wait();
    }
}

#[test]
fn daemon_worker_killed_after_dispatch_never_replays_and_keeps_resource_isolated() {
    let root = std::env::temp_dir().join(format!("daemon-active-crash-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    for id in ["task", "same", "other"] {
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
    store.set_task_capacity(3).unwrap();
    store.initialize_tool_budget(2).unwrap();
    let expiry = SystemTime::now() + Duration::from_secs(300);
    let request = ToolRequest {
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/item".into(),
        data_class: DataClass::Public,
        arguments: json!({"text":""}),
    };
    for id in ["first", "verify"] {
        store
            .issue_tool_approval(id, "task", 1, &request, expiry)
            .unwrap();
    }
    store.enqueue_task("task", "mock/item").unwrap();
    store.queue_wait("task", 1, "ready", None).unwrap();
    drop(store);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute("INSERT INTO mock_state(resource, value, data_class) VALUES ('mock/item', 'seeded', 'public')", []).unwrap();
    drop(db);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let owner = root.join("owner.json");
    let config = root.join("config.json");
    let workers = root.join("worker.json");
    std::fs::write(&owner, json!({"store":root,"task":"task","revision":1,"approval":"first","read_approval":"verify","resource":"mock/item","data_class":"public","permitted_text":"","expected":"","expires_unix":expiry.duration_since(UNIX_EPOCH).unwrap().as_secs(),"mode":"observe","context":"Report the observed value as a claim."}).to_string()).unwrap();
    std::fs::write(&config, json!({"models":[{"name":"model","tier":"t1","capabilities":["text"],"allowed_data":["public"],"trusted_no_truncation":true,"port":port}],"limits":{"max_tokens":100},"budget":{"workspace":root,"limit_tokens":1000,"max_input_tokens":512}}).to_string()).unwrap();
    std::fs::write(
        &workers,
        json!({"store":root,"owners":[{"owner":owner,"config":config}]}).to_string(),
    )
    .unwrap();
    let launch = |socket: &std::path::Path| {
        Process(
            Command::new(env!("CARGO_BIN_EXE_jarvis"))
                .args(["daemon", "--config"])
                .arg(&workers)
                .arg("--socket")
                .arg(socket)
                .process_group(0)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        )
    };
    let mut daemon = launch(&root.join("first.sock"));
    let socket = root.join("first.sock");
    let until = Instant::now() + Duration::from_secs(10);
    while !socket.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(socket.exists());
    let event = |key: &str| {
        Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .arg("client")
            .arg("--socket")
            .arg(&socket)
            .args(["event", "task", "1", key])
            .status()
            .unwrap()
            .success()
    };
    assert!(!event("wrong"));
    assert!(matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
    assert!(event("ready"));
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut stream = loop {
        match listener.accept() {
            Ok((stream, _)) => break stream,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(10))
            }
            Err(e) => panic!("worker did not dispatch: {e}"),
        }
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut bytes = [0; 4096];
    let mut request_bytes = Vec::new();
    let length = loop {
        let n = stream.read(&mut bytes).unwrap();
        assert!(n > 0);
        request_bytes.extend_from_slice(&bytes[..n]);
        if let Some(end) = request_bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&request_bytes[..end]);
            let body: usize = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse().unwrap())
                })
                .unwrap();
            break end + 4 + body;
        }
    };
    while request_bytes.len() < length {
        let n = stream.read(&mut bytes).unwrap();
        assert!(n > 0);
        request_bytes.extend_from_slice(&bytes[..n]);
    }
    let wait = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .arg("client")
        .arg("--socket")
        .arg(root.join("first.sock"))
        .args(["wait", "task", "1", "ready"])
        .output()
        .unwrap();
    assert!(!wait.status.success());
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let before: (String, i64, i64, i64, i64) = db.query_row("SELECT (SELECT state FROM task_queue WHERE task_id='task'), (SELECT pending FROM agent_runtime WHERE task_id='task'), (SELECT consumed FROM tool_approvals WHERE id='first'), (SELECT count(*) FROM inference_budget WHERE task_id='task' AND pending=1), (SELECT count(*) FROM task_resource_locks WHERE task_id='task')", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap();
    assert_eq!(before, ("running".into(), 1, 1, 1, 1));
    drop(db);
    // Freeze and wait for the supervisor before identifying the socket-owning child.
    assert_eq!(
        unsafe { libc::kill(daemon.0.id() as i32, libc::SIGSTOP) },
        0
    );
    let mut status = 0;
    assert_eq!(
        unsafe { libc::waitpid(daemon.0.id() as i32, &mut status, libc::WUNTRACED) },
        daemon.0.id() as i32
    );
    assert!(libc::WIFSTOPPED(status));
    let peer = stream.peer_addr().unwrap();
    let local = stream.local_addr().unwrap();
    let tcp = std::fs::read_to_string("/proc/net/tcp").unwrap();
    let connections: Vec<_> = tcp
        .lines()
        .filter_map(|line| {
            let fields: Vec<_> = line.split_whitespace().collect();
            (fields.len() > 9
                && fields[1] == format!("0100007F:{:04X}", peer.port())
                && fields[2] == format!("0100007F:{:04X}", local.port())
                && fields[3] == "01")
                .then(|| format!("socket:[{}]", fields[9]))
        })
        .collect();
    assert_eq!(
        connections.len(),
        1,
        "expected one live provider connection"
    );
    let children = std::fs::read_to_string(format!(
        "/proc/{}/task/{}/children",
        daemon.0.id(),
        daemon.0.id()
    ))
    .unwrap();
    let workers: Vec<i32> = children
        .split_whitespace()
        .filter_map(|pid| {
            let tasks = std::fs::read_dir(format!("/proc/{pid}/task")).ok()?;
            let owns_socket = tasks.filter_map(Result::ok).any(|task| {
                std::fs::read_to_string(task.path().join("children"))
                    .unwrap_or_default()
                    .split_whitespace()
                    .any(|child| {
                        std::fs::read_dir(format!("/proc/{child}/fd")).is_ok_and(|fds| {
                            fds.filter_map(Result::ok).any(|fd| {
                                std::fs::read_link(fd.path()).is_ok_and(|target| {
                                    target == std::path::Path::new(&connections[0])
                                })
                            })
                        })
                    })
            });
            owns_socket.then(|| pid.parse().unwrap())
        })
        .collect();
    assert_eq!(
        workers.len(),
        1,
        "expected one worker with provider subprocess"
    );
    assert_eq!(unsafe { libc::kill(workers[0], libc::SIGKILL) }, 0);
    // Let the supervisor reap the worker before checking quarantine.
    assert_eq!(
        unsafe { libc::kill(daemon.0.id() as i32, libc::SIGCONT) },
        0
    );
    let until = Instant::now() + Duration::from_secs(10);
    while std::path::Path::new(&format!("/proc/{}", workers[0])).exists() && Instant::now() < until
    {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !std::path::Path::new(&format!("/proc/{}", workers[0])).exists(),
        "supervisor did not reap worker"
    );
    std::thread::sleep(Duration::from_millis(1600));
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let (state, generation, retries): (String, i64, i64) = db.query_row(
        "SELECT state, claim_generation, (SELECT count(*) FROM events WHERE task_id='task' AND event='task_pre_dispatch_retry') FROM task_queue WHERE task_id='task'", [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).unwrap();
    assert_eq!((state.as_str(), generation, retries), ("running", 1, 0));
    drop(db);
    daemon.0.kill().unwrap();
    assert_eq!(
        stream.read(&mut bytes).unwrap(),
        0,
        "worker still holds provider connection"
    );
    assert!(!daemon.0.wait().unwrap().success());
    drop(daemon);
    drop(stream);
    let mut store = SqliteStore::open(&root).unwrap();
    store.enqueue_task("same", "mock/item").unwrap();
    store.enqueue_task("other", "mock/other").unwrap();
    drop(store);
    let socket = root.join("restart.sock");
    let mut restarted = launch(&socket);
    let until = Instant::now() + Duration::from_secs(10);
    while !socket.exists() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(socket.exists());
    std::thread::sleep(Duration::from_millis(1600));
    assert!(restarted.0.try_wait().unwrap().is_none());
    assert!(matches!(listener.accept(), Err(e) if e.kind() == std::io::ErrorKind::WouldBlock));
    let mut store = SqliteStore::open(&root).unwrap();
    assert!(!store.recover_task("task").unwrap());
    assert!(!store.claim_task("same").unwrap());
    assert!(store.claim_task("other").unwrap());
    drop(store);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let after: (String, i64, i64, i64, i64, i64, i64) = db.query_row("SELECT (SELECT state FROM task_queue WHERE task_id='task'), (SELECT pending FROM agent_runtime WHERE task_id='task'), (SELECT count(*) FROM inference_budget WHERE task_id='task' AND pending=1), (SELECT count(*) FROM inference_budget WHERE task_id='task'), (SELECT count(*) FROM tool_executions), (SELECT count(*) FROM task_resource_locks WHERE task_id='task'), (SELECT count(*) FROM task_resource_locks WHERE task_id='other')", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?))).unwrap();
    assert_eq!(after, ("running".into(), 1, 1, 1, 1, 1, 1));
    drop(db);
    assert_eq!(
        unsafe { libc::kill(restarted.0.id() as i32, libc::SIGTERM) },
        0
    );
    assert!(restarted.0.wait().unwrap().success());
    std::fs::remove_dir_all(root).unwrap();
}
