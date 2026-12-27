// Exercise a real configured provider and broker across a killed process.
#[test]
fn model_resume_child() {
    use std::io::{Read, Write};
    let Ok(root) = std::env::var("JARVIS_MODEL_RESUME_ROOT") else {
        return;
    };
    let root = PathBuf::from(root);
    let mode = std::env::var("JARVIS_MODEL_RESUME_MODE").unwrap();
    if mode == "crash" || mode == "cancel" || mode == "worker_crash" {
        let wait_cancel = mode == "cancel";
        OBSERVE_AFTER_FIRST_READ.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(move |cancelled| {
                println!("MODEL_FIRST_READ_DONE");
                std::io::stdout().flush().unwrap();
                let mut byte = [0];
                let _ = std::io::stdin().read_exact(&mut byte);
                if wait_cancel {
                    let deadline = Instant::now() + Duration::from_secs(10);
                    while !cancelled.load(Ordering::Relaxed) && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    assert!(cancelled.load(Ordering::Relaxed));
                }
            }));
        });
    }
    let result = if mode == "authorize" {
        authorize_resume(root.join("owner.json").as_os_str(), root.join("config.json").as_os_str())
    } else if mode == "worker_crash" || mode == "worker_restart" {
        crate::worker::run(root.join("worker.json").as_os_str(), false)
    } else {
        run_configured(root.join("owner.json").as_os_str(), root.join("config.json").as_os_str())
    };
    println!("MODEL_RESULT:{result:?}");
}

