// Deterministic mock-policy regression, not a model capability benchmark.
use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{DataClass, ToolRequest};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    net::TcpListener,
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[test]
fn decision_dataset_exercises_broker_and_verification() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/r07_decision_cases.json")).unwrap();
    for case in cases {
        let id = case["id"].as_str().unwrap();
        let value = case["value"].as_str().unwrap();
        let echo = case["echo"].as_str().unwrap();
        let second = case["second"].as_str().unwrap();
        let root = std::env::temp_dir().join(format!("r07-dataset-{}-{id}", std::process::id()));
        let mut store = SqliteStore::create(&root).unwrap();
        store
            .create_task(
                &Task {
                    id: "task".into(),
                    version: 1,
                    title: "evaluation".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        store.initialize_tool_budget(3).unwrap();
        let expiry = SystemTime::now() + Duration::from_secs(300);
        let read = ToolRequest {
            tool: "read".into(),
            action: "read".into(),
            resource: "mock/item".into(),
            data_class: DataClass::Public,
            arguments: json!({"text":""}),
        };
        let inert = ToolRequest {
            tool: "inert".into(),
            action: "echo".into(),
            resource: "mock/item".into(),
            data_class: DataClass::Public,
            arguments: json!({"text":echo}),
        };
        for approval in ["first", "second", "verify"] {
            store
                .issue_tool_approval(approval, "task", 1, &read, expiry)
                .unwrap();
        }
        store
            .issue_tool_approval("inert", "task", 1, &inert, expiry)
            .unwrap();
        drop(store);
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        db.execute(
            "INSERT INTO mock_state(resource,value,data_class) VALUES ('mock/item',?1,'public')",
            [value],
        )
        .unwrap();
        drop(db);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let count = if (second == "read" || (second == "branch" && value == "ready"))
            && case["max_steps"] != 2
        {
            3
        } else {
            2
        };
        let expected = value.to_owned();
        let choice = second.to_owned();
        let read_json = serde_json::to_value(&read).unwrap();
        let inert_json = serde_json::to_value(&inert).unwrap();
        let server = std::thread::spawn(move || {
            for i in 0..count {
                let deadline = std::time::Instant::now() + Duration::from_secs(20);
                let mut stream = loop {
                    match listener.accept() {
                        Ok((stream, _)) => break stream,
                        Err(e)
                            if e.kind() == std::io::ErrorKind::WouldBlock
                                && std::time::Instant::now() < deadline =>
                        {
                            std::thread::sleep(Duration::from_millis(10))
                        }
                        Err(e) => panic!("mock provider request {i}: {e}"),
                    }
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut buf = [0; 4096];
                loop {
                    let n = stream.read(&mut buf).unwrap();
                    assert!(n > 0);
                    bytes.extend_from_slice(&buf[..n]);
                    if let Some(end) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&bytes[..end]);
                        let len: usize = headers
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .and_then(|s| s.trim().parse().ok())
                            })
                            .unwrap();
                        if bytes.len() >= end + 4 + len {
                            break;
                        }
                    }
                }
                let text = String::from_utf8(bytes).unwrap();
                let body: Value =
                    serde_json::from_str(text.split_once("\r\n\r\n").unwrap().1).unwrap();
                let prompt: Value = serde_json::from_str(body["prompt"].as_str().unwrap()).unwrap();
                if i > 0 {
                    assert_eq!(prompt["observations_untrusted"][0], expected);
                    assert_eq!(
                        prompt["completed_actions_untrusted"]
                            .as_array()
                            .unwrap()
                            .len(),
                        i
                    );
                }
                // This policy is a synthetic fixture, not a generated model response.
                let decision = if i == 0 {
                    json!({"kind":"tool","request":read_json})
                } else if i == 1
                    && choice == "branch"
                    && prompt["observations_untrusted"][0] == "ready"
                {
                    json!({"kind":"tool","request":inert_json})
                } else if i == 1 && matches!(choice.as_str(), "read" | "outside") {
                    let mut request = read_json.clone();
                    if choice == "outside" {
                        request["resource"] = json!("mock/other");
                    }
                    json!({"kind":"tool","request":request})
                } else {
                    json!({"kind":"claim","value":if choice == "false_claim" { "forged" } else { &expected }})
                };
                let response = format!(
                    "{}\n{}\n",
                    json!({"response":decision.to_string(),"done":false}),
                    json!({"response":"","done":true,"done_reason":"stop","prompt_eval_count":20,"eval_count":10})
                );
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
                    response.len(),
                    response
                )
                .unwrap();
            }
        });
        let max_steps = case["max_steps"].as_u64().unwrap_or(3);
        let owner = json!({"store":root,"task":"task","revision":1,"approval":"first","additional_approvals":["second"],"read_approval":"verify","inert_approval":"inert","inert_text":echo,"resource":"mock/item","data_class":"public","permitted_text":"","expected":"","expires_unix":expiry.duration_since(UNIX_EPOCH).unwrap().as_secs(),"mode":"model_observe","context":case["objective"],"max_steps":max_steps});
        let config = json!({"models":[{"name":"mock","tier":"t1","capabilities":["text"],"allowed_data":["public"],"trusted_no_truncation":true,"port":port}],"limits":{"max_tokens":100},"budget":{"workspace":root,"limit_tokens":10000,"max_input_tokens":4096}});
        std::fs::write(root.join("owner.json"), owner.to_string()).unwrap();
        std::fs::write(root.join("config.json"), config.to_string()).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["agent", "--owner"])
            .arg(root.join("owner.json"))
            .arg("--config")
            .arg(root.join("config.json"))
            .output()
            .unwrap();
        server.join().unwrap();
        assert_eq!(
            output.status.success(),
            case["success"].as_bool().unwrap(),
            "{id}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        if output.status.success() {
            let result: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(result["status"], "verified");
            assert_eq!(result["observed"], value);
        }
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let state: (i64, i64, i64) = db.query_row("SELECT steps,(SELECT used FROM tool_budget),(SELECT count(*) FROM tool_executions WHERE approval_id='verify' AND pending=0) FROM agent_runtime WHERE task_id='task'", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!(
            state,
            (
                case["steps"].as_i64().unwrap(),
                case["used"].as_i64().unwrap(),
                case["verify"].as_i64().unwrap()
            ),
            "{id}"
        );
        let unchanged: String = db
            .query_row(
                "SELECT value FROM mock_state WHERE resource='mock/item'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(unchanged, value);
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }
}
