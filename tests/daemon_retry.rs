use jarvis::storage::{SqliteStore, Task};
use serde_json::json;
use std::{
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn daemon_bounds_rejected_worker_retries() {
    let root = std::env::temp_dir().join(format!("daemon-rejected-{}", std::process::id()));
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
    let expiry = std::time::SystemTime::now() + Duration::from_secs(300);
    let request = jarvis::tool_policy::ToolRequest {
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/item".into(),
        data_class: jarvis::tool_policy::DataClass::Public,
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
    let owner = root.join("invalid.json");
    std::fs::write(&owner, "{").unwrap();
    let worker = root.join("worker.json");
    std::fs::write(
        &worker,
        json!({"store":root,"owners":[{"owner":owner,"mock_response":root.join("script.json")}]})
            .to_string(),
    )
    .unwrap();
    let log = root.join("stderr");
    let daemon = Guard(
        Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["daemon", "--config"])
            .arg(&worker)
            .arg("--socket")
            .arg(root.join("daemon.sock"))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(std::fs::File::create(&log).unwrap()))
            .spawn()
            .unwrap(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if std::fs::read_to_string(&log)
            .unwrap()
            .contains("worker entry 0 rejected")
        {
            break;
        }
        assert!(Instant::now() < deadline, "worker never reached rejection");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_secs(3));
    let errors = std::fs::read_to_string(&log).unwrap();
    let attempts = errors.matches("worker entry 0 rejected").count();
    assert!(
        attempts <= 2,
        "unbounded rejected worker retries: {attempts}"
    );
    let evidence: (i64, i64) = db.query_row("SELECT claim_generation, (SELECT count(*) FROM tool_executions) FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
    assert_eq!(evidence, (0, 0));
    std::fs::write(
        root.join("script.json"),
        json!([{"kind":"tool","request":request},{"kind":"claim","value":"original"}]).to_string(),
    )
    .unwrap();
    std::fs::write(&owner, json!({"store":root,"task":"task","revision":1,"approval":"first","read_approval":"verify","resource":"mock/item","data_class":"public","permitted_text":"","expected":"","expires_unix":expiry.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs(),"mode":"observe","context":"Report the value.","max_steps":2}).to_string()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let closed: bool = db
            .query_row(
                "SELECT state='closed' FROM task_queue WHERE task_id='task'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        if closed {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "corrected entry was not picked up"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_secs(3));
    let evidence: (i64, i64, i64) = db.query_row("SELECT claim_generation, (SELECT count(*) FROM tool_executions), (SELECT used FROM tool_budget) FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!(evidence, (1, 2, 2));
    drop(daemon);
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn stale_exited_claim_cannot_recover_a_new_worker_claim() {
    let root = std::env::temp_dir().join(format!("daemon-retry-stale-{}", std::process::id()));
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
    let old = store.claim_inference_task("task").unwrap().unwrap();
    assert!(store.recover_task("task").unwrap());
    let current = store.claim_inference_task("task").unwrap().unwrap();
    assert!(!store.recover_exited_worker(&old).unwrap());
    assert!(store.recover_exited_worker(&current).unwrap());
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn daemon_retries_exited_predispatch_worker_only_up_to_limit() {
    let root = std::env::temp_dir().join(format!("daemon-retry-{}", std::process::id()));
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
    drop(store);
    let owner = root.join("owner.json");
    let expires = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
        + 300;
    std::fs::write(&owner, json!({"store":root,"task":"task","revision":1,"approval":"write","read_approval":"read","resource":"mock/item","data_class":"public","permitted_text":"approved","expected":"approved","expires_unix":expires,"mode":"write","context":"synthetic"}).to_string()).unwrap();
    let worker = root.join("worker.json");
    std::fs::write(
        &worker,
        json!({"store":root,"owners":[{"owner":owner,"config":root.join("missing.json")}]})
            .to_string(),
    )
    .unwrap();
    let socket = root.join("daemon.sock");
    let _daemon = Guard(
        Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["daemon", "--config"])
            .arg(worker)
            .arg("--socket")
            .arg(socket)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let evidence: (i64, i64, i64, i64) = db.query_row("SELECT claim_generation, (SELECT count(*) FROM events WHERE task_id='task' AND event='task_pre_dispatch_retry'), (SELECT count(*) FROM inference_budget), (SELECT count(*) FROM agent_runtime) FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
        if evidence == (4, 3, 0, 0) {
            break;
        }
        assert!(Instant::now() < deadline, "retry evidence: {evidence:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_secs(2));
    let evidence: (String, i64, i64) = db.query_row("SELECT state, claim_generation, (SELECT count(*) FROM events WHERE task_id='task' AND event='task_pre_dispatch_retry') FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!(evidence, ("running".into(), 4, 3));
    drop(_daemon);
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}