#[test]
fn model_resume_after_completed_observation_does_not_repeat_effects() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc;

    struct Guard(Child);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    for case in ["crash", "cancel", "verification_failure", "queued", "profiled_crash"] {
    let root = std::env::temp_dir().join(format!("model-resume-{}-{case}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    store.create_task(&Task { id: "task".into(), version: 1, title: "test".into() }, "created", &[]).unwrap();
    if case == "queued" { store.enqueue_task("task", "mock/item").unwrap(); }
    store.initialize_tool_budget(2).unwrap();
    let expiry = SystemTime::now() + Duration::from_secs(300);
    let request = ToolRequest { tool: "read".into(), action: "read".into(), resource: "mock/item".into(), data_class: DataClass::Public, arguments: json!({"text":""}) };
    for id in ["first", "verify", "unresolved"] {
        store.issue_tool_approval(id, "task", 1, &request, expiry).unwrap();
    }
    drop(store);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute("INSERT INTO mock_state(resource,value,data_class) VALUES ('mock/item','original','public')", []).unwrap();
    drop(db);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (sent, received) = mpsc::channel();
    let (release, wait_release) = mpsc::channel();
    let provider = std::thread::spawn(move || {
        let until = Instant::now() + Duration::from_secs(90);
        let mut count = 0;
        while Instant::now() < until {
            let (mut stream, _) = match listener.accept() {
                Ok(pair) => pair,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                    continue;
                }
                Err(error) => panic!("provider: {error}"),
            };
            stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let mut bytes = Vec::new();
            let mut buf = [0; 4096];
            loop {
                let n = stream.read(&mut buf).unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&buf[..n]);
                if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                    let headers = String::from_utf8_lossy(&bytes[..end]);
                    let len: usize = headers.lines().find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse().ok())).unwrap();
                    if bytes.len() >= end + 4 + len { break; }
                }
            }
            let text = String::from_utf8(bytes).unwrap();
            let body: serde_json::Value = serde_json::from_str(text.split_once("\r\n\r\n").unwrap().1).unwrap();
            let prompt = body["prompt"].as_str().unwrap().to_string();
            sent.send((body["model"].clone(), prompt)).unwrap();
            if count == 1 {
                wait_release.recv_timeout(Duration::from_secs(30)).unwrap();
            }
            let decision = if count == 0 {
                json!({"kind":"tool","request":request})
            } else {
                json!({"kind":"claim","value":"original"})
            };
            count += 1;
            let response = format!("{}\n{}\n", json!({"response":decision.to_string(),"done":false}), json!({"response":"","done":true,"done_reason":"stop","prompt_eval_count":20,"eval_count":10}));
            write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}", response.len(), response).unwrap();
            if count == 2 { return; }
        }
    });
    let owner = json!({"store":root,"task":"task","revision":1,"approval":"first","read_approval":"verify","resource":"mock/item","data_class":"public","permitted_text":"","expected":"","expires_unix":expiry.duration_since(UNIX_EPOCH).unwrap().as_secs(),"mode":"model_observe","context":"Observe the item.","max_steps":2});
    let config = json!({"models":[{"name":"model","tier":"t1","capabilities":["text"],"allowed_data":["public"],"trusted_no_truncation":true,"port":port}],"limits":{"max_tokens":100},"budget":{"workspace":root,"limit_tokens":50000,"max_input_tokens":12000}});
    let (mut owner, mut config) = (owner, config);
    if case == "profiled_crash" {
        owner["checkpoint_after_reads"] = json!([1]);
        config["models"][0]["trusted_local"] = json!(true);
        config["models"][0]["context"] = json!({"window_tokens":8192,"template_tokens":128});
    }
    std::fs::write(root.join("owner.json"), owner.to_string()).unwrap();
    std::fs::write(root.join("config.json"), config.to_string()).unwrap();
    std::fs::write(root.join("worker.json"), json!({"store":root,"owners":[{"owner":root.join("owner.json"),"config":root.join("config.json")}]}).to_string()).unwrap();
    let spawn = |mode: &str| Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "agent::tests::model_resume_child", "--nocapture"])
        .env("JARVIS_MODEL_RESUME_ROOT", &root).env("JARVIS_MODEL_RESUME_MODE", mode)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut child = Guard(spawn(if case == "cancel" { "cancel" } else if case == "queued" { "worker_crash" } else { "crash" }));
    let stdout = child.0.stdout.take().unwrap();
    let (lines_tx, lines_rx) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines() {
            if lines_tx.send(line.unwrap()).is_err() { break; }
        }
    });
    loop {
        if lines_rx.recv_timeout(Duration::from_secs(30)).expect("first read boundary not reached").contains("MODEL_FIRST_READ_DONE") { break; }
    }
    let first = received.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(first.0, "model");
    if case == "cancel" {
        assert_eq!(unsafe { libc::kill(child.0.id() as i32, libc::SIGTERM) }, 0);
        child.0.stdin.take().unwrap().write_all(b"x").unwrap();
        assert!(child.0.wait().unwrap().success());
        let mut result = String::new();
        while let Ok(line) = lines_rx.recv_timeout(Duration::from_secs(5)) {
            result.push_str(&line);
        }
        assert!(result.contains("MODEL_RESULT:Err(\"agent_steps\")"), "{result}");
    } else {
        child.0.kill().unwrap();
        child.0.wait().unwrap();
    }
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let before: (i64, i64, i64) = db.query_row("SELECT (SELECT count(*) FROM tool_executions WHERE approval_id='first' AND pending=0), (SELECT count(*) FROM inference_budget WHERE id>0 AND pending=0), (SELECT coalesce(sum(tokens),0) FROM inference_budget WHERE id>0 AND pending=0)", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(before, (1, 1, 30));
    let old_claim = if case == "queued" {
        let (generation, token): (i64, Vec<u8>) = db.query_row("SELECT claim_generation,claim_token FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
        Some(serde_json::from_value::<jarvis::storage::WorkerClaim>(json!({"task":"task","generation":generation,"token":token})).unwrap())
    } else { None };
    drop(db);
    let state = || {
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        db.query_row("SELECT json_object('steps',(SELECT steps FROM agent_runtime WHERE task_id='task'),'pending',(SELECT pending FROM agent_runtime WHERE task_id='task'),'terminal',(SELECT terminal FROM agent_runtime WHERE task_id='task'),'closed',(SELECT closed FROM agent_runtime WHERE task_id='task'),'checkpoint',(SELECT json_array(authorized,consumed,value,hex(live_token)) FROM mock_observation_checkpoint WHERE task_id='task'),'tool_used',(SELECT used FROM tool_budget),'executions',(SELECT json_group_array(json_array(approval_id,pending)) FROM (SELECT * FROM tool_executions ORDER BY approval_id)),'approvals',(SELECT json_group_array(json_array(id,consumed)) FROM (SELECT * FROM tool_approvals ORDER BY id)),'inference',(SELECT json_group_array(json_array(id,tokens,pending)) FROM (SELECT * FROM inference_budget ORDER BY id)),'events',(SELECT count(*) FROM events))", [], |r| r.get::<_, String>(0)).unwrap()
    };
    let assert_denied = |expected: &str| {
        let before = state();
        let output = spawn("restart").wait_with_output().unwrap();
        let text = String::from_utf8_lossy(&output.stdout);
        assert!(output.status.success() && text.contains(expected), "expected {expected}: stdout={text} stderr={}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(state(), before, "denied restart changed durable state");
    };
    if case == "queued" {
        // The worker is dead and the synthetic provider has no in-flight request.
        let before = state();
        let restarted = spawn("worker_restart").wait_with_output().unwrap();
        assert!(restarted.status.success() && String::from_utf8_lossy(&restarted.stdout).contains("MODEL_RESULT:Ok(())"));
        assert_eq!(state(), before);
        assert!(received.try_recv().is_err(), "automatic restart contacted provider");
        let mut authorize = Guard(spawn("authorize"));
        authorize.0.stdin.take().unwrap().write_all(b"approve\n").unwrap();
        let second = received.recv_timeout(Duration::from_secs(30)).unwrap();
        assert_eq!(second.0, "model");
        assert!(second.1.contains("original"));
        assert!(!SqliteStore::open(&root).unwrap().worker_claim_matches("task", 1, "mock/item", old_claim.as_ref().unwrap()).unwrap());
        release.send(()).unwrap();
        let output = authorize.0.wait().unwrap();
        let mut text = String::new();
        authorize.0.stdout.take().unwrap().read_to_string(&mut text).unwrap();
        let mut stderr = String::new();
        authorize.0.stderr.take().unwrap().read_to_string(&mut stderr).unwrap();
        assert!(output.success() && text.contains("MODEL_RESULT:Ok(())"), "{text} {stderr}");
        assert!(text.contains("stop ALL old workers, daemons and provider/executor processes") && text.contains("independently reconcile their outcomes"), "{text}");
        provider.join().unwrap();
        assert!(received.try_recv().is_err());
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let after: (i64,i64,i64,i64,i64,i64) = db.query_row("SELECT (SELECT count(*) FROM tool_executions WHERE approval_id='first' AND pending=0),(SELECT count(*) FROM tool_executions WHERE approval_id='verify' AND pending=0),(SELECT count(*) FROM inference_budget WHERE id>0 AND pending=0),(SELECT sum(tokens) FROM inference_budget WHERE id>0 AND pending=0),(SELECT consumed FROM mock_observation_checkpoint WHERE task_id='task'),(SELECT terminal FROM agent_runtime WHERE task_id='task')", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).unwrap();
        assert_eq!(after, (1,1,2,60,1,1));
        drop(db);
        assert_denied("MODEL_RESULT:Err(\"agent_steps\")");
        std::fs::remove_dir_all(root).unwrap();
        continue;
    }
    assert_denied("MODEL_RESULT:Err(\"agent_steps\")");
    let mut authorize = spawn("authorize");
    authorize.stdin.take().unwrap().write_all(b"approve\n").unwrap();
    let approved = authorize.wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&approved.stdout).contains("MODEL_RESULT:Ok(())"), "owner authorization failed after completed observation: stdout={} stderr={}", String::from_utf8_lossy(&approved.stdout), String::from_utf8_lossy(&approved.stderr));
    let prompt = String::from_utf8_lossy(&approved.stdout);
    assert!(prompt.contains("stop ALL old workers, daemons and provider/executor processes") && prompt.contains("independently reconcile their outcomes"), "{prompt}");
    let mut changed = config.clone();
    changed["models"][0]["provider"] = json!("chat_completions");
    std::fs::write(root.join("config.json"), changed.to_string()).unwrap();
    assert_denied("MODEL_RESULT:Err(\"agent_steps\")");
    let mut changed = config.clone();
    changed["models"][0]["name"] = json!("other-model");
    std::fs::write(root.join("config.json"), changed.to_string()).unwrap();
    assert_denied("MODEL_RESULT:Err(\"agent_steps\")");
    std::fs::write(root.join("config.json"), config.to_string()).unwrap();
    let mut changed_owner = owner.clone();
    changed_owner["context"] = json!("changed objective");
    std::fs::write(root.join("owner.json"), changed_owner.to_string()).unwrap();
    assert_denied("MODEL_RESULT:Err(\"agent_steps\")");
    std::fs::write(root.join("owner.json"), owner.to_string()).unwrap();
    // Synthetic durable rows exercise the storage fence; they are not actual dispatches.
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute("INSERT INTO inference_budget(tokens,pending,task_id,revision) VALUES (10,0,'task',1)", []).unwrap();
    drop(db);
    assert_denied("MODEL_RESULT:Err(\"agent_steps\")");
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute("DELETE FROM inference_budget WHERE tokens=10 AND pending=0 AND id>0", []).unwrap();
    db.execute_batch("BEGIN; UPDATE tool_approvals SET consumed=1 WHERE id='unresolved'; UPDATE tool_budget SET used=used+1; INSERT INTO tool_executions(approval_id,pending) VALUES ('unresolved',1); COMMIT;").unwrap();
    drop(db);
    assert_denied("MODEL_RESULT:Err(\"agent_steps\")");
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute_batch("BEGIN; DELETE FROM tool_executions WHERE approval_id='unresolved'; UPDATE tool_approvals SET consumed=0 WHERE id='unresolved'; UPDATE tool_budget SET used=used-1; COMMIT;").unwrap();
    db.execute("INSERT INTO inference_budget(tokens,pending,task_id,revision) VALUES (10,1,'task',1)", []).unwrap();
    drop(db);
    assert_denied("MODEL_RESULT:Err(\"agent_steps\")");
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute("DELETE FROM inference_budget WHERE pending=1 AND id>0", []).unwrap();
    drop(db);
    assert!(received.try_recv().is_err(), "denied restart contacted provider");
    if case == "verification_failure" {
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        db.execute("UPDATE mock_state SET value='changed' WHERE resource='mock/item'", []).unwrap();
    }
    let mut resumed = Guard(spawn("restart"));
    let second = received.recv_timeout(Duration::from_secs(30)).unwrap();
    assert_eq!(second.0, "model");
    assert!(second.1.contains("original"));
    assert_denied("MODEL_RESULT:Err(\"agent_steps\")");
    release.send(()).unwrap();
    let status = resumed.0.wait().unwrap();
    let mut text = String::new();
    resumed.0.stdout.take().unwrap().read_to_string(&mut text).unwrap();
    let mut stderr = String::new();
    resumed.0.stderr.take().unwrap().read_to_string(&mut stderr).unwrap();
    let expected = if case == "verification_failure" { "MODEL_RESULT:Err(\"agent_verify\")" } else { "MODEL_RESULT:Ok(())" };
    assert!(status.success() && text.contains(expected), "{text} {stderr}");
    provider.join().unwrap();
    assert!(received.try_recv().is_err());
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let after: (i64, i64, i64, i64) = db.query_row("SELECT (SELECT count(*) FROM tool_executions WHERE approval_id='first'), (SELECT count(*) FROM tool_executions WHERE approval_id='verify' AND pending=0), (SELECT count(*) FROM inference_budget WHERE id>0 AND pending=0), (SELECT sum(tokens) FROM inference_budget WHERE id>0 AND pending=0)", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(after, (1, 1, 2, 60));
    let final_state: (i64, i64, i64, i64) = db.query_row("SELECT (SELECT pending FROM agent_runtime WHERE task_id='task'), (SELECT terminal FROM agent_runtime WHERE task_id='task'), (SELECT consumed FROM mock_observation_checkpoint WHERE task_id='task'), (SELECT count(*) FROM events WHERE event LIKE '%verification_failed%')", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(final_state, (0, 1, 1, i64::from(case == "verification_failure")));
    drop(db);
    assert_denied("MODEL_RESULT:Err(\"agent_steps\")");
    std::fs::remove_dir_all(root).unwrap();
    }
}
