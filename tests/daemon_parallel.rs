use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{DataClass, ToolRequest};
use serde_json::json;
use std::{
    io::{Read, Write},
    net::TcpListener,
    process::{Child, Command, Stdio},
    sync::mpsc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        unsafe {
            libc::kill(-(self.0.id() as i32), libc::SIGKILL);
        }
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn wait_until(label: &str, mut f: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(25);
    while !f() {
        assert!(Instant::now() < deadline, "timed out waiting for {label}");
        std::thread::yield_now();
    }
}
fn command() -> Command {
    Command::new(env!("CARGO_BIN_EXE_jarvis"))
}

#[test]
fn empty_queue_does_not_start_workers() {
    let root = std::env::temp_dir().join(format!("daemon-idle-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    store.set_task_capacity(64).unwrap();
    drop(store);
    let worker = root.join("worker.json");
    std::fs::write(&worker, json!({"store":root,"owners":[]}).to_string()).unwrap();
    let socket = root.join("daemon.sock");
    let mut daemon = Guard(
        command()
            .args(["daemon", "--config"])
            .arg(&worker)
            .arg("--socket")
            .arg(&socket)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    wait_until("idle daemon startup", || {
        socket.exists() || daemon.0.try_wait().unwrap().is_some()
    });
    assert!(socket.exists(), "daemon failed to start");
    let deadline = Instant::now() + Duration::from_secs(2);
    let mut seen = std::collections::HashSet::new();
    while Instant::now() < deadline {
        let children = std::fs::read_to_string(format!(
            "/proc/{}/task/{}/children",
            daemon.0.id(),
            daemon.0.id()
        ))
        .unwrap();
        seen.extend(children.split_whitespace().map(str::to_owned));
        std::thread::sleep(Duration::from_millis(1));
    }
    assert!(
        seen.len() <= 1,
        "idle daemon started {} workers",
        seen.len()
    );
    drop(daemon);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn blocked_inference_allows_only_disjoint_approved_work_and_shutdown_reaps_workers() {
    exercise_supervisor(false);
}

#[test]
fn killed_daemon_does_not_leave_executing_workers() {
    exercise_supervisor(true);
}

fn exercise_supervisor(kill_daemon: bool) {
    let root = std::env::temp_dir().join(format!(
        "daemon-parallel-{}-{kill_daemon}",
        std::process::id()
    ));
    let mut store = SqliteStore::create(&root).unwrap();
    store.set_task_capacity(2).unwrap();
    store.initialize_tool_budget(8).unwrap();
    for id in ["a", "b", "same", "extra", "third"] {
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
    let expiry = SystemTime::now() + Duration::from_secs(300);
    let expires = expiry.duration_since(UNIX_EPOCH).unwrap().as_secs();
    let request = ToolRequest {
        tool: "write".into(),
        action: "write".into(),
        resource: "mock/b".into(),
        data_class: DataClass::Public,
        arguments: json!({"text":"approved"}),
    };
    let read = ToolRequest {
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/b".into(),
        data_class: DataClass::Public,
        arguments: json!({"text":""}),
    };
    store
        .issue_tool_approval("bread", "b", 1, &read, expiry)
        .unwrap();
    store.enqueue_task("b", "mock/b").unwrap();
    drop(store);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let config = root.join("model.json");
    std::fs::write(&config, json!({"models":[{"name":"model","tier":"t1","capabilities":["text"],"allowed_data":["public"],"trusted_no_truncation":true,"port":port}],"limits":{"max_tokens":100},"budget":{"workspace":root,"limit_tokens":4096,"max_input_tokens":2048}}).to_string()).unwrap();
    let mut owners = Vec::new();
    for (id, resource, approval, read_approval) in [
        ("a", "mock/a", "awrite", "aread"),
        ("b", "mock/b", "bwrite", "bread"),
        ("same", "mock/a", "swrite", "sread"),
        ("extra", "mock/extra", "ewrite", "eread"),
        ("third", "mock/third", "twrite", "tread"),
    ] {
        let path = root.join(format!("{id}.json"));
        std::fs::write(&path, json!({"store":root,"task":id,"revision":1,"approval":approval,"read_approval":read_approval,"resource":resource,"data_class":"public","permitted_text":"approved","expected":"approved","expires_unix":expires,"mode":"write","context":"synthetic objective"}).to_string()).unwrap();
        owners.push(json!({"owner":path,"config":config}));
    }
    let worker = root.join("worker.json");
    // Initially only B is queued, so the first provider request parks its proposal.
    std::fs::write(&worker, json!({"store":root,"owners":owners}).to_string()).unwrap();
    let (ready_tx, ready_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();

    let proposal = json!({"kind":"tool","request":request}).to_string();
    let server = std::thread::spawn(move || {
        for index in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(25)))
                .unwrap();
            let mut bytes = Vec::new();
            let mut buf = [0; 4096];
            let start = loop {
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buf[..n]);
                if let Some(p) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    break p + 4;
                }
            };
            let headers = String::from_utf8_lossy(&bytes[..start]);
            let length: usize = headers
                .lines()
                .find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.eq_ignore_ascii_case("content-length")
                        .then(|| v.trim().parse().unwrap())
                })
                .unwrap();
            while bytes.len() < start + length {
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buf[..n]);
            }
            if index == 1 {
                ready_tx.send(()).unwrap();
                let _ = release_rx.recv_timeout(Duration::from_secs(30));
                return;
            }
            let body = format!(
                "{}\n{}\n",
                json!({"response":proposal,"done":false}),
                json!({"response":"","done":true,"done_reason":"stop","prompt_eval_count":20,"eval_count":10})
            );
            write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                body.len(),
                body
            )
            .unwrap();
        }
    });
    let result = command()
        .args(["worker", "--once", "--config"])
        .arg(&worker)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let mut store = SqliteStore::open(&root).unwrap();
    let saved = store.tool_proposal("bwrite").unwrap().unwrap();
    store.decide_tool_proposal(&saved, true).unwrap();
    store.enqueue_task("a", "mock/a").unwrap();
    drop(store);
    // Keep B queued until A has reached the provider barrier.
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute("UPDATE task_queue SET state='paused' WHERE task_id='b'", [])
        .unwrap();
    let socket = root.join("daemon.sock");
    use std::os::unix::process::CommandExt;
    let mut daemon_command = command();
    daemon_command
        .args(["daemon", "--config"])
        .arg(&worker)
        .arg("--socket")
        .arg(&socket)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    unsafe {
        daemon_command.pre_exec(|| {
            if libc::setsid() < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
    let mut daemon = Guard(daemon_command.spawn().unwrap());
    ready_rx
        .recv_timeout(Duration::from_secs(25))
        .expect("timed out waiting for A provider barrier");
    let mut store = SqliteStore::open(&root).unwrap();
    store.enqueue_task("same", "mock/a").unwrap();
    drop(store);
    db.execute(
        "UPDATE task_queue SET state='queued' WHERE task_id='b' AND state='paused'",
        [],
    )
    .unwrap();
    wait_until("B completion while A is blocked", || {
        db.query_row(
            "SELECT state='closed' FROM task_queue WHERE task_id='b'",
            [],
            |r| r.get::<_, bool>(0),
        )
        .unwrap()
    });
    let evidence: (String,i64,i64,i64,i64) = db.query_row("SELECT (SELECT value FROM mock_state WHERE resource='mock/b'), (SELECT count(*) FROM tool_executions WHERE approval_id IN ((SELECT approval_id FROM tool_proposals WHERE id='bwrite'),'bread') AND pending=0), (SELECT count(*) FROM inference_budget WHERE task_id='b'), (SELECT count(*) FROM task_queue WHERE task_id='a' AND state='running'), (SELECT count(*) FROM task_queue WHERE task_id='same' AND state='queued')",[],|r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap();
    assert_eq!(evidence, ("approved".into(), 2, 1, 1, 1));
    let mut check = SqliteStore::open(&root).unwrap();
    assert!(
        check.claim_task_identity("same").unwrap().is_none(),
        "same-resource claim bypassed the live lock"
    );
    drop(check);
    // Stop the scheduler while seeding the synthetic capacity holder.
    assert_eq!(
        unsafe { libc::kill(daemon.0.id() as i32, libc::SIGSTOP) },
        0
    );
    wait_until("daemon stopped for capacity setup", || {
        std::fs::read_to_string(format!("/proc/{}/stat", daemon.0.id())).is_ok_and(|stat| {
            stat.rsplit_once(") ")
                .is_some_and(|(_, rest)| rest.starts_with('T'))
        })
    });
    let mut store = SqliteStore::open(&root).unwrap_or_else(|e| {
        eprintln!("[parallel-debug] open while stopped: {e:?}, daemon pid={}", daemon.0.id());
        eprintln!("[parallel-debug] locks: {}", std::fs::read_to_string("/proc/locks").unwrap_or_default());
        unsafe { libc::kill(daemon.0.id() as i32, libc::SIGCONT); }
        eprintln!("[parallel-debug] open after resume: {:?}", SqliteStore::open(&root).map(|_| ()));
        panic!("open failed while daemon stopped: {e:?}");
    });
    // Synthetic second claim: pending inference prevents a second provider call.
    store.enqueue_task("extra", "mock/extra").unwrap();
    assert!(store.claim_task_identity("extra").unwrap().is_some());
    store.enqueue_task("third", "mock/third").unwrap();
    drop(store);
    assert_eq!(
        unsafe { libc::kill(daemon.0.id() as i32, libc::SIGCONT) },
        0
    );
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let (running, queued): (i64, bool) = db.query_row(
            "SELECT (SELECT count(*) FROM task_queue WHERE state='running'), (SELECT state='queued' FROM task_queue WHERE task_id='third')",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        ).unwrap();
        assert_eq!((running, queued), (2, true));
        assert!(SqliteStore::open(&root)
            .unwrap()
            .claim_task_identity("third")
            .unwrap()
            .is_none());
        let children = std::fs::read_to_string(format!(
            "/proc/{}/task/{}/children",
            daemon.0.id(),
            daemon.0.id()
        ))
        .unwrap();
        assert!(children.split_whitespace().count() <= 2);
        std::thread::sleep(Duration::from_millis(20));
    }
    let children = std::fs::read_to_string(format!(
        "/proc/{}/task/{}/children",
        daemon.0.id(),
        daemon.0.id()
    ))
    .unwrap();
    let children: Vec<u32> = children
        .split_whitespace()
        .map(|p| p.parse().unwrap())
        .collect();
    assert!(!children.is_empty(), "blocked provider worker not found");
    let descendants: Vec<u32> = children
        .iter()
        .flat_map(|pid| {
            std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children"))
                .unwrap_or_default()
                .split_whitespace()
                .map(|p| p.parse().unwrap())
                .collect::<Vec<u32>>()
        })
        .collect();
    assert!(!descendants.is_empty(), "blocked curl not found");
    assert!(
        children.len() <= 2,
        "daemon exceeded configured child capacity"
    );
    assert_eq!(
        unsafe {
            libc::kill(
                daemon.0.id() as i32,
                if kill_daemon {
                    libc::SIGKILL
                } else {
                    libc::SIGTERM
                },
            )
        },
        0
    );
    wait_until("daemon exit after signal", || {
        daemon.0.try_wait().unwrap().is_some()
    });
    assert_eq!(daemon.0.wait().unwrap().success(), !kill_daemon);
    for pid in children {
        wait_until(
            "worker exit after daemon shutdown",
            || match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                Err(_) => true,
                Ok(stat) => {
                    kill_daemon
                        && stat
                            .rsplit_once(") ")
                            .is_some_and(|(_, rest)| rest.starts_with('Z'))
                }
            },
        );
    }
    for pid in descendants {
        wait_until("provider subprocess exit after daemon shutdown", || {
            match std::fs::read_to_string(format!("/proc/{pid}/stat")) {
                Err(_) => true,
                Ok(stat) => stat
                    .rsplit_once(") ")
                    .is_some_and(|(_, rest)| rest.starts_with('Z')),
            }
        });
    }
    let _ = release_tx.send(());

    server.join().unwrap();
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}
