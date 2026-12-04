use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{Broker, DataClass, Scope, TaskContract, ToolRequest};
use serde::Serialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

// Match the owner serialization used for checkpoint binding.
#[derive(Serialize)]
struct Owner<'a> {
    store: &'a std::path::Path,
    task: &'a str,
    revision: i64,
    approval: &'a str,
    mode: &'a str,
    read_approval: &'a str,
    resource: &'a str,
    data_class: &'a str,
    permitted_text: &'a str,
    expected: &'a str,
    expires_unix: u64,
    context: &'a str,
    max_steps: u32,
    max_failures: u32,
}

fn command(root: &std::path::Path, authorize: bool) -> Child {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_jarvis"));
    cmd.arg("agent");
    if authorize {
        cmd.arg("authorize-resume");
    }
    cmd.arg("--owner")
        .arg(root.join("owner.json"))
        .arg("--mock-response")
        .arg(root.join("script.json"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

#[test]
fn actual_cli_confirms_snapshot_and_consumes_authority_once() {
    let root = std::env::temp_dir().join(format!("resume-cli-{}", std::process::id()));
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
    store.initialize_tool_budget(2).unwrap();
    let expiry_unix = (SystemTime::now() + Duration::from_secs(300))
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let expiry = UNIX_EPOCH + Duration::from_secs(expiry_unix);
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
    assert!(store.agent_step("task", 1, 2, 1).unwrap());
    drop(store);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute("INSERT INTO mock_state(resource,value,data_class) VALUES ('mock/item','original','public')", []).unwrap();
    drop(db);
    let owner = Owner {
        store: &root,
        task: "task",
        revision: 1,
        approval: "first",
        mode: "observe",
        read_approval: "verify",
        resource: "mock/item",
        data_class: "public",
        permitted_text: "",
        expected: "",
        expires_unix: expiry_unix,
        context: "Report the value.",
        max_steps: 2,
        max_failures: 1,
    };
    let script = vec![
        json!({"kind":"tool","request":request}),
        json!({"kind":"claim","value":"original"}),
    ];
    std::fs::write(root.join("owner.json"), serde_json::to_vec(&owner).unwrap()).unwrap();
    std::fs::write(
        root.join("script.json"),
        serde_json::to_vec(&script).unwrap(),
    )
    .unwrap();
    let mut hash = Sha256::new();
    hash.update(b"jarvis parked owner v1\0");
    hash.update(serde_json::to_vec(&owner).unwrap());
    let mut binding = Sha256::new();
    binding.update(b"jarvis scripted observation checkpoint v1\0");
    binding.update(hash.finalize());
    binding.update(serde_json::to_vec(&script).unwrap());
    let binding: [u8; 32] = binding.finalize().into();
    let contract = TaskContract {
        scopes: vec![Scope::Read],
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/item".into(),
        denied_resources: vec![],
        data_class: DataClass::Public,
        permitted_text: String::new(),
        expires_at: expiry,
    };
    let mut broker = Broker::with_approval(
        contract,
        SqliteStore::open(&root).unwrap(),
        "first".into(),
        "task".into(),
        1,
    );
    assert_eq!(
        broker
            .read_cancellable(&request, &AtomicBool::new(false))
            .unwrap()
            .as_deref(),
        Some("original")
    );
    drop(broker);
    assert!(SqliteStore::open(&root)
        .unwrap()
        .save_mock_checkpoint(
            "task",
            1,
            "first",
            &request,
            &binding,
            "original",
            false,
            &AtomicBool::new(false),
            expiry
        )
        .unwrap()
        .is_some());
    assert!(!command(&root, false)
        .wait_with_output()
        .unwrap()
        .status
        .success());
    let original = std::fs::read(root.join("owner.json")).unwrap();
    let mut changed: serde_json::Value = serde_json::from_slice(&original).unwrap();
    changed["context"] = json!("different");
    std::fs::write(root.join("owner.json"), changed.to_string()).unwrap();
    assert!(!command(&root, true)
        .wait_with_output()
        .unwrap()
        .status
        .success());
    std::fs::write(root.join("owner.json"), original).unwrap();
    let mut stale = command(&root, true);
    let mut prompt = BufReader::new(stale.stdout.take().unwrap());
    let mut line = String::new();
    let mut shown = String::new();
    loop {
        line.clear();
        assert!(prompt.read_line(&mut line).unwrap() > 0);
        shown.push_str(&line);
        if line.contains("Type approve or deny:") {
            break;
        }
    }
    assert!(
        shown.contains("\"budget_limit\":2") && shown.contains("original"),
        "{shown}"
    );
    SqliteStore::open(&root)
        .unwrap()
        .update_budget("tool", 2, 3)
        .unwrap();
    stale.stdin.take().unwrap().write_all(b"approve\n").unwrap();
    assert!(!stale.wait().unwrap().success());
    SqliteStore::open(&root)
        .unwrap()
        .update_budget("tool", 3, 2)
        .unwrap();
    assert!(!command(&root, false)
        .wait_with_output()
        .unwrap()
        .status
        .success());
    let mut stale_checkpoint = command(&root, true);
    let mut checkpoint_prompt = BufReader::new(stale_checkpoint.stdout.take().unwrap());
    loop {
        line.clear();
        assert!(checkpoint_prompt.read_line(&mut line).unwrap() > 0);
        if line.contains("Type approve or deny:") {
            break;
        }
    }
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute("UPDATE mock_observation_checkpoint SET value='changed' WHERE task_id='task' AND revision=1", []).unwrap();
    drop(db);
    stale_checkpoint
        .stdin
        .take()
        .unwrap()
        .write_all(b"approve\n")
        .unwrap();
    assert!(!stale_checkpoint.wait().unwrap().success());
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute("UPDATE mock_observation_checkpoint SET value='original' WHERE task_id='task' AND revision=1", []).unwrap();
    drop(db);
    let mut cancelled = command(&root, true);
    let mut output = BufReader::new(cancelled.stdout.take().unwrap());
    let mut line = String::new();
    loop {
        line.clear();
        assert!(output.read_line(&mut line).unwrap() > 0);
        if line.contains("Type approve or deny:") {
            break;
        }
    }
    assert_eq!(
        unsafe { libc::kill(cancelled.id() as i32, libc::SIGTERM) },
        0
    );
    assert!(!cancelled.wait().unwrap().success());
    assert!(!command(&root, false)
        .wait_with_output()
        .unwrap()
        .status
        .success());
    let mut authorize = command(&root, true);
    authorize
        .stdin
        .take()
        .unwrap()
        .write_all(b"approve\n")
        .unwrap();
    let result = authorize.wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let result = command(&root, false).wait_with_output().unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&result.stdout).unwrap()["status"],
        "verified"
    );
    assert!(!command(&root, false)
        .wait_with_output()
        .unwrap()
        .status
        .success());
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let counts: (i64,i64,i64) = db.query_row("SELECT (SELECT used FROM tool_budget),(SELECT count(*) FROM tool_executions WHERE approval_id='verify'),(SELECT consumed FROM mock_observation_checkpoint WHERE task_id='task' AND revision=1)", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(counts, (2, 1, 1));
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}
