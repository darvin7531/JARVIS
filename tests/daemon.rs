use jarvis::storage::{SqliteStore, Task};
use std::{
    io::Write,
    os::unix::net::UnixStream,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

#[test]
fn daemon_client_queue_survives_stop_and_restart() {
    let root = std::env::temp_dir().join(format!("jarvis-daemon-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    for id in ["one", "two"] {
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
    store
        .create_task(
            &Task {
                id: "waiting".into(),
                version: 1,
                title: "waiting".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    drop(store);
    let socket = root.join("daemon.sock");
    let config = root.join("worker.json");
    std::fs::write(
        &config,
        serde_json::json!({"store":root,"owners":[]}).to_string(),
    )
    .unwrap();
    let launch = || {
        Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["daemon", "--config"])
            .arg(&config)
            .arg("--socket")
            .arg(&socket)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap()
    };
    let client = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .arg("client")
            .arg("--socket")
            .arg(&socket)
            .args(args)
            .output()
            .unwrap()
    };
    for pass in 0..2 {
        let mut child = launch();
        let until = Instant::now() + Duration::from_secs(10);
        while !socket.exists() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(socket.exists());
        if pass == 0 {
            assert!(client(&["enqueue", "waiting", "mock/other"])
                .status
                .success());
            assert!(!client(&["wait", "waiting", "2", "ready"]).status.success());
            assert!(client(&["wait", "waiting", "1", "ready"]).status.success());
            assert!(!client(&["wait", "waiting", "1", "ready"]).status.success());
            for id in ["one", "two"] {
                assert!(client(&["enqueue", id, "mock/item"]).status.success());
            }
        }
        assert!(client(&["ping"]).status.success());
        let status = client(&["status"]);
        assert!(status.status.success());
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&status.stdout).unwrap(),
            if pass == 0 {
                serde_json::json!([["queued", 2], ["waiting_event", 1]])
            } else {
                serde_json::json!([["cancelled", 1], ["paused", 2]])
            }
        );
        let inspect = client(&["inspect", "one"]);
        assert!(inspect.status.success());
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&inspect.stdout).unwrap(),
            if pass == 0 {
                serde_json::json!(["queued", 1])
            } else {
                serde_json::json!(["paused", 1])
            }
        );
        assert!(!client(&["inspect", "missing"]).status.success());
        if pass == 0 {
            assert!(!client(&["pause", "one", "2", "checkpoint"])
                .status
                .success());
            assert!(client(&["pause", "one", "1", "checkpoint"])
                .status
                .success());
            assert!(client(&["pause", "waiting", "1", "checkpoint"])
                .status
                .success());
            assert!(!client(&["event", "waiting", "1", "ready"]).status.success());
            assert!(client(&["cancel", "two", "1"]).status.success());
            assert!(!client(&["resume", "two", "1"]).status.success());
            let mut slow = UnixStream::connect(&socket).unwrap();
            let sender = std::thread::spawn(move || {
                for _ in 0..10 {
                    if slow.write_all(b" ").is_err() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
            });
            std::thread::sleep(Duration::from_millis(600));
            assert!(client(&["ping"]).status.success());
            sender.join().unwrap();
        } else {
            let diagnosis = client(&["diagnose", "waiting"]);
            assert!(
                diagnosis.status.success(),
                "{}",
                String::from_utf8_lossy(&diagnosis.stderr)
            );
            let diagnosis: serde_json::Value = serde_json::from_slice(&diagnosis.stdout).unwrap();
            assert_eq!(diagnosis["state"], "paused");
            assert_eq!(diagnosis["paused_from"], "waiting_event");
            assert_eq!(diagnosis["revision"], 1);
            assert_eq!(diagnosis["has_checkpoint"], true);
            assert_eq!(diagnosis["has_wait"], true);
            assert_eq!(diagnosis["has_resource_lock"], false);
            assert_eq!(diagnosis.as_object().unwrap().len(), 9);
            assert_eq!(diagnosis["deadline"], serde_json::Value::Null);
            assert_eq!(diagnosis["retry_limit"], 3);
            assert_eq!(diagnosis["claim_generation"], 0);
            assert!(!client(&["diagnose", "missing"]).status.success());
            assert!(client(&["resume", "one", "1"]).status.success());
            assert!(client(&["resume", "waiting", "1"]).status.success());
            assert!(!client(&["event", "waiting", "1", "wrong"]).status.success());
            assert!(client(&["event", "waiting", "1", "ready"]).status.success());
            assert!(!client(&["event", "waiting", "1", "ready"]).status.success());
            assert_eq!(
                serde_json::from_slice::<serde_json::Value>(
                    &client(&["inspect", "waiting"]).stdout
                )
                .unwrap(),
                serde_json::json!(["queued", 1])
            );
        }
        if pass == 0 {
            child.kill().unwrap();
            assert!(!child.wait().unwrap().success());
            assert!(socket.exists());
            assert!(!launch().wait().unwrap().success());
            assert!(socket.exists());
            std::fs::remove_file(&socket).unwrap();
            continue;
        }
        assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGTERM) }, 0);
        let until = Instant::now() + Duration::from_secs(5);
        while child.try_wait().unwrap().is_none() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(child
            .try_wait()
            .unwrap()
            .expect("daemon did not stop")
            .success());
        assert!(!socket.exists());
    }
    std::fs::write(&socket, b"do not unlink").unwrap();
    assert!(!launch().wait().unwrap().success());
    assert_eq!(std::fs::read(&socket).unwrap(), b"do not unlink");
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn daemon_survives_busy_scheduler_reads_and_recovers() {
    let root = std::env::temp_dir().join(format!("jarvis-daemon-busy-{}", std::process::id()));
    drop(SqliteStore::create(&root).unwrap());
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute_batch("PRAGMA journal_mode=DELETE;").unwrap();
    let config = root.join("worker.json");
    let socket = root.join("daemon.sock");
    std::fs::write(
        &config,
        serde_json::json!({"store":root,"owners":[]}).to_string(),
    )
    .unwrap();
    let mut daemon = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["daemon", "--config"])
        .arg(config)
        .arg("--socket")
        .arg(&socket)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !socket.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(socket.exists());
    db.execute_batch("BEGIN EXCLUSIVE").unwrap();
    std::thread::sleep(Duration::from_millis(1200));
    db.execute_batch("COMMIT").unwrap();
    assert!(
        daemon.try_wait().unwrap().is_none(),
        "daemon exited during transient SQLite contention"
    );
    assert!(Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .arg("client")
        .arg("--socket")
        .arg(&socket)
        .arg("ping")
        .status()
        .unwrap()
        .success());
    assert_eq!(unsafe { libc::kill(daemon.id() as i32, libc::SIGTERM) }, 0);
    assert!(daemon.wait().unwrap().success());
    std::fs::remove_dir_all(root).unwrap();
}
