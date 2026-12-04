// Exercise a real configured provider and broker across a killed process.
#[test]
fn model_resume_child() {
    use std::io::{Read, Write};
    let Ok(root) = std::env::var("JARVIS_MODEL_RESUME_ROOT") else {
        return;
    };
    let root = PathBuf::from(root);
    let mode = std::env::var("JARVIS_MODEL_RESUME_MODE").unwrap();
    if mode == "crash" {
        OBSERVE_AFTER_FIRST_READ.with(|hook| {
            *hook.borrow_mut() = Some(Box::new(|_| {
                println!("MODEL_FIRST_READ_DONE");
                std::io::stdout().flush().unwrap();
                let mut byte = [0];
                let _ = std::io::stdin().read_exact(&mut byte);
            }));
        });
    }
    let result = if mode == "authorize" {
        authorize_resume(root.join("owner.json").as_os_str(), root.join("config.json").as_os_str())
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
    let root = std::env::temp_dir().join(format!("model-resume-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    store.create_task(&Task { id: "task".into(), version: 1, title: "test".into() }, "created", &[]).unwrap();
    store.initialize_tool_budget(2).unwrap();
    let expiry = SystemTime::now() + Duration::from_secs(300);
    let request = ToolRequest { tool: "read".into(), action: "read".into(), resource: "mock/item".into(), data_class: DataClass::Public, arguments: json!({"text":""}) };
    for id in ["first", "verify"] {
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
    std::fs::write(root.join("owner.json"), owner.to_string()).unwrap();
    std::fs::write(root.join("config.json"), config.to_string()).unwrap();
    let spawn = |mode: &str| Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "agent::tests::model_resume_child", "--nocapture"])
        .env("JARVIS_MODEL_RESUME_ROOT", &root).env("JARVIS_MODEL_RESUME_MODE", mode)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut child = Guard(spawn("crash"));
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
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let before: (i64, i64, i64) = db.query_row("SELECT (SELECT count(*) FROM tool_executions WHERE approval_id='first' AND pending=0), (SELECT count(*) FROM inference_budget WHERE id>0 AND pending=0), (SELECT coalesce(sum(tokens),0) FROM inference_budget WHERE id>0 AND pending=0)", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(before, (1, 1, 30));
    drop(db);
    let mut authorize = spawn("authorize");
    authorize.stdin.take().unwrap().write_all(b"approve\n").unwrap();
    let approved = authorize.wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&approved.stdout).contains("MODEL_RESULT:Ok(())"), "owner authorization failed after completed observation: stdout={} stderr={}", String::from_utf8_lossy(&approved.stdout), String::from_utf8_lossy(&approved.stderr));
    let mut changed = config.clone();
    changed["models"][0]["name"] = json!("other-model");
    std::fs::write(root.join("config.json"), changed.to_string()).unwrap();
    let denied = spawn("restart").wait_with_output().unwrap();
    assert!(!String::from_utf8_lossy(&denied.stdout).contains("MODEL_RESULT:Ok(())"));
    std::fs::write(root.join("config.json"), config.to_string()).unwrap();
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute("INSERT INTO inference_budget(tokens,pending,task_id,revision) VALUES (10,1,'task',1)", []).unwrap();
    drop(db);
    let denied = spawn("restart").wait_with_output().unwrap();
    assert!(!String::from_utf8_lossy(&denied.stdout).contains("MODEL_RESULT:Ok(())"));
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute("DELETE FROM inference_budget WHERE pending=1 AND id>0", []).unwrap();
    drop(db);
    assert!(received.try_recv().is_err(), "denied restart contacted provider");
    let resumed = spawn("restart");
    let concurrent = spawn("restart");
    let resumed = resumed.wait_with_output().unwrap();
    let concurrent = concurrent.wait_with_output().unwrap();
    let results = [String::from_utf8_lossy(&resumed.stdout), String::from_utf8_lossy(&concurrent.stdout)];
    assert_eq!(results.iter().filter(|result| result.contains("MODEL_RESULT:Ok(())")).count(), 1, "{results:?}");
    let second = received.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(second.0, "model");
    assert!(second.1.contains("original"));
    provider.join().unwrap();
    assert!(received.try_recv().is_err());
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let after: (i64, i64, i64, i64) = db.query_row("SELECT (SELECT count(*) FROM tool_executions WHERE approval_id='first'), (SELECT count(*) FROM tool_executions WHERE approval_id='verify' AND pending=0), (SELECT count(*) FROM inference_budget WHERE id>0 AND pending=0), (SELECT sum(tokens) FROM inference_budget WHERE id>0 AND pending=0)", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(after, (1, 1, 2, 60));
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}
