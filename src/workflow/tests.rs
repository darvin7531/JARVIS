use super::*;
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Instant;

// Only the test binary can pause a worker, after its real broker outcome.
pub(super) fn after_read(task: &str, cancelled: &AtomicBool) {
    if std::env::var_os("WF_TEST_ROOT").is_some() {
        println!("READ:{task}");
        std::io::stdout().flush().unwrap();
        let _ = std::io::stdin().read_exact(&mut [0]);
        if std::env::var_os("WF_WAIT_SIGNAL").is_some() {
            let until = Instant::now() + Duration::from_secs(5);
            while !cancelled.load(Ordering::Relaxed) {
                assert!(Instant::now() < until);
                std::thread::yield_now();
            }
        }
    }
}

#[test]
fn child() {
    let Some(root) = std::env::var_os("WF_TEST_ROOT") else {
        return;
    };
    let root = PathBuf::from(root);
    let result = run(vec![
        "run".into(),
        "--owner".into(),
        root.join("owner").into(),
        "--plan".into(),
        root.join("plan").into(),
    ]);
    assert!(result.is_err());
}

struct Guard(Child);

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn live_parallel_claims_stop_on_cancel_signal_or_process_death() {
    for action in ["kill", "cancel", "signal", "changed"] {
        let root = std::env::temp_dir().join(format!("wf-live-{}-{action}", std::process::id()));
        let mut store = SqliteStore::create(&root).unwrap();
        store.initialize_tool_budget(4).unwrap();
        store.set_task_capacity(2).unwrap();
        let expires = SystemTime::now() + Duration::from_secs(300);
        let owner = json!({"id":"live","store":root,"max_bytes":100,"max_calls":4,
            "expires_unix":expires.duration_since(UNIX_EPOCH).unwrap().as_secs(),
            "children":[{"id":"a","resource":"mock/a","expected":"yes"},
                        {"id":"b","resource":"mock/b","expected":"yes"}]});
        let requests = ["a", "b"].map(|id| {
            json!({"id":id,"request":{"tool":"read","action":"read","resource":format!("mock/{id}"),
                "data_class":"public","arguments":{"text":""}}})
        });
        std::fs::write(root.join("owner"), owner.to_string()).unwrap();
        let plan = json!({"waves":[requests]});
        std::fs::write(root.join("plan"), plan.to_string()).unwrap();
        let invoke = |action: &str| {
            run(vec![
                action.into(),
                "--owner".into(),
                root.join("owner").into(),
                "--plan".into(),
                root.join("plan").into(),
            ])
        };
        invoke("prepare").unwrap();
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        for node in requests {
            let id = format!("wf:live:{}", node["id"].as_str().unwrap());
            let request: ToolRequest = serde_json::from_value(node["request"].clone()).unwrap();
            db.execute(
                "INSERT INTO mock_state VALUES (?,'yes','public')",
                [&request.resource],
            )
            .unwrap();
            for phase in ["read", "verify"] {
                store
                    .issue_tool_approval(&format!("{id}:1:{phase}"), &id, 1, &request, expires)
                    .unwrap();
            }
        }
        let mut command = Command::new(std::env::current_exe().unwrap());
        if action == "signal" {
            command.env("WF_WAIT_SIGNAL", "1");
        }
        let mut child = Guard(
            command
                .args(["--exact", "workflow::tests::child", "--nocapture"])
                .env("WF_TEST_ROOT", &root)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let stdout = child.0.stdout.take().unwrap();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let line = line.unwrap();
                if line.contains("READ:wf:live:") {
                    tx.send(line).unwrap();
                }
            }
        });
        let first = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let second = rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_ne!(first, second);
        assert!(invoke("run").is_err());
        if action == "kill" {
            child.0.kill().unwrap();
        } else {
            match action {
                "cancel" => invoke("cancel").unwrap(),
                "changed" => {
                    db.execute("UPDATE mock_state SET value='changed'", [])
                        .unwrap();
                }
                _ => assert_eq!(unsafe { libc::kill(child.0.id() as i32, libc::SIGTERM) }, 0),
            }
            child.0.stdin.take().unwrap().write_all(b"xx").unwrap();
        }
        let until = Instant::now() + Duration::from_secs(10);
        while child.0.try_wait().unwrap().is_none() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(child.0.wait().unwrap().success(), action != "kill");
        assert!(invoke("run").is_err());
        let state: (i64, i64, i64, i64) = db
            .query_row(
                "SELECT (SELECT used FROM tool_budget), (SELECT sum(pending) FROM agent_runtime),
                 (SELECT count(*) FROM task_resource_locks),
                 (SELECT count(*) FROM task_queue WHERE state='cancelled')",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap();
        if action == "changed" {
            assert_eq!(state, (4, 0, 2, 0));
            for id in ["wf:live:a", "wf:live:b"] {
                let events = store.events(id).unwrap();
                let last: Value = serde_json::from_str(events.last().unwrap()).unwrap();
                assert_eq!(last["status"], "unverified");
                assert_eq!(last["verification"]["verdict"], "REWORK");
            }
        } else {
            assert_eq!(state, (2, 2, 2, if action == "kill" { 0 } else { 2 }));
        }
        drop(db);
        drop(store);
        std::fs::remove_dir_all(&root).unwrap();
    }
}
