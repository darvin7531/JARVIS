// Included only in the binary's test module. The child runs the actual owner path;
// the hook only pauses it after the first broker read has durably completed.
#[test]
fn configured_worker_uses_owner_snapshot_and_preserves_approval_binding() {
    for changed_before_claim in [true, false] {
        let root = std::env::temp_dir().join(format!("r07-configured-snapshot-{}-{changed_before_claim}", std::process::id()));
        let mut store = SqliteStore::create(&root).unwrap();
        store.create_task(&Task { id: "task".into(), version: 1, title: "test".into() }, "created", &[]).unwrap();
        store.enqueue_task("task", "mock/item").unwrap();
        store.initialize_tool_budget(1).unwrap();
        let expires_unix = (SystemTime::now() + Duration::from_secs(300)).duration_since(UNIX_EPOCH).unwrap().as_secs();
        let expires = UNIX_EPOCH + Duration::from_secs(expires_unix);
        let request = ToolRequest { tool: "read".into(), action: "read".into(), resource: "mock/item".into(), data_class: DataClass::Public, arguments: json!({"text":""}) };
        let contract = TaskContract { scopes: vec![Scope::Read], tool: "read".into(), action: "read".into(), resource: "mock/item".into(), denied_resources: vec![], data_class: DataClass::Public, permitted_text: String::new(), expires_at: expires };
        let approved = json!({"store":root,"task":"task","revision":1,"approval":"proposal","read_approval":"verify","resource":"mock/item","data_class":"public","permitted_text":"","expected":"original","expires_unix":expires_unix,"mode":"read_only","context":"approved objective"});
        let owner: Owner = serde_json::from_value(approved.clone()).unwrap();
        let claim = store.claim_inference_task("task").unwrap().unwrap();
        assert!(store.agent_step_with_claim("task", 1, 1, 1, Some(&claim)).unwrap());
        store.park_claimed_proposal("proposal", "task", 1, &request, &contract, &owner_binding(&owner).unwrap(), expires_unix as i64, &claim, &AtomicBool::new(false)).unwrap();
        let proposal = store.tool_proposal("proposal").unwrap().unwrap();
        store.decide_tool_proposal(&proposal, true).unwrap();
        drop(store);
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        db.execute("INSERT INTO mock_state(resource,value,data_class) VALUES ('mock/item','original','public')", []).unwrap();
        drop(db);
        let mut changed = approved.clone();
        changed["context"] = json!("changed objective");
        let initial = if changed_before_claim { &changed } else { &approved };
        let replacement = if changed_before_claim { &approved } else { &changed };
        let owner_path = root.join("owner.json");
        std::fs::write(&owner_path, initial.to_string()).unwrap();
        std::fs::write(root.join("config.json"), json!({"models":[]}).to_string()).unwrap();
        std::fs::write(root.join("worker.json"), json!({"store":root,"owners":[{"owner":owner_path,"config":root.join("config.json")}]}).to_string()).unwrap();
        let replacement = replacement.to_string();
        crate::worker::AFTER_CLAIM.with(|hook| *hook.borrow_mut() = Some(Box::new(move || std::fs::write(owner_path, replacement).unwrap())));
        let result = crate::worker::run(root.join("worker.json").as_os_str(), false);
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let executed: i64 = db.query_row("SELECT count(*) FROM tool_executions", [], |r| r.get(0)).unwrap();
        if changed_before_claim {
            assert!(result.is_err(), "pre-claim owner differs from approved binding: {result:?}");
            assert_eq!(executed, 0);
        } else {
            assert_eq!(result, Ok(()), "post-claim replacement must not affect approved owner");
            assert_eq!(executed, 1);
        }
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }
}
#[test]
fn invalid_worker_entries_do_not_starve_valid_claims() {
    use std::sync::mpsc;
    for case in ["expired_queued", "malformed_queued", "expired_closed", "malformed_closed", "expired_foreground"] {
        let root = std::env::temp_dir().join(format!("r07-scan-{}-{case}", std::process::id()));
        let mut store = SqliteStore::create(&root).unwrap();
        store.initialize_tool_budget(4).unwrap();
        let expiry = SystemTime::now() + Duration::from_secs(300);
        for task in ["first", "second"] {
            let resource = format!("mock/{task}");
            store.create_task(&Task { id: task.into(), version: 1, title: "test".into() }, "created", &[]).unwrap();
            store.enqueue_task(task, &resource).unwrap();
            let request = ToolRequest { tool: "read".into(), action: "read".into(), resource: resource.clone(), data_class: DataClass::Public, arguments: json!({"text":""}) };
            let first = format!("{task}-first");
            let verify = format!("{task}-verify");
            for id in [&first, &verify] { store.issue_tool_approval(id, task, 1, &request, expiry).unwrap(); }
            let owner = json!({"store":root,"task":task,"revision":1,"approval":first,"read_approval":verify,"resource":resource,"data_class":"public","permitted_text":"","expected":"","expires_unix":expiry.duration_since(UNIX_EPOCH).unwrap().as_secs(),"mode":"observe","context":"Report the value.","max_steps":2});
            let script = json!([{"kind":"tool","request":request},{"kind":"claim","value":"original"}]);
            std::fs::write(root.join(format!("{task}-owner.json")), owner.to_string()).unwrap();
            std::fs::write(root.join(format!("{task}-script.json")), script.to_string()).unwrap();
        }
        if case == "expired_foreground" {
            store.set_task_policy("first", None, true, 3).unwrap();
        }
        drop(store);
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        db.execute_batch("INSERT INTO mock_state(resource,value,data_class) VALUES ('mock/first','original','public'),('mock/second','original','public')").unwrap();
        drop(db);
        let entry = |task: &str| json!({"owner":root.join(format!("{task}-owner.json")),"mock_response":root.join(format!("{task}-script.json"))});
        let worker = root.join("worker.json");
        if case.ends_with("closed") {
            std::fs::write(&worker, json!({"store":root,"owners":[entry("first")]}).to_string()).unwrap();
            assert_eq!(crate::worker::run(worker.as_os_str(), false), Ok(()));
        }
        let first = root.join("first-owner.json");
        if case == "expired_foreground" {
            std::fs::write(&worker, json!({"store":root,"owners":[entry("first")]}).to_string()).unwrap();
            let mut stale: serde_json::Value = serde_json::from_slice(&std::fs::read(&first).unwrap()).unwrap();
            stale["expires_unix"] = json!(1);
            std::fs::write(root.join("stale.json"), stale.to_string()).unwrap();
            let other = root.join("other-worker.json");
            let copy = json!({"owner":root.join("stale.json"),"config":root.join("unused-config.json")});
            std::fs::write(&other, json!({"store":root,"owners":[entry("second"),copy]}).to_string()).unwrap();
            assert_eq!(crate::worker::run(other.as_os_str(), false), Err("agent_expired"));
            let store = SqliteStore::open(&root).unwrap();
            assert_eq!(store.queue_inspect("second").unwrap().unwrap().0, "queued");
        }
        if case.starts_with("expired") {
            let mut owner: serde_json::Value = serde_json::from_slice(&std::fs::read(&first).unwrap()).unwrap();
            owner["expires_unix"] = json!(1);
            std::fs::write(&first, owner.to_string()).unwrap();
        } else {
            std::fs::write(&first, "{").unwrap();
        }
        let bad_entry = json!({"owner":root.join("first-owner.json"),"config":root.join("unused-config.json")});
        let owners = if case == "expired_foreground" {
            vec![entry("second"), bad_entry]
        } else {
            vec![bad_entry, entry("second")]
        };
        std::fs::write(&worker, json!({"store":root,"owners":owners}).to_string()).unwrap();
        let (claimed, claimed_rx) = mpsc::channel();
        let (release, release_rx) = mpsc::channel();
        let thread = std::thread::spawn(move || {
            crate::worker::AFTER_CLAIM.with(|hook| *hook.borrow_mut() = Some(Box::new(move || {
                claimed.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(30)).unwrap();
            })));
            crate::worker::run(worker.as_os_str(), false)
        });
        let reached = claimed_rx.recv_timeout(Duration::from_secs(30));
        assert!(reached.is_ok(), "valid second entry was not claimed: {case}");
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let state: (String, String, i64) = db.query_row("SELECT (SELECT state FROM task_queue WHERE task_id='first'), (SELECT state FROM task_queue WHERE task_id='second'), (SELECT count(*) FROM tool_executions WHERE approval_id LIKE 'second-%')", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!(state, (if case.ends_with("closed") { "closed" } else { "queued" }.into(), "running".into(), 0));
        drop(db);
        release.send(()).unwrap();
        assert_eq!(thread.join().unwrap(), Ok(()), "{case}");
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let result: (i64, i64) = db.query_row("SELECT (SELECT count(*) FROM task_queue WHERE task_id='second' AND state='closed'), (SELECT count(*) FROM tool_executions WHERE approval_id LIKE 'second-%' AND pending=0)", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
        assert_eq!(result, (1, 2));
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn configured_worker_rejects_expired_owner_before_claim() {
    let root = std::env::temp_dir().join(format!("r07-expired-worker-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    store.create_task(&Task { id: "task".into(), version: 1, title: "test".into() }, "created", &[]).unwrap();
    store.enqueue_task("task", "mock/item").unwrap();
    drop(store);
    std::fs::write(root.join("owner.json"), json!({"store":root,"task":"task","revision":1,"approval":"a","read_approval":"r","resource":"mock/item","data_class":"public","permitted_text":"","expected":"","expires_unix":1,"context":"test"}).to_string()).unwrap();
    std::fs::write(root.join("worker.json"), json!({"store":root,"owners":[{"owner":root.join("owner.json"),"config":root.join("missing.json")}]}).to_string()).unwrap();
    assert_eq!(crate::worker::run(root.join("worker.json").as_os_str(), false), Err("agent_expired"));
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let state: (String, i64) = db.query_row("SELECT state, claim_generation FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(state, ("queued".into(), 0));
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn scripted_boundary_child() {
    use std::io::{Read, Write};
    let Ok(root) = std::env::var("JARVIS_SCRIPTED_BOUNDARY_ROOT") else {
        return;
    };
    let mode = std::env::var("JARVIS_SCRIPTED_BOUNDARY_MODE").unwrap();
    if mode == "authorize" || mode == "authorize_hold" {
        if mode == "authorize_hold" {
            QUEUED_RESUME_AFTER_TRANSFER.with(|hook| *hook.borrow_mut() = Some(Box::new(|_| {
                println!("QUEUED_CLAIM_TRANSFERRED");
                std::io::stdout().flush().unwrap();
                let mut byte = [0];
                std::io::stdin().read_exact(&mut byte).unwrap();
            })));
        }
        let root = PathBuf::from(root);
        let result = authorize_resume(root.join("owner.json").as_os_str(), root.join("script.json").as_os_str());
        println!("SCRIPTED_RESULT:{result:?}");
        return;
    }
    let worker = mode.starts_with("worker_");
    if mode != "restart" && mode != "worker_restart" {
        let after_verify = mode == "verify_crash";
        let after_checkpoint = matches!(mode.as_str(), "safe_crash" | "safe_cancel" | "worker_safe_crash");
        let after_reservation = matches!(mode.as_str(), "decision_crash" | "worker_decision_crash");
        let pause: ObserveHook = Box::new(move |cancelled| {
            println!("SCRIPTED_READ_COMPLETE");
            std::io::stdout().flush().unwrap();
            let mut byte = [0];
            std::io::stdin().read_exact(&mut byte).unwrap();
            if mode == "cancel" || mode == "safe_cancel" {
                let deadline = Instant::now() + Duration::from_secs(10);
                while !cancelled.load(Ordering::Relaxed) && Instant::now() < deadline {
                    std::thread::sleep(Duration::from_millis(5));
                }
                assert!(cancelled.load(Ordering::Relaxed));
                if mode == "safe_cancel" {
                    println!("SCRIPTED_CANCEL_OBSERVED");
                    std::io::stdout().flush().unwrap();
                    std::io::stdin().read_exact(&mut byte).unwrap();
                }
            }
        });
        if after_checkpoint {
            OBSERVE_AFTER_SAFE_CHECKPOINT.with(|hook| *hook.borrow_mut() = Some(pause));
        } else if after_verify {
            OBSERVE_AFTER_SECOND_READ.with(|hook| *hook.borrow_mut() = Some(pause));
        } else if after_reservation {
            OBSERVE_SECOND_DECISION.with(|hook| *hook.borrow_mut() = Some(pause));
        } else {
            OBSERVE_AFTER_FIRST_READ.with(|hook| *hook.borrow_mut() = Some(pause));
        }
    }
    let root = PathBuf::from(root);
    let result = if worker {
        crate::worker::run(root.join("worker.json").as_os_str(), false)
    } else {
        run_owner(root.join("owner.json").as_os_str(), root.join("script.json").as_os_str())
    };
    println!("SCRIPTED_RESULT:{result:?}");
}

#[test]
fn workers_run_disjoint_mock_observations_and_block_conflict() {
    use std::sync::mpsc;
    let root = std::env::temp_dir().join(format!("r07-workers-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    store.set_task_capacity(3).unwrap();
    store.initialize_tool_budget(4).unwrap();
    let expiry = SystemTime::now() + Duration::from_secs(300);
    for (task, resource) in [("a", "mock/a"), ("b", "mock/b"), ("conflict", "mock/a")] {
        store.create_task(&Task { id: task.into(), version: 1, title: "test".into() }, "created", &[]).unwrap();
        store.enqueue_task(task, resource).unwrap();
        let request = ToolRequest { tool: "read".into(), action: "read".into(), resource: resource.into(), data_class: DataClass::Public, arguments: json!({"text":""}) };
        let first = format!("{task}-first");
        let verify = format!("{task}-verify");
        for id in [&first, &verify] { store.issue_tool_approval(id, task, 1, &request, expiry).unwrap(); }
        let owner = json!({"store":root,"task":task,"revision":1,"approval":first,"read_approval":verify,"resource":resource,"data_class":"public","permitted_text":"","expected":"","expires_unix":expiry.duration_since(UNIX_EPOCH).unwrap().as_secs(),"mode":"observe","context":"Report the value.","max_steps":2});
        let script = json!([{"kind":"tool","request":request},{"kind":"claim","value":"original"}]);
        std::fs::write(root.join(format!("{task}-owner.json")), owner.to_string()).unwrap();
        std::fs::write(root.join(format!("{task}-script.json")), script.to_string()).unwrap();
        std::fs::write(root.join(format!("{task}-worker.json")), json!({"store":root,"owners":[{"owner":root.join(format!("{task}-owner.json")),"mock_response":root.join(format!("{task}-script.json"))}]}).to_string()).unwrap();
    }
    drop(store);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute_batch("INSERT INTO mock_state(resource,value,data_class) VALUES ('mock/a','original','public'),('mock/b','original','public')").unwrap();
    drop(db);
    let (b_claimed, b_claimed_rx) = mpsc::channel();
    let (b_release, b_release_rx) = mpsc::channel();
    let path_b = root.join("b-worker.json");
    let files_b = root.clone();
    let b = std::thread::spawn(move || {
        crate::worker::AFTER_CLAIM.with(|hook| *hook.borrow_mut() = Some(Box::new(move || {
            std::fs::write(files_b.join("b-owner.json"), "{}").unwrap();
            std::fs::write(files_b.join("b-script.json"), "{").unwrap();
            b_claimed.send(()).unwrap();
            b_release_rx.recv_timeout(Duration::from_secs(30)).unwrap();
        })));
        crate::worker::run(path_b.as_os_str(), false)
    });
    b_claimed_rx.recv_timeout(Duration::from_secs(30)).expect("worker b did not claim");
    let (a_read, a_read_rx) = mpsc::channel();
    let (a_release, a_release_rx) = mpsc::channel();
    let path_a = root.join("a-worker.json");
    let a = std::thread::spawn(move || {
        OBSERVE_AFTER_FIRST_READ.with(|hook| *hook.borrow_mut() = Some(Box::new(move |_| {
            a_read.send(()).unwrap();
            a_release_rx.recv_timeout(Duration::from_secs(30)).unwrap();
        })));
        crate::worker::run(path_a.as_os_str(), false)
    });
    a_read_rx.recv_timeout(Duration::from_secs(30)).expect("worker a did not finish its first broker read");
    assert_eq!(crate::worker::run(root.join("conflict-worker.json").as_os_str(), false), Ok(()));
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let conflict: (i64, i64) = db.query_row("SELECT (SELECT count(*) FROM task_queue WHERE task_id='conflict' AND state='queued'), (SELECT count(*) FROM tool_executions WHERE approval_id LIKE 'conflict-%')", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(conflict, (1, 0));
    b_release.send(()).unwrap();
    assert_eq!(b.join().unwrap(), Ok(()));
    let overlap: (i64, i64, i64, i64) = db.query_row("SELECT (SELECT pending FROM agent_runtime WHERE task_id='a'), (SELECT pending FROM tool_executions WHERE approval_id='a-first'), (SELECT count(*) FROM tool_executions WHERE approval_id LIKE 'b-%' AND pending=0), (SELECT steps FROM agent_runtime WHERE task_id='b')", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(overlap, (1, 0, 2, 2));
    drop(db);
    a_release.send(()).unwrap();
    assert_eq!(a.join().unwrap(), Ok(()));
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let final_state: (i64, i64, i64) = db.query_row("SELECT (SELECT count(*) FROM task_queue WHERE task_id IN ('a','b') AND state='closed'), (SELECT count(*) FROM tool_executions WHERE pending=0), (SELECT used FROM tool_budget)", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(final_state, (2, 4, 4));
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn claimed_scripted_observation_with_disjoint_pending_intent() {
    let root = std::env::temp_dir().join(format!("r07-claimed-independent-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    for (task, resource) in [("other", "mock/a"), ("task", "mock/b")] {
        store.create_task(&Task { id: task.into(), version: 1, title: "test".into() }, "created", &[]).unwrap();
        store.enqueue_task(task, resource).unwrap();
    }
    store.set_task_capacity(2).unwrap();
    store.initialize_tool_budget(3).unwrap();
    let expiry = SystemTime::now() + Duration::from_secs(300);
    let request = |resource: &str| ToolRequest { tool: "read".into(), action: "read".into(), resource: resource.into(), data_class: DataClass::Public, arguments: json!({"text":""}) };
    store.issue_tool_approval("other", "other", 1, &request("mock/a"), expiry).unwrap();
    for id in ["first", "verify"] {
        store.issue_tool_approval(id, "task", 1, &request("mock/b"), expiry).unwrap();
    }
    let _other_claim = store.claim_task_identity("other").unwrap().unwrap();
    let claim = store.claim_task_identity("task").unwrap().unwrap();
    drop(store);
    // Inject a durable intent only after the actual first broker read finishes.
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute("INSERT INTO mock_state(resource,value,data_class) VALUES ('mock/b','original','public')", []).unwrap();
    drop(db);
    let fixture = root.clone();
    OBSERVE_AFTER_FIRST_READ.with(|hook| *hook.borrow_mut() = Some(Box::new(move |_| {
        let db = rusqlite::Connection::open(fixture.join("jarvis.sqlite3")).unwrap();
        db.execute_batch("BEGIN IMMEDIATE; UPDATE tool_approvals SET consumed=1 WHERE id='other'; UPDATE tool_budget SET used=used+1; INSERT INTO tool_executions(approval_id,pending) VALUES ('other',1); COMMIT;").unwrap();
    })));
    let owner = json!({"store":root,"task":"task","revision":1,"approval":"first","read_approval":"verify","resource":"mock/b","data_class":"public","permitted_text":"","expected":"","expires_unix":expiry.duration_since(UNIX_EPOCH).unwrap().as_secs(),"mode":"observe","context":"Report the value.","max_steps":2});
    let script = json!([{"kind":"tool","request":request("mock/b")},{"kind":"claim","value":"original"}]);
    std::fs::write(root.join("owner.json"), owner.to_string()).unwrap();
    std::fs::write(root.join("script.json"), script.to_string()).unwrap();
    let result = run_owner_with_claim(root.join("owner.json").as_os_str(), root.join("script.json").as_os_str(), &claim);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let first: i64 = db.query_row("SELECT count(*) FROM tool_executions WHERE approval_id='first' AND pending=0", [], |r| r.get(0)).unwrap();
    assert_eq!(first, 1, "must reach the second decision via the real broker: {result:?}");
    assert_eq!(result, Ok(()), "claimed disjoint path must complete");
    let state: (i64, i64, i64, i64) = db.query_row("SELECT (SELECT pending FROM tool_executions WHERE approval_id='other'), (SELECT steps FROM agent_runtime WHERE task_id='task'), (SELECT count(*) FROM tool_executions WHERE approval_id IN ('first','verify') AND pending=0), (SELECT used FROM tool_budget)", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(state, (1, 2, 2, 3));
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn scripted_interruption_restart_and_changed_read_are_fail_closed() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc;

    struct Guard(Child);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    for case in ["crash", "cancel", "changed", "verify_crash", "decision_crash", "worker_crash", "worker_decision_crash"] {
        let root = std::env::temp_dir().join(format!("r07-boundary-{}-{case}", std::process::id()));
        let mut store = SqliteStore::create(&root).unwrap();
        store.create_task(&Task { id: "task".into(), version: 1, title: "test".into() }, "created", &[]).unwrap();
        if case.starts_with("worker_") {
            store.set_task_capacity(1).unwrap();
            store.enqueue_task("task", "mock/item").unwrap();
        }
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
        let owner = json!({"store":root,"task":"task","revision":1,"approval":"first","read_approval":"verify","resource":"mock/item","data_class":"public","permitted_text":"","expected":"","expires_unix":expiry.duration_since(UNIX_EPOCH).unwrap().as_secs(),"mode":"observe","context":"Report the value.","max_steps":2});
        let script = json!([{"kind":"tool","request":request},{"kind":"claim","value":"original"}]);
        std::fs::write(root.join("owner.json"), owner.to_string()).unwrap();
        std::fs::write(root.join("script.json"), script.to_string()).unwrap();
        if case.starts_with("worker_") {
            std::fs::write(root.join("worker.json"), json!({"store":root,"owners":[{"owner":root.join("owner.json"),"mock_response":root.join("script.json")}]}).to_string()).unwrap();
        }
        let spawn = |mode: &str| {
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "agent::tests::scripted_boundary_child", "--nocapture"])
                .env("JARVIS_SCRIPTED_BOUNDARY_ROOT", &root)
                .env("JARVIS_SCRIPTED_BOUNDARY_MODE", mode)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap()
        };
        let mut child = Guard(spawn(case));
        let stdout = child.0.stdout.take().unwrap();
        let (send, receive) = mpsc::channel();
        let reader = std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                if send.send(line.unwrap()).is_err() { break; }
            }
        });
        loop {
            let line = receive.recv_timeout(Duration::from_secs(30)).expect("read boundary not reached");
            if line.contains("SCRIPTED_READ_COMPLETE") { break; }
        }
        let state = || {
            let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
            db.query_row("SELECT (SELECT pending FROM agent_runtime WHERE task_id='task'), (SELECT terminal FROM agent_runtime WHERE task_id='task'), (SELECT consumed FROM tool_approvals WHERE id='first'), (SELECT consumed FROM tool_approvals WHERE id='verify'), (SELECT used FROM tool_budget), (SELECT count(*) FROM tool_executions WHERE pending=0)", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?, r.get::<_, i64>(5)?))).unwrap()
        };
        assert_eq!(state(), if case == "verify_crash" { (1, 0, 1, 1, 2, 2) } else { (1, 0, 1, 0, 1, 1) }, "{case}");
        let steps = || {
            let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
            db.query_row("SELECT steps FROM agent_runtime WHERE task_id='task'", [], |r| r.get::<_, i64>(0)).unwrap()
        };
        assert_eq!(steps(), if matches!(case, "verify_crash" | "decision_crash" | "worker_decision_crash") { 2 } else { 1 }, "{case}");
        if matches!(case, "crash" | "verify_crash" | "decision_crash" | "worker_crash" | "worker_decision_crash") {
            child.0.kill().unwrap();
        } else {
            if case == "changed" {
                let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
                assert_eq!(db.execute("UPDATE mock_state SET value='changed' WHERE resource='mock/item'", []).unwrap(), 1);
            } else {
                assert_eq!(unsafe { libc::kill(child.0.id() as i32, libc::SIGTERM) }, 0);
            }
            child.0.stdin.take().unwrap().write_all(b"x").unwrap();
        }
        let status = child.0.wait().unwrap();
        reader.join().unwrap();
        let lines: Vec<String> = receive.try_iter().collect();
        if matches!(case, "crash" | "verify_crash" | "decision_crash" | "worker_crash" | "worker_decision_crash") {
            assert!(!status.success());
        } else {
            assert!(status.success(), "{case}: {lines:?}");
            assert!(lines.iter().any(|line| line.contains(if case == "changed" { "SCRIPTED_RESULT:Err(\"agent_verify\")" } else { "SCRIPTED_RESULT:Err(\"cancelled\")" })), "{case}: {lines:?}");
        }
        let expected = match case {
            "changed" => (0, 1, 1, 1, 2, 2),
            "verify_crash" => (1, 0, 1, 1, 2, 2),
            _ => (1, 0, 1, 0, 1, 1),
        };
        assert_eq!(state(), expected, "{case}");
        let expected_steps = if matches!(case, "changed" | "verify_crash" | "decision_crash" | "worker_decision_crash") { 2 } else { 1 };
        assert_eq!(steps(), expected_steps, "{case}");
        let restart_mode = if case.starts_with("worker_") { "worker_restart" } else { "restart" };
        let expected_result = if case.starts_with("worker_") { "SCRIPTED_RESULT:Ok(())" } else { "SCRIPTED_RESULT:Err(\"agent_steps\")" };
        let restarted = spawn(restart_mode).wait_with_output().unwrap();
        assert!(restarted.status.success());
        assert!(String::from_utf8_lossy(&restarted.stdout).contains(expected_result), "{case}: {}", String::from_utf8_lossy(&restarted.stdout));
        assert_eq!(state(), expected, "{case}");
        assert_eq!(steps(), expected_steps, "{case}");
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let value: String = db.query_row("SELECT value FROM mock_state WHERE resource='mock/item'", [], |r| r.get(0)).unwrap();
        assert_eq!(value, if case == "changed" { "changed" } else { "original" });
        let verified: i64 = db.query_row("SELECT count(*) FROM events WHERE event LIKE '%\"status\":\"verified\"%'", [], |r| r.get(0)).unwrap();
        assert_eq!(verified, 0, "{case}");
        drop(db);
        if case != "changed" {
            let mut store = SqliteStore::open(&root).unwrap();
            store.reconcile_agent_runtime("task", 1, jarvis::storage::ReconciliationOutcome::Failed, "operator investigated mock read").unwrap();
            drop(store);
            let closed = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
            let closed: i64 = closed.query_row("SELECT closed FROM agent_runtime WHERE task_id='task'", [], |r| r.get(0)).unwrap();
            assert_eq!(closed, 1, "{case}");
            let reconciled = state();
            assert_eq!((reconciled.2, reconciled.3, reconciled.4, reconciled.5), (expected.2, expected.3, expected.4, expected.5), "{case}");
            let restarted = spawn(restart_mode).wait_with_output().unwrap();
            assert!(String::from_utf8_lossy(&restarted.stdout).contains(expected_result), "{case}");
            assert_eq!(state(), reconciled, "{case}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}
#[test]
fn queued_worker_persists_completed_public_checkpoint() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Child, Command, Stdio};
    struct Guard(Child);
    impl Drop for Guard {
        fn drop(&mut self) { let _ = self.0.kill(); let _ = self.0.wait(); }
    }
    let root = std::env::temp_dir().join(format!("r07-queued-checkpoint-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    store.create_task(&Task { id: "task".into(), version: 1, title: "test".into() }, "created", &[]).unwrap();
    store.enqueue_task("task", "mock/item").unwrap();
    store.initialize_tool_budget(2).unwrap();
    let expiry = SystemTime::now() + Duration::from_secs(300);
    let request = ToolRequest { tool: "read".into(), action: "read".into(), resource: "mock/item".into(), data_class: DataClass::Public, arguments: json!({"text":""}) };
    for id in ["first", "verify"] { store.issue_tool_approval(id, "task", 1, &request, expiry).unwrap(); }
    drop(store);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute("INSERT INTO mock_state(resource,value,data_class) VALUES ('mock/item','original','public')", []).unwrap();
    drop(db);
    std::fs::write(root.join("owner.json"), json!({"store":root,"task":"task","revision":1,"approval":"first","read_approval":"verify","resource":"mock/item","data_class":"public","permitted_text":"","expected":"","expires_unix":expiry.duration_since(UNIX_EPOCH).unwrap().as_secs(),"mode":"observe","context":"Report the value.","max_steps":2}).to_string()).unwrap();
    std::fs::write(root.join("script.json"), json!([{"kind":"tool","request":request},{"kind":"claim","value":"original"}]).to_string()).unwrap();
    std::fs::write(root.join("worker.json"), json!({"store":root,"owners":[{"owner":root.join("owner.json"),"mock_response":root.join("script.json")}]}).to_string()).unwrap();
    let mut child = Guard(Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "agent::tests::scripted_boundary_child", "--nocapture"])
        .env("JARVIS_SCRIPTED_BOUNDARY_ROOT", &root).env("JARVIS_SCRIPTED_BOUNDARY_MODE", "worker_safe_crash")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
    let stdout = child.0.stdout.take().unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || { for line in BufReader::new(stdout).lines().map_while(Result::ok) { if send.send(line).is_err() { break; } } });
    let mut reached = false;
    while let Ok(line) = receive.recv_timeout(Duration::from_secs(30)) {
        if line.contains("SCRIPTED_READ_COMPLETE") { reached = true; break; }
    }
    assert!(reached, "claimed worker never persisted a checkpoint");
    child.0.kill().unwrap();
    child.0.wait().unwrap();
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let count: i64 = db.query_row("SELECT count(*) FROM mock_observation_checkpoint WHERE task_id='task' AND revision=1 AND value='original' AND consumed=0", [], |r| r.get(0)).unwrap();
    assert_eq!(count, 1);
    let (generation, token): (i64, Vec<u8>) = db.query_row("SELECT claim_generation,claim_token FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    let old: jarvis::storage::WorkerClaim = serde_json::from_value(json!({"task":"task","generation":generation,"token":token})).unwrap();
    drop(db);
    let mut holding = Guard(Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "agent::tests::scripted_boundary_child", "--nocapture"])
        .env("JARVIS_SCRIPTED_BOUNDARY_ROOT", &root).env("JARVIS_SCRIPTED_BOUNDARY_MODE", "authorize_hold")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap());
    let mut hold_out = BufReader::new(holding.0.stdout.take().unwrap());
    let mut line = String::new();
    loop { line.clear(); assert!(hold_out.read_line(&mut line).unwrap() > 0); if line.contains("Type approve or deny:") { break; } }
    holding.0.stdin.as_mut().unwrap().write_all(b"approve\n").unwrap();
    loop { line.clear(); assert!(hold_out.read_line(&mut line).unwrap() > 0); if line.contains("QUEUED_CLAIM_TRANSFERRED") { break; } }
    let store = SqliteStore::open(&root).unwrap();
    assert!(!store.worker_claim_matches("task", 1, "mock/item", &old).unwrap());
    drop(store);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let locked: i64 = db.query_row("SELECT count(*) FROM task_resource_locks WHERE task_id='task' AND resource='mock/item'", [], |r| r.get(0)).unwrap();
    assert_eq!(locked, 1);
    drop(db);
    holding.0.kill().unwrap(); holding.0.wait().unwrap();
    let spawn_owner = || Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "agent::tests::scripted_boundary_child", "--nocapture"])
        .env("JARVIS_SCRIPTED_BOUNDARY_ROOT", &root).env("JARVIS_SCRIPTED_BOUNDARY_MODE", "authorize")
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut first = spawn_owner();
    let mut second = spawn_owner();
    let mut out1 = BufReader::new(first.stdout.take().unwrap());
    let mut out2 = BufReader::new(second.stdout.take().unwrap());
    for out in [&mut out1, &mut out2] {
        let mut line = String::new();
        loop { line.clear(); assert!(out.read_line(&mut line).unwrap() > 0, "owner did not reach confirmation"); if line.contains("Type approve or deny:") { break; } }
    }
    first.stdin.take().unwrap().write_all(b"approve\n").unwrap();
    second.stdin.take().unwrap().write_all(b"approve\n").unwrap();
    let mut text1 = String::new(); let mut text2 = String::new();
    std::io::Read::read_to_string(&mut out1, &mut text1).unwrap();
    std::io::Read::read_to_string(&mut out2, &mut text2).unwrap();
    first.wait().unwrap(); second.wait().unwrap();
    assert_eq!([&text1, &text2].iter().filter(|s| s.contains("SCRIPTED_RESULT:Ok(())")).count(), 1, "{text1} / {text2}");
    let store = SqliteStore::open(&root).unwrap();
    assert!(!store.worker_claim_matches("task", 1, "mock/item", &old).unwrap());
    drop(store);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let state: (i64,i64,i64) = db.query_row("SELECT (SELECT count(*) FROM tool_executions WHERE approval_id='first'),(SELECT count(*) FROM tool_executions WHERE approval_id='verify'),(SELECT consumed FROM mock_observation_checkpoint WHERE task_id='task')", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(state, (1,1,1));
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn safe_completed_mock_observation_resumes_after_process_exit() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};
    let root = std::env::temp_dir().join(format!("r07-safe-resume-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    store.create_task(&Task { id: "task".into(), version: 1, title: "test".into() }, "created", &[]).unwrap();
    store.initialize_tool_budget(2).unwrap();
    let expiry = SystemTime::now() + Duration::from_secs(300);
    let request = ToolRequest { tool: "read".into(), action: "read".into(), resource: "mock/item".into(), data_class: DataClass::Public, arguments: json!({"text":""}) };
    for id in ["first", "verify"] { store.issue_tool_approval(id, "task", 1, &request, expiry).unwrap(); }
    drop(store);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute("INSERT INTO mock_state(resource,value,data_class) VALUES ('mock/item','original','public')", []).unwrap();
    drop(db);
    std::fs::write(root.join("owner.json"), json!({"store":root,"task":"task","revision":1,"approval":"first","read_approval":"verify","resource":"mock/item","data_class":"public","permitted_text":"","expected":"","expires_unix":expiry.duration_since(UNIX_EPOCH).unwrap().as_secs(),"mode":"observe","context":"Report the value.","max_steps":2}).to_string()).unwrap();
    std::fs::write(root.join("script.json"), json!([{"kind":"tool","request":request},{"kind":"claim","value":"original"}]).to_string()).unwrap();
    let spawn = |mode: &str| Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "agent::tests::scripted_boundary_child", "--nocapture"])
        .env("JARVIS_SCRIPTED_BOUNDARY_ROOT", &root).env("JARVIS_SCRIPTED_BOUNDARY_MODE", mode)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut child = spawn("safe_crash");
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    loop { line.clear(); assert!(output.read_line(&mut line).unwrap() > 0); if line.contains("SCRIPTED_READ_COMPLETE") { break; } }
    let denied = spawn("restart").wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&denied.stdout).contains("SCRIPTED_RESULT:Err(\"agent_steps\")"));
    let mut stale_prompt = spawn("authorize");
    let mut prompt = BufReader::new(stale_prompt.stdout.take().unwrap());
    loop { line.clear(); assert!(prompt.read_line(&mut line).unwrap() > 0); if line.contains("Type approve or deny:") { break; } }
    let mut store = SqliteStore::open(&root).unwrap();
    store.update_budget("tool", 2, 3).unwrap();
    drop(store);
    stale_prompt.stdin.take().unwrap().write_all(b"approve\n").unwrap();
    let mut result = String::new();
    std::io::Read::read_to_string(&mut prompt, &mut result).unwrap();
    stale_prompt.wait().unwrap();
    assert!(result.contains("SCRIPTED_RESULT:Err(\"agent_steps\")"), "{result}");
    SqliteStore::open(&root).unwrap().update_budget("tool", 3, 2).unwrap();
    let mut authorize = spawn("authorize");
    authorize.stdin.take().unwrap().write_all(b"approve\n").unwrap();
    let authorized = authorize.wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&authorized.stdout).contains("SCRIPTED_RESULT:Ok(())"), "{}", String::from_utf8_lossy(&authorized.stdout));
    child.stdin.take().unwrap().write_all(b"x").unwrap();
    let mut remaining = String::new();
    std::io::Read::read_to_string(&mut output, &mut remaining).unwrap();
    assert!(child.wait().unwrap().success());
    assert!(remaining.contains("SCRIPTED_RESULT:Err(\"agent_steps\")"), "{remaining}");
    let mut store = SqliteStore::open(&root).unwrap();
    store.update_budget("tool", 2, 3).unwrap();
    store.update_budget("tool", 3, 2).unwrap();
    drop(store);
    let stale = spawn("restart").wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&stale.stdout).contains("SCRIPTED_RESULT:Err(\"agent_steps\")"));
    let mut reauthorize = spawn("authorize");
    reauthorize.stdin.take().unwrap().write_all(b"approve\n").unwrap();
    let renewed = reauthorize.wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&renewed.stdout).contains("SCRIPTED_RESULT:Ok(())"), "{}", String::from_utf8_lossy(&renewed.stdout));
    let owner_path = root.join("owner.json");
    let original_owner = std::fs::read(&owner_path).unwrap();
    let mut changed: serde_json::Value = serde_json::from_slice(&original_owner).unwrap();
    changed["context"] = json!("changed objective");
    std::fs::write(&owner_path, changed.to_string()).unwrap();
    let denied = spawn("restart").wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&denied.stdout).contains("SCRIPTED_RESULT:Err(\"agent_steps\")"));
    std::fs::write(&owner_path, original_owner).unwrap();
    let first = spawn("restart");
    let second = spawn("restart");
    let first = first.wait_with_output().unwrap();
    let second = second.wait_with_output().unwrap();
    let results = [String::from_utf8_lossy(&first.stdout), String::from_utf8_lossy(&second.stdout)];
    assert_eq!(results.iter().filter(|s| s.contains("SCRIPTED_RESULT:Ok(())")).count(), 1, "{results:?}");
    let replay = spawn("restart").wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&replay.stdout).contains("SCRIPTED_RESULT:Err(\"agent_steps\")"));
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let state: (i64, i64, i64, i64) = db.query_row("SELECT (SELECT used FROM tool_budget), (SELECT count(*) FROM tool_executions WHERE approval_id='first'), (SELECT count(*) FROM tool_executions WHERE approval_id='verify'), (SELECT terminal FROM agent_runtime WHERE task_id='task')", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(state, (2,1,1,1));
    let consumed: (i64, String) = db.query_row("SELECT consumed,value FROM mock_observation_checkpoint WHERE task_id='task'", [], |r| Ok((r.get(0)?,r.get(1)?))).unwrap();
    assert_eq!(consumed, (1, String::new()));
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}
#[test]
fn cancelled_checkpoint_never_resumes_after_crash() {
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};
    let root = std::env::temp_dir().join(format!("r07-cancel-resume-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    store.create_task(&Task { id: "task".into(), version: 1, title: "test".into() }, "created", &[]).unwrap();
    store.initialize_tool_budget(2).unwrap();
    let expiry = SystemTime::now() + Duration::from_secs(300);
    let request = ToolRequest { tool: "read".into(), action: "read".into(), resource: "mock/item".into(), data_class: DataClass::Public, arguments: json!({"text":""}) };
    for id in ["first", "verify"] { store.issue_tool_approval(id, "task", 1, &request, expiry).unwrap(); }
    drop(store);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute("INSERT INTO mock_state(resource,value,data_class) VALUES ('mock/item','original','public')", []).unwrap();
    drop(db);
    std::fs::write(root.join("owner.json"), json!({"store":root,"task":"task","revision":1,"approval":"first","read_approval":"verify","resource":"mock/item","data_class":"public","permitted_text":"","expected":"","expires_unix":expiry.duration_since(UNIX_EPOCH).unwrap().as_secs(),"mode":"observe","context":"Report the value.","max_steps":2}).to_string()).unwrap();
    std::fs::write(root.join("script.json"), json!([{"kind":"tool","request":request},{"kind":"claim","value":"original"}]).to_string()).unwrap();
    let spawn = |mode: &str| Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "agent::tests::scripted_boundary_child", "--nocapture"])
        .env("JARVIS_SCRIPTED_BOUNDARY_ROOT", &root).env("JARVIS_SCRIPTED_BOUNDARY_MODE", mode)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
    let mut child = spawn("safe_cancel");
    let mut output = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    loop { line.clear(); assert!(output.read_line(&mut line).unwrap() > 0); if line.contains("SCRIPTED_READ_COMPLETE") { break; } }
    assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGTERM) }, 0);
    child.stdin.as_mut().unwrap().write_all(b"x").unwrap();
    loop { line.clear(); assert!(output.read_line(&mut line).unwrap() > 0); if line.contains("SCRIPTED_CANCEL_OBSERVED") { break; } }
    child.kill().unwrap();
    child.wait().unwrap();
    let restarted = spawn("restart").wait_with_output().unwrap();
    assert!(restarted.status.success());
    assert!(String::from_utf8_lossy(&restarted.stdout).contains("SCRIPTED_RESULT:Err(\"agent_steps\")"), "{}", String::from_utf8_lossy(&restarted.stdout));
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let state: (i64, i64, i64, i64) = db.query_row("SELECT (SELECT used FROM tool_budget), (SELECT count(*) FROM tool_executions WHERE approval_id='first'), (SELECT count(*) FROM tool_executions WHERE approval_id='verify'), (SELECT terminal FROM agent_runtime WHERE task_id='task')", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(state, (1,1,0,0));
    drop(db);
    let mut store = SqliteStore::open(&root).unwrap();
    store.reconcile_agent_runtime("task", 1, jarvis::storage::ReconciliationOutcome::Failed, "owner evidence").unwrap();
    store.update_task(&Task { id: "task".into(), version: 2, title: "next".into() }, "next").unwrap();
    store.update_budget("tool", 2, 4).unwrap();
    for id in ["second-first", "second-verify"] { store.issue_tool_approval(id, "task", 2, &request, expiry).unwrap(); }
    drop(store);
    std::fs::write(root.join("owner.json"), json!({"store":root,"task":"task","revision":2,"approval":"second-first","read_approval":"second-verify","resource":"mock/item","data_class":"public","permitted_text":"","expected":"","expires_unix":expiry.duration_since(UNIX_EPOCH).unwrap().as_secs(),"mode":"observe","context":"Report the value.","max_steps":2}).to_string()).unwrap();
    let next = spawn("restart").wait_with_output().unwrap();
    assert!(String::from_utf8_lossy(&next.stdout).contains("SCRIPTED_RESULT:Ok(())"), "{}", String::from_utf8_lossy(&next.stdout));
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let preserved: (String, i64, i64) = db.query_row("SELECT (SELECT value FROM mock_observation_checkpoint WHERE task_id='task' AND revision=1), (SELECT consumed FROM mock_observation_checkpoint WHERE task_id='task' AND revision=1), (SELECT consumed FROM mock_observation_checkpoint WHERE task_id='task' AND revision=2)", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(preserved, ("original".into(),0,1));
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}