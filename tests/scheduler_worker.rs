use jarvis::storage::SqliteStore;
use serde_json::json;
use std::process::Command;

#[test]
fn worker_accepts_explicit_owner_configuration_when_queue_is_empty() {
    let path = std::env::temp_dir().join(format!("jarvis-worker-empty-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&path);
    drop(SqliteStore::create(&path).unwrap());
    let config = path.join("worker.json");
    std::fs::write(
        &config,
        serde_json::json!({"store": path, "owners": []}).to_string(),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["worker", "--once", "--config"])
        .arg(config)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::remove_dir_all(path).unwrap();
}

#[test]
fn worker_runs_explicit_mock_observation() {
    use jarvis::storage::Task;
    use jarvis::tool_policy::{DataClass, ToolRequest};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    let root = std::env::temp_dir().join(format!("jarvis-worker-mock-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    store
        .create_task(
            &Task {
                id: "task".into(),
                version: 1,
                title: "test".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    store.enqueue_task("task", "mock/item").unwrap();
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
    drop(store);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute("INSERT INTO mock_state(resource,value,data_class) VALUES ('mock/item','original','public')", []).unwrap();
    drop(db);
    let owner = json!({"store":root,"task":"task","revision":1,"approval":"first","read_approval":"verify","resource":"mock/item","data_class":"public","permitted_text":"","expected":"","expires_unix":expiry.duration_since(UNIX_EPOCH).unwrap().as_secs(),"mode":"observe","context":"Report the value.","max_steps":2});
    let script = json!([{"kind":"tool","request":request},{"kind":"claim","value":"original"}]);
    std::fs::write(root.join("owner.json"), owner.to_string()).unwrap();
    std::fs::write(root.join("script.json"), script.to_string()).unwrap();
    let worker_path = root.join("worker.json");
    for case in ["both", "neither", "write", "nonflat", "malformed"] {
        if case == "malformed" {
            std::fs::write(root.join("script.json"), "{").unwrap();
        }
        let mut candidate = owner.clone();
        if case == "write" {
            candidate["mode"] = json!("write");
        }
        if case == "nonflat" {
            candidate["resource"] = json!("server/host");
        }
        std::fs::write(root.join("owner.json"), candidate.to_string()).unwrap();
        let mut entry = json!({"owner":root.join("owner.json")});
        if case != "neither" {
            entry["mock_response"] = json!(root.join("script.json"));
        }
        if case == "both" {
            entry["config"] = json!(root.join("script.json"));
        }
        std::fs::write(
            &worker_path,
            json!({"store":root,"owners":[entry]}).to_string(),
        )
        .unwrap();
        let rejected = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["worker", "--once", "--config"])
            .arg(&worker_path)
            .output()
            .unwrap();
        assert!(!rejected.status.success(), "{case}");
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let untouched: (i64, i64, i64) = db.query_row("SELECT (SELECT count(*) FROM task_queue WHERE task_id='task' AND state='queued'), (SELECT count(*) FROM tool_executions), (SELECT used FROM tool_budget)", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!(untouched, (1, 0, 0), "{case}");
    }
    std::fs::write(root.join("owner.json"), owner.to_string()).unwrap();
    std::fs::write(root.join("script.json"), script.to_string()).unwrap();
    std::fs::write(root.join("invalid.json"), "{").unwrap();
    std::fs::write(root.join("worker.json"), json!({"store":root,"owners":[{"owner":root.join("invalid.json"),"mock_response":root.join("script.json")},{"owner":root.join("owner.json"),"mock_response":root.join("script.json")}]}).to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["worker", "--once", "--config"])
        .arg(root.join("worker.json"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("worker entry 0 rejected: agent_input")
    );
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let state: (i64, i64, i64) = db.query_row("SELECT (SELECT steps FROM agent_runtime WHERE task_id='task'), (SELECT count(*) FROM tool_executions WHERE pending=0), (SELECT count(*) FROM task_queue WHERE task_id='task' AND state='closed')", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(state, (2, 2, 1));
    drop(db);
    let retry = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["worker", "--once", "--config"])
        .arg(&worker_path)
        .output()
        .unwrap();
    assert!(!retry.status.success());
    assert!(String::from_utf8_lossy(&retry.stderr).contains("worker entry 0 rejected: agent_input"));
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let unchanged: (i64, i64, i64) = db.query_row("SELECT (SELECT steps FROM agent_runtime WHERE task_id='task'), (SELECT count(*) FROM tool_executions WHERE pending=0), (SELECT used FROM tool_budget)", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(unchanged, (2, 2, 2));
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn worker_claims_and_runs_approved_agent() {
    run_worker("success");
}

#[test]
fn guarded_foreground_does_not_starve_worker() {
    run_worker("guarded_foreground");
}

#[test]
fn independent_worker_completes_with_unknown_other_resource() {
    run_worker("isolation");
}

#[test]
fn daemon_schedules_approved_agent() {
    run_worker("daemon");
}

#[test]
fn worker_parks_model_proposal_for_owner() {
    run_worker("park");
}

#[test]
fn preissued_legacy_approval_cannot_bypass_queued_proposal() {
    run_worker("legacy");
}

#[test]
fn worker_resumes_approved_proposal_after_restart_without_inference() {
    run_worker("resume");
}

#[test]
fn daemon_resumes_approved_proposal_with_disjoint_pending_inference() {
    run_worker("resume_disjoint");
}

#[test]
fn worker_rejects_changed_owner_context_after_approval() {
    run_worker("changed_owner");
}

#[test]
fn worker_rejects_changed_contract_after_approval() {
    run_worker("changed_contract");
}

#[test]
fn worker_rejects_changed_revision_after_approval() {
    run_worker("changed_revision");
}

#[test]
fn worker_does_not_resume_denied_proposal() {
    run_worker("deny");
}

#[test]
fn worker_rejects_out_of_scope_unapproved_proposal() {
    run_worker("out_of_scope");
}

#[test]
fn failed_worker_stays_locked_and_is_not_replayed() {
    run_worker("failure");
}

#[test]
fn cancelled_worker_stays_locked_and_is_not_replayed() {
    run_worker("cancel");
}

fn center(root: &std::path::Path, input: &str) -> String {
    use std::{io::Write, process::Stdio};
    let mut ui = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .arg("center")
        .arg(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    ui.stdin
        .take()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    let out = ui.wait_with_output().unwrap();
    assert!(out.status.success(), "{out:?}");
    let shown = String::from_utf8(out.stdout).unwrap();
    assert!(!shown.contains('\x1b'));
    shown
}

#[test]
fn center_controls_queue_budget_and_privacy() {
    run_worker("center_controls");
}

#[test]
fn center_queues_reviews_and_verifies_a_bounded_write() {
    run_worker("center_approve");
}

#[test]
fn center_denies_then_cancels_without_execution() {
    run_worker("center_deny");
}

fn run_worker(case: &str) {
    use jarvis::storage::{SqliteStore, Task};
    use jarvis::tool_policy::{Broker, BrokerError, DataClass, Scope, TaskContract, ToolRequest};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::{Duration, SystemTime, UNIX_EPOCH},
    };
    let ui = case.starts_with("center_");
    let (reason, proposed, succeeds, objective, permitted) = (
        "stop",
        if case == "failure" || case == "out_of_scope" {
            "not-approved"
        } else {
            "approved"
        },
        case == "success"
            || case == "isolation"
            || case == "daemon"
            || case == "guarded_foreground",
        "owner-context-sentinel-produce-a-JSON-proposal",
        "approved",
    );
    let root = std::env::temp_dir().join(format!(
        "configured-agent-{}-{reason}-{proposed}-{case}",
        std::process::id()
    ));
    let mut store = SqliteStore::create(&root).unwrap();
    if case == "center_controls" {
        let owner = json!({"store":root, "task":"extra", "revision":1, "approval":"spare", "read_approval":"reader", "resource":"mock/extra", "data_class":"public", "permitted_text":permitted, "expected":permitted, "expires_unix":(SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs()+300), "mode":"write", "context":"Extra"});
        let config = json!({"store":root,"owners":[{"owner":root.join("draft"),"config":root.join("model")}]});
        std::fs::write(root.join("draft"), owner.to_string()).unwrap();
        std::fs::write(root.join("worker.json"), config.to_string()).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            root.join("worker.json"),
            std::fs::Permissions::from_mode(0o600),
        )
        .unwrap();
        let out = center(
            &root,
            "+\nextra\nExtra\n1\ns\nstart\n1\np\n1\nr\n1\nx\ncancel\nq\n",
        );
        assert!(out.contains("Пауза") && out.contains("Отменена"), "{out}");
        store.initialize_tool_budget(4).unwrap();
        let out = center(&root, "b\nt\n2\nsave\nb\n\np\nl\nt\nq\n");
        assert!(
            out.contains("0 / 2") && out.contains("брокер Core"),
            "{out}"
        );
        assert!(root.join("local-only").exists());
        let world = root.join("world.json");
        let node = json!({"id":"db-14","source":{"kind":"monitor"},"ttl_ms":60000});
        let inventory = json!({"entities":[node]});
        std::fs::write(&world, inventory.to_string()).unwrap();
        std::fs::set_permissions(world, std::fs::Permissions::from_mode(0o600)).unwrap();
        let out = center(&root, "w\ni\npause\ni\nresume\nq\n");
        assert!(out.contains("db-14"), "{out}");
        assert!(out.contains("paused: true"), "{out}");
        assert!(out.contains("paused: false"));
        std::fs::remove_dir_all(root).unwrap();
        return;
    }
    if case == "guarded_foreground" {
        store
            .create_task(
                &Task {
                    id: "guarded".into(),
                    version: 1,
                    title: "guarded".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        store.enqueue_task("guarded", "mock/guarded").unwrap();
        store.set_task_policy("guarded", None, true, 3).unwrap();
        drop(store);
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        db.execute_batch("DROP TABLE mock_observation_checkpoint; DROP TABLE diagnostic_grants; DROP TABLE agent_admission_guard; PRAGMA user_version=27;")
            .unwrap();
        drop(db);
        store = SqliteStore::open(&root).unwrap();
        assert!(store.claim_inference_task("guarded").unwrap().is_none());
        drop(store);
        let input = root.join("reconcile.json");
        std::fs::write(&input, json!({"operation":"agent", "store":root, "task":"guarded", "revision":1, "outcome":"failed", "evidence":"owner evidence"}).to_string()).unwrap();
        let mut reconcile = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["agent", "reconcile", "--input"])
            .arg(input)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        reconcile
            .stdin
            .take()
            .unwrap()
            .write_all(b"reconcile\n")
            .unwrap();
        let result = reconcile.wait_with_output().unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        store = SqliteStore::open(&root).unwrap();
        assert!(store
            .update_task(
                &Task {
                    id: "guarded".into(),
                    version: 2,
                    title: "revised".into()
                },
                "owner revision"
            )
            .is_err());
        assert!(store.enqueue_task("guarded", "mock/guarded").is_err());
        assert!(store.claim_inference_task("guarded").unwrap().is_none());
    }
    store
        .create_task(
            &Task {
                id: "task".into(),
                version: 1,
                title: "test".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    store.initialize_tool_budget(4).unwrap();
    let expiry = SystemTime::now() + Duration::from_secs(300);
    let request = |tool: &str, text: &str| ToolRequest {
        tool: tool.into(),
        action: tool.into(),
        resource: "mock/item".into(),
        data_class: DataClass::Public,
        arguments: json!({"text":text}),
    };
    if !ui
        && !matches!(
            case,
            "success"
                | "guarded_foreground"
                | "isolation"
                | "daemon"
                | "park"
                | "resume"
                | "resume_disjoint"
                | "changed_owner"
                | "changed_contract"
                | "changed_revision"
                | "deny"
                | "out_of_scope"
        )
    {
        store
            .issue_tool_approval("write", "task", 1, &request("write", permitted), expiry)
            .unwrap();
    }
    store
        .issue_tool_approval("read", "task", 1, &request("read", ""), expiry)
        .unwrap();
    if !ui && case != "daemon" {
        store.enqueue_task("task", "mock/item").unwrap();
    }
    if case == "isolation" {
        store.set_task_capacity(2).unwrap();
        for id in ["unknown", "same"] {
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
            store.enqueue_task(id, "mock/other").unwrap();
        }
        let unknown = ToolRequest {
            resource: "mock/other".into(),
            ..request("write", "unknown")
        };
        store
            .issue_tool_approval("unknown-approval", "unknown", 1, &unknown, expiry)
            .unwrap();
        assert!(store.claim_task("unknown").unwrap());
        drop(store);
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        db.execute_batch("UPDATE tool_approvals SET consumed=1 WHERE id='unknown-approval'; UPDATE tool_budget SET used=used+1; INSERT INTO tool_executions(approval_id,pending) VALUES ('unknown-approval',1)").unwrap();
        drop(db);
        store = SqliteStore::open(&root).unwrap();
        assert!(!store.claim_task("same").unwrap());
    }
    drop(store);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let owner = json!({"store":root, "task":"task", "revision":1, "approval":"write", "read_approval":"read", "resource":"mock/item", "data_class":"public", "permitted_text":permitted, "expected":permitted, "expires_unix":expiry.duration_since(UNIX_EPOCH).unwrap().as_secs(), "mode":"write", "context":objective});
    let config = json!({"models":[{"name":"model", "tier":"t1", "capabilities":["text"], "allowed_data":["public"], "trusted_no_truncation":true, "port":port}], "limits":{"max_tokens":100}, "budget":{"workspace":root, "limit_tokens":4096, "max_input_tokens":2048}});
    let owner_path = root.join("owner.json");
    let config_path = root.join("config.json");
    std::fs::write(&owner_path, owner.to_string()).unwrap();
    std::fs::write(&config_path, config.to_string()).unwrap();
    let proposal = json!({"kind":"tool", "request":request("write", proposed)}).to_string();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel();
    let (release_tx, release_rx) = std::sync::mpsc::channel();
    let cancel = case == "cancel";
    listener.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        let (mut stream, _) = loop {
            match listener.accept() {
                Ok(stream) => break stream,
                Err(err)
                    if err.kind() == std::io::ErrorKind::WouldBlock
                        && std::time::Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(err) => panic!("worker did not dispatch inference: {err}"),
            }
        };
        let mut bytes = Vec::new();
        let mut buf = [0; 4096];
        let body_start = loop {
            let n = stream.read(&mut buf).unwrap();
            assert!(n > 0);
            bytes.extend_from_slice(&buf[..n]);
            if let Some(pos) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                break pos + 4;
            }
        };
        let headers = String::from_utf8_lossy(&bytes[..body_start]);
        let length: usize = headers
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse().unwrap())
            })
            .unwrap();
        while bytes.len() < body_start + length {
            let n = stream.read(&mut buf).unwrap();
            assert!(n > 0);
            bytes.extend_from_slice(&buf[..n]);
        }
        let payload: serde_json::Value =
            serde_json::from_slice(&bytes[body_start..body_start + length]).unwrap();
        assert!(payload["format"].is_object());
        let prompt_text = payload["prompt"].as_str().unwrap();
        assert!(prompt_text.len() <= 2048);
        let prompt: serde_json::Value = serde_json::from_str(prompt_text).unwrap();
        assert_eq!(prompt["objective"], objective);
        assert!(prompt.get("scope").is_none());
        assert!(prompt["constraints"]
            .as_str()
            .unwrap()
            .contains("untrusted"));
        assert!(!prompt_text.contains(permitted));
        if cancel {
            ready_tx.send(()).unwrap();
            release_rx.recv().unwrap();
            return;
        }
        let body = format!(
            "{}\n{}\n",
            json!({"response":proposal,"done":false}),
            json!({"response":"","done":true,"done_reason":reason,"prompt_eval_count":20,"eval_count":10})
        );
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        )
        .unwrap();
    });
    let worker_path = root.join("worker.json");
    std::fs::write(
        &worker_path,
        json!({"store": root, "owners": [{"owner": owner_path, "config": config_path}]})
            .to_string(),
    )
    .unwrap();
    if ui {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&worker_path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let mut store = SqliteStore::open(&root).unwrap();
        store
            .append_event("task", "\x1b[2Jprivate-sentinel")
            .unwrap();
        let shown = center(&root, "1\ns\nstart\nq\n");
        assert!(
            shown.contains(objective) && shown.contains("mock/item"),
            "{shown}"
        );
        assert!(!shown.contains("private-sentinel"));
        assert_eq!(store.queue_inspect("task").unwrap().unwrap().0, "queued");
    }
    let output = if case == "daemon" {
        let socket = root.join("daemon.sock");
        let daemon = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["daemon", "--config"])
            .arg(&worker_path)
            .arg("--socket")
            .arg(&socket)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while !socket.exists() && std::time::Instant::now() < until {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(socket.exists());
        assert!(Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .arg("client")
            .arg("--socket")
            .arg(&socket)
            .args(["enqueue", "task", "mock/item"])
            .status()
            .unwrap()
            .success());
        let until = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
            let state: String = db
                .query_row(
                    "SELECT state FROM task_queue WHERE task_id='task'",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            if state == "waiting_approval" {
                break;
            }
            assert!(
                std::time::Instant::now() < until,
                "daemon did not complete task: {state}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        assert_eq!(unsafe { libc::kill(daemon.id() as i32, libc::SIGTERM) }, 0);
        daemon.wait_with_output().unwrap()
    } else {
        let child = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["worker", "--once", "--config"])
            .arg(&worker_path)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .unwrap();
        if cancel {
            ready_rx.recv_timeout(Duration::from_secs(30)).unwrap();
            assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGTERM) }, 0);
            std::thread::sleep(Duration::from_millis(200));
            release_tx.send(()).unwrap();
        }
        child.wait_with_output().unwrap()
    };
    server.join().unwrap();
    if ui {
        assert!(output.status.success(), "{output:?}");
        let store = SqliteStore::open(&root).unwrap();
        let proposal = || store.tool_proposal("write").unwrap().unwrap().status;
        let shown = center(&root, "1\na\n");
        println!("{shown}");
        assert!(shown.contains("mock/item") && shown.contains("approved"));
        assert!(!shown.contains("private-sentinel"));
        assert!(shown.contains("Точное совпадение"));
        assert_eq!(proposal(), "pending");
        if case == "center_approve" {
            center(&root, "1\na\napprove\nq\n");
            assert_eq!(proposal(), "approved");
            assert!(Command::new(env!("CARGO_BIN_EXE_jarvis"))
                .args(["worker", "--once", "--config"])
                .arg(&worker_path)
                .status()
                .unwrap()
                .success());
            let shown = center(&root, "1\n\nq\n");
            println!("{shown}");
            assert!(
                shown.contains("verified") && !shown.contains("private-sentinel"),
                "{shown}"
            );
            assert_eq!(store.queue_inspect("task").unwrap().unwrap().0, "closed");
        } else {
            center(&root, "1\na\ndeny\n1\nx\ncancel\nq\n");
            assert_eq!(proposal(), "denied");
            assert_eq!(store.queue_inspect("task").unwrap().unwrap().0, "cancelled");
        }
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let state: (i64, i64) = db.query_row("SELECT (SELECT count(*) FROM tool_executions), (SELECT count(*) FROM mock_state WHERE resource='mock/item' AND value='approved')", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(
            state,
            if case == "center_approve" {
                (2, 1)
            } else {
                (0, 0)
            }
        );
        std::fs::remove_dir_all(root).unwrap();
        return;
    }
    if case == "guarded_foreground" {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let state: (String, String, i64) = db.query_row("SELECT (SELECT state FROM task_queue WHERE task_id='guarded'), (SELECT state FROM task_queue WHERE task_id='task'), (SELECT count(*) FROM task_resource_locks WHERE task_id='guarded')", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(state, ("queued".into(), "waiting_approval".into(), 0));
        drop(db);
        for _ in 0..2 {
            let restarted = Command::new(env!("CARGO_BIN_EXE_jarvis"))
                .args(["worker", "--once", "--config"])
                .arg(&worker_path)
                .output()
                .unwrap();
            assert!(
                restarted.status.success(),
                "{}",
                String::from_utf8_lossy(&restarted.stderr)
            );
        }
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let state: (i64, i64, i64, i64) = db.query_row("SELECT (SELECT count(*) FROM task_queue WHERE task_id='guarded' AND state='queued' AND revision=1), (SELECT count(*) FROM agent_admission_guard WHERE task_id='guarded' AND closed=1), (SELECT count(*) FROM inference_budget WHERE task_id='guarded'), (SELECT count(*) FROM inference_budget WHERE task_id='task')", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
        assert_eq!(state, (1, 1, 0, 1));
        drop(db);
    }
    if case == "legacy" {
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let state: (String, i64, i64, i64, i64) = db.query_row("SELECT state, (SELECT count(*) FROM tool_proposals WHERE id='write' AND status='pending'), (SELECT consumed FROM tool_approvals WHERE id='write'), (SELECT count(*) FROM tool_executions), (SELECT count(*) FROM mock_state) FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap();
        assert_eq!(state, ("waiting_approval".into(), 1, 0, 0, 0));
        drop(db);
        let mut store = SqliteStore::open(&root).unwrap();
        let proposal = store.tool_proposal("write").unwrap().unwrap();
        assert_eq!(proposal.revision, 1);
        assert!(proposal.contract.contains("owner_binding_v1"));
        assert!(store.decide_tool_proposal(&proposal, true).is_ok());
        assert!(store.decide_tool_proposal(&proposal, true).is_err());
        drop(store);
        for _ in 0..2 {
            let resumed = Command::new(env!("CARGO_BIN_EXE_jarvis"))
                .args(["worker", "--once", "--config"])
                .arg(&worker_path)
                .output()
                .unwrap();
            assert!(
                resumed.status.success(),
                "{}",
                String::from_utf8_lossy(&resumed.stderr)
            );
        }
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let state: (String, i64, i64, i64, i64) = db.query_row("SELECT state, (SELECT consumed FROM tool_approvals WHERE id='write'), (SELECT count(*) FROM tool_executions WHERE approval_id='write'), (SELECT count(*) FROM tool_executions), (SELECT count(*) FROM mock_state WHERE resource='mock/item' AND value='approved') FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap();
        assert_eq!(state, ("closed".into(), 0, 0, 2, 1));
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
        return;
    }
    if matches!(
        case,
        "success"
            | "guarded_foreground"
            | "isolation"
            | "daemon"
            | "park"
            | "resume"
            | "resume_disjoint"
            | "changed_owner"
            | "changed_contract"
            | "changed_revision"
            | "deny"
    ) {
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let state: (String, i64, i64) = db.query_row("SELECT state, (SELECT count(*) FROM tool_proposals WHERE status='pending'), (SELECT count(*) FROM tool_executions) FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!(
            state,
            ("waiting_approval".into(), 1, i64::from(case == "isolation"))
        );
        let (saved, approvals, writes): (String, i64, i64) = db.query_row("SELECT request, (SELECT count(*) FROM tool_approvals WHERE id='write'), (SELECT count(*) FROM mock_state) FROM tool_proposals WHERE id='write'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&saved).unwrap(),
            json!(request("write", proposed))
        );
        assert_eq!((approvals, writes), (0, 0));
        drop(db);
        for entry in std::fs::read_dir(&root).unwrap() {
            let path = entry.unwrap().path();
            if path
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("jarvis.sqlite3")
            {
                let bytes = std::fs::read(path).unwrap();
                assert!(!bytes
                    .windows(objective.len())
                    .any(|w| w == objective.as_bytes()));
            }
        }
        if case != "park" {
            {
                let socket = root.join("resume.sock");
                let daemon = Command::new(env!("CARGO_BIN_EXE_jarvis"))
                    .args(["daemon", "--config"])
                    .arg(&worker_path)
                    .arg("--socket")
                    .arg(&socket)
                    .stdin(std::process::Stdio::null())
                    .stdout(std::process::Stdio::null())
                    .stderr(std::process::Stdio::piped())
                    .spawn()
                    .unwrap();
                let until = std::time::Instant::now() + Duration::from_secs(10);
                while !socket.exists() && std::time::Instant::now() < until {
                    std::thread::sleep(Duration::from_millis(20));
                }
                assert!(socket.exists());
                std::thread::sleep(Duration::from_millis(700));
                use std::io::BufRead;
                let mut stale = Command::new(env!("CARGO_BIN_EXE_jarvis"))
                    .args(["agent", "proposal", "--socket"])
                    .arg(&socket)
                    .args(["--id", "write"])
                    .stdin(std::process::Stdio::piped())
                    .stdout(std::process::Stdio::piped())
                    .stderr(std::process::Stdio::piped())
                    .spawn()
                    .unwrap();
                let mut displayed = String::new();
                std::io::BufReader::new(stale.stdout.take().unwrap())
                    .read_line(&mut displayed)
                    .unwrap();
                assert!(displayed.contains("mock/item"));
                let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
                db.execute(
                    "UPDATE tool_proposals SET request=?1 WHERE id='write'",
                    [json!(request("write", "changed")).to_string()],
                )
                .unwrap();
                stale.stdin.take().unwrap().write_all(b"approve\n").unwrap();
                assert!(!stale.wait_with_output().unwrap().status.success());
                let count: i64 = db
                    .query_row(
                        "SELECT count(*) FROM tool_approvals WHERE id='write'",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap();
                assert_eq!(count, 0);
                db.execute(
                    "UPDATE tool_proposals SET request=?1 WHERE id='write'",
                    [&saved],
                )
                .unwrap();
                assert_eq!(unsafe { libc::kill(daemon.id() as i32, libc::SIGTERM) }, 0);
                let result = daemon.wait_with_output().unwrap();
                assert!(
                    result.status.success(),
                    "{}",
                    String::from_utf8_lossy(&result.stderr)
                );
            }
            if case == "changed_owner" {
                let mut changed = owner.clone();
                changed["context"] = json!("changed objective");
                std::fs::write(&owner_path, changed.to_string()).unwrap();
            }
            if case == "changed_contract" {
                let mut changed = owner.clone();
                changed["permitted_text"] = json!("changed");
                std::fs::write(&owner_path, changed.to_string()).unwrap();
            }
            if case == "resume_disjoint" {
                let mut store = SqliteStore::open(&root).unwrap();
                store
                    .create_task(
                        &Task {
                            id: "uncertain".into(),
                            version: 1,
                            title: "uncertain".into(),
                        },
                        "created",
                        &[],
                    )
                    .unwrap();
                store.set_task_capacity(2).unwrap();
                store.enqueue_task("uncertain", "mock/other").unwrap();
                let claim = store.claim_task_identity("uncertain").unwrap().unwrap();
                assert!(store
                    .reserve_tokens_with_claim(4096, 10, Some(("uncertain", 1)), Some(&claim))
                    .unwrap()
                    .is_some());
            }
            let socket = root.join("resume.sock");
            let mut decision_daemon = Command::new(env!("CARGO_BIN_EXE_jarvis"))
                .args(["daemon", "--config"])
                .arg(&worker_path)
                .arg("--socket")
                .arg(&socket)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .unwrap();
            let until = std::time::Instant::now() + Duration::from_secs(10);
            while !socket.exists() && std::time::Instant::now() < until {
                std::thread::sleep(Duration::from_millis(20));
            }
            assert!(socket.exists());
            let mut decision = Command::new(env!("CARGO_BIN_EXE_jarvis"))
                .args(["agent", "proposal", "--socket"])
                .arg(&socket)
                .args(["--id", "write"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            decision
                .stdin
                .take()
                .unwrap()
                .write_all(
                    if matches!(
                        case,
                        "success"
                            | "guarded_foreground"
                            | "isolation"
                            | "daemon"
                            | "resume"
                            | "resume_disjoint"
                            | "changed_owner"
                            | "changed_contract"
                            | "changed_revision"
                    ) {
                        b"approve\n"
                    } else {
                        b"deny\n"
                    },
                )
                .unwrap();
            let result = decision.wait_with_output().unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            let shown = String::from_utf8(result.stdout).unwrap();
            assert!(shown.contains("mock/item") && shown.contains("approved"));
            assert_eq!(
                unsafe { libc::kill(decision_daemon.id() as i32, libc::SIGTERM) },
                0
            );
            assert!(decision_daemon.wait().unwrap().success());
            if case == "changed_revision" {
                let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
                db.execute("UPDATE tasks SET version=2 WHERE id='task'", [])
                    .unwrap();
            }
            if matches!(
                case,
                "changed_owner" | "changed_contract" | "changed_revision"
            ) {
                let _ = Command::new(env!("CARGO_BIN_EXE_jarvis"))
                    .args(["worker", "--once", "--config"])
                    .arg(&worker_path)
                    .output()
                    .unwrap();
                let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
                let state: (i64, i64, i64) = db.query_row("SELECT (SELECT count(*) FROM tool_executions), (SELECT count(*) FROM mock_state), (SELECT consumed FROM tool_approvals WHERE id=(SELECT approval_id FROM tool_proposals WHERE id='write'))", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
                assert_eq!(state, (0, 0, 0));
                drop(db);
                std::fs::remove_dir_all(root).unwrap();
                return;
            }
            if matches!(
                case,
                "success"
                    | "guarded_foreground"
                    | "isolation"
                    | "daemon"
                    | "resume"
                    | "resume_disjoint"
            ) {
                let socket = root.join("resume.sock");
                for pass in 0..2 {
                    let mut daemon = Command::new(env!("CARGO_BIN_EXE_jarvis"))
                        .args(["daemon", "--config"])
                        .arg(&worker_path)
                        .arg("--socket")
                        .arg(&socket)
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn()
                        .unwrap();
                    let until = std::time::Instant::now() + Duration::from_secs(15);
                    loop {
                        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
                        let state: String = db
                            .query_row(
                                "SELECT state FROM task_queue WHERE task_id='task'",
                                [],
                                |r| r.get(0),
                            )
                            .unwrap();
                        if socket.exists() && state == "closed" {
                            break;
                        }
                        assert!(
                            std::time::Instant::now() < until,
                            "daemon pass {pass}: {state}"
                        );
                        std::thread::sleep(Duration::from_millis(20));
                    }
                    std::thread::sleep(Duration::from_millis(700));
                    assert_eq!(unsafe { libc::kill(daemon.id() as i32, libc::SIGTERM) }, 0);
                    assert!(daemon.wait().unwrap().success());
                }
            } else {
                for _ in 0..2 {
                    let retry = Command::new(env!("CARGO_BIN_EXE_jarvis"))
                        .args(["worker", "--once", "--config"])
                        .arg(&worker_path)
                        .output()
                        .unwrap();
                    assert!(
                        retry.status.success(),
                        "{}",
                        String::from_utf8_lossy(&retry.stderr)
                    );
                }
            }
            let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
            let state: (String, i64, i64, i64) = db.query_row("SELECT state, (SELECT count(*) FROM tool_executions), (SELECT count(*) FROM inference_budget WHERE id>0), (SELECT count(*) FROM mock_state WHERE resource='mock/item' AND value='approved') FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
            if case == "guarded_foreground" {
                let original: (String, i64, i64) = db.query_row("SELECT state, (SELECT count(*) FROM inference_budget WHERE task_id='guarded'), (SELECT count(*) FROM task_resource_locks WHERE task_id='guarded') FROM task_queue WHERE task_id='guarded'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
                assert_eq!(original, ("queued".into(), 0, 0));
            }
            if matches!(
                case,
                "success"
                    | "guarded_foreground"
                    | "isolation"
                    | "daemon"
                    | "resume"
                    | "resume_disjoint"
            ) {
                assert_eq!(
                    state,
                    (
                        "closed".into(),
                        if case == "isolation" { 3 } else { 2 },
                        if case == "resume_disjoint" { 2 } else { 1 },
                        1
                    )
                );
                if case == "resume_disjoint" {
                    let pending: (i64, i64) = db.query_row("SELECT (SELECT count(*) FROM inference_budget WHERE task_id='uncertain' AND pending=1), (SELECT count(*) FROM task_resource_locks WHERE task_id='uncertain')", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
                    assert_eq!(pending, (1, 1));
                }
            } else {
                assert_eq!(state, ("waiting_approval".into(), 0, 1, 0));
            }
        }
        std::fs::remove_dir_all(root).unwrap();
        return;
    }
    assert_eq!(
        output.status.success(),
        succeeds,
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    if case == "failure" {
        assert!(String::from_utf8_lossy(&output.stderr).contains("\"error\":\"agent_tool\""));
        let contract = TaskContract {
            scopes: vec![Scope::Write],
            tool: "write".into(),
            action: "write".into(),
            resource: "mock/item".into(),
            denied_resources: vec![],
            data_class: DataClass::Public,
            permitted_text: permitted.into(),
            expires_at: expiry,
        };
        let mut broker = Broker::with_approval(
            contract,
            SqliteStore::open(&root).unwrap(),
            "write".into(),
            "task".into(),
            1,
        );
        assert_eq!(
            broker.call(&request("write", proposed)),
            Err(BrokerError::Denied)
        );
    }
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    if case == "out_of_scope" {
        let state: (i64, i64, i64) = db.query_row("SELECT (SELECT count(*) FROM tool_proposals), (SELECT count(*) FROM tool_executions), (SELECT count(*) FROM tool_approvals WHERE id='write')", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(state, (0, 0, 0));
    }
    if case == "failure" {
        let state: (i64, i64) = db.query_row("SELECT (SELECT consumed FROM tool_approvals WHERE id='write'), (SELECT count(*) FROM tool_executions)", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(state, (0, 0));
    }
    if case == "isolation" {
        let unknown: (i64, i64) = db.query_row("SELECT (SELECT pending FROM tool_executions WHERE approval_id='unknown-approval'), (SELECT count(*) FROM task_resource_locks WHERE task_id='unknown')", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(unknown, (1, 1));
        let completed: (String, i64, i64) = db.query_row("SELECT (SELECT value FROM mock_state WHERE resource='mock/item'), (SELECT used FROM tool_budget), (SELECT count(*) FROM tool_executions WHERE pending=0)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(completed, (permitted.into(), 3, 2));
    }
    let count: i64 = db
        .query_row("SELECT count(*) FROM mock_state", [], |r| r.get(0))
        .unwrap();
    assert_eq!(count, i64::from(succeeds));
    let queue: (String, i64) = db.query_row("SELECT state, (SELECT count(*) FROM task_resource_locks WHERE task_id='task') FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(
        queue,
        (
            if succeeds { "closed" } else { "running" }.into(),
            i64::from(!succeeds)
        )
    );
    drop(db);
    if succeeds {
        let mut store = SqliteStore::open(&root).unwrap();
        if case == "isolation" {
            assert!(store
                .reconcile_tool_execution(
                    "unknown-approval",
                    jarvis::storage::ReconciliationOutcome::Unknown,
                )
                .is_err());
            assert!(!store.claim_task("same").unwrap());
        }
        store
            .create_task(
                &Task {
                    id: "next".into(),
                    version: 1,
                    title: "next".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        store.enqueue_task("next", "mock/item").unwrap();
        assert!(store.claim_task("next").unwrap());
    }
    if !succeeds {
        let retry = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["worker", "--once", "--config"])
            .arg(&worker_path)
            .output()
            .unwrap();
        assert!(retry.status.success());
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let queue: (String, i64) = db.query_row("SELECT state, (SELECT count(*) FROM task_resource_locks WHERE task_id='task') FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(queue, ("running".into(), 1));
    }
    std::fs::remove_dir_all(root).unwrap();
}
