use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{DataClass, ToolRequest};
use serde_json::json;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[test]
fn unknown_observation_reaches_inference_and_is_independently_verified() {
    for (case, context, value, model) in [
        (
            "adversarial",
            "Report the value",
            "critical incident architecture",
            "t1-model",
        ),
        (
            "owner-heavy",
            "Investigate a critical incident",
            "ordinary value",
            "t3-model",
        ),
        (
            "owner-code",
            "code: report the value",
            "architecture",
            "t2-model",
        ),
        ("ping", "ping", "critical", "t1-model"),
        (
            "display",
            "Report the value",
            "unknown\n\u{1b}[31m\u{7f}\u{202e}value😀",
            "t1-model",
        ),
    ] {
        check_observation(case, context, value, model);
    }
}

#[test]
#[ignore = "requires provisioned disposable separate-UID executor"]
fn isolated_agent_requires_independent_external_evidence() {
    check_observation(
        "isolated_missing",
        "Report the value",
        "separate-uid fixture",
        "t1-model",
    );
    check_observation(
        "isolated_wrong",
        "Report the value",
        "separate-uid fixture",
        "t1-model",
    );
    check_observation(
        "isolated_forged",
        "Report the value",
        "separate-uid fixture",
        "t1-model",
    );
    check_observation(
        "isolated_present",
        "Report the value",
        "separate-uid fixture",
        "t1-model",
    );
}

#[test]
#[ignore = "requires provisioned disposable separate-UID executor"]
fn isolated_executor_failure_keeps_agent_intent_and_charge() {
    for mode in ["read_only", "observe"] {
        let root = std::env::temp_dir().join(format!(
            "agent-isolated-failure-{}-{mode}",
            std::process::id()
        ));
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
        let expiry = SystemTime::now() + Duration::from_secs(300);
        let request = ToolRequest {
            tool: "read".into(),
            action: "read".into(),
            resource: "mock/fail".into(),
            data_class: DataClass::Public,
            arguments: json!({"text":""}),
        };
        store
            .issue_tool_approval("first", "task", 1, &request, expiry)
            .unwrap();
        store
            .issue_tool_approval("verify", "task", 1, &request, expiry)
            .unwrap();
        drop(store);
        let owner = json!({"store":root,"task":"task","revision":1,"approval":"first","read_approval":"verify","resource":"mock/fail","data_class":"public","permitted_text":"","expected":"","expires_unix":expiry.duration_since(UNIX_EPOCH).unwrap().as_secs(),"mode":mode,"context":"test","max_steps":2});
        let response = if mode == "observe" {
            json!([{"kind":"tool","request":request},{"kind":"claim","value":""}])
        } else {
            serde_json::to_value(&request).unwrap()
        };
        let owner_path = root.join("owner.json");
        let response_path = root.join("response.json");
        std::fs::write(&owner_path, owner.to_string()).unwrap();
        std::fs::write(&response_path, response.to_string()).unwrap();
        let run = || {
            Command::new(env!("CARGO_BIN_EXE_jarvis"))
                .args(["agent", "--owner"])
                .arg(&owner_path)
                .arg("--mock-response")
                .arg(&response_path)
                .output()
                .unwrap()
        };
        let result = run();
        assert!(!result.status.success());
        assert!(String::from_utf8_lossy(&result.stderr).contains("agent_outcome_uncertain"));
        assert!(!run().status.success());
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let state: (i64, i64, i64, i64, i64) = db.query_row("SELECT (SELECT consumed FROM tool_approvals WHERE id='first'), (SELECT consumed FROM tool_approvals WHERE id='verify'), (SELECT used FROM tool_budget), (SELECT pending FROM tool_executions WHERE approval_id='first'), (SELECT count(*) FROM tool_executions)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap();
        assert_eq!(state, (1, 0, 1, 1, 1));
        let events: i64 = db.query_row("SELECT count(*) FROM events WHERE event LIKE '%denied_or_failed%' OR event LIKE '%tool_execution_outcome%'", [], |r| r.get(0)).unwrap();
        assert_eq!(events, 0);
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }
    let log =
        std::fs::read_to_string(std::env::var_os("JARVIS_EXECUTOR_REQUEST_LOG").unwrap()).unwrap();
    assert_eq!(
        log.lines()
            .filter(|line| line.contains("mock/fail"))
            .count(),
        2
    );
}

fn check_observation(case: &str, context: &str, value: &str, model: &str) {
    let root =
        std::env::temp_dir().join(format!("agent-observation-{}-{case}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    store
        .create_task(
            &Task {
                id: "task".into(),
                version: 1,
                title: "diagnose".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    store.initialize_tool_budget(2).unwrap();
    let expiry = SystemTime::now() + Duration::from_secs(300);
    let request = ToolRequest {
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/item".into(),
        data_class: DataClass::Public,
        arguments: json!({"text":""}),
    };
    store
        .issue_tool_approval("first", "task", 1, &request, expiry)
        .unwrap();
    store
        .issue_tool_approval("verify", "task", 1, &request, expiry)
        .unwrap();
    drop(store);
    if case == "isolated_present" {
        use jarvis::secret_store::{CredentialRef, SecretStore};
        let secret_dir =
            std::path::PathBuf::from(std::env::var_os("JARVIS_TEST_SECRET_STORE").unwrap());
        let secret = SecretStore::open(&secret_dir)
            .unwrap()
            .read(&CredentialRef::parse("fixture").unwrap())
            .unwrap();
        assert_eq!(secret.expose(), b"synthetic-cross-boundary-secret-9f2d");
        let attack = "import errno,os,sys\nassert os.geteuid()==int(sys.argv[1]) and os.geteuid()!=int(sys.argv[2])\nassert open(sys.argv[3],'rb').read()==b'separate-uid fixture'\nfor path in sys.argv[4:]:\n try: open(path,'rb')\n except OSError as e: assert e.errno==errno.EACCES\n else: raise AssertionError('executor read protected file')";
        let status = Command::new("sudo")
            .args(["-u", "jarvis-executor", "python3", "-c", attack])
            .arg(std::env::var_os("JARVIS_EXECUTOR_UID").unwrap())
            .arg(unsafe { libc::geteuid() }.to_string())
            .arg(
                std::path::PathBuf::from(std::env::var_os("JARVIS_VERIFIER_FILE").unwrap())
                    .with_file_name("value"),
            )
            .arg(secret_dir.join("fixture"))
            .arg(root.join("jarvis.sqlite3"))
            .status()
            .unwrap();
        assert!(status.success(), "executor OS access check failed");
    }
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute(
        "INSERT INTO mock_state(resource, value, data_class) VALUES ('mock/item', ?1, 'public')",
        [if case.starts_with("isolated_") {
            "unrelated core decoy"
        } else {
            value
        }],
    )
    .unwrap();
    drop(db);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port();
    let value_owned = value.to_owned();
    let server = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut stream = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e)
                    if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    std::thread::sleep(Duration::from_millis(10))
                }
                Err(_) => return None,
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut request = Vec::new();
        let mut buf = [0; 4096];
        loop {
            let n = stream.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            request.extend_from_slice(&buf[..n]);
            if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&request[..end]);
                let length = headers
                    .lines()
                    .find_map(|line| {
                        line.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .and_then(|s| s.trim().parse::<usize>().ok())
                    })
                    .unwrap();
                if request.len() >= end + 4 + length {
                    break;
                }
            }
        }
        let claim = json!({"kind":"claim", "value":value_owned}).to_string();
        let body = format!(
            "{}\n{}\n",
            json!({"response":claim,"done":false}),
            json!({"response":"","done":true,"done_reason":"stop","prompt_eval_count":20,"eval_count":10})
        );
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        )
        .unwrap();
        Some(String::from_utf8(request).unwrap())
    });
    let owner = json!({"store":root,"task":"task","revision":1,"approval":"first","read_approval":"verify","resource":"mock/item","data_class":"public","permitted_text":"","expected":"","expires_unix":expiry.duration_since(UNIX_EPOCH).unwrap().as_secs(),"mode":"observe","context":context});
    let config = json!({"models":[{"name":"t1-model","tier":"t1","capabilities":["text"],"allowed_data":["public"],"trusted_no_truncation":true,"port":port},{"name":"t2-model","tier":"t2","capabilities":["text"],"allowed_data":["public"],"trusted_no_truncation":true,"port":port},{"name":"t3-model","tier":"t3","capabilities":["text"],"allowed_data":["public"],"trusted_no_truncation":true,"port":port}],"limits":{"max_tokens":100},"budget":{"workspace":root,"limit_tokens":1000,"max_input_tokens":512}});
    let owner_path = root.join("owner.json");
    let config_path = root.join("config.json");
    std::fs::write(&owner_path, owner.to_string()).unwrap();
    std::fs::write(&config_path, config.to_string()).unwrap();
    let mut command = Command::new(env!("CARGO_BIN_EXE_jarvis"));
    command
        .args(["agent", "--owner"])
        .arg(owner_path)
        .arg("--config")
        .arg(config_path);
    if case == "isolated_missing" {
        command.env_remove("JARVIS_VERIFIER_FILE");
    } else if case == "isolated_wrong" {
        let verifier = std::path::PathBuf::from(std::env::var_os("JARVIS_VERIFIER_FILE").unwrap());
        command.env("JARVIS_VERIFIER_FILE", verifier.with_file_name("other"));
    } else if case == "isolated_forged" {
        let forged = root.join("forged-evidence");
        std::fs::write(&forged, value).unwrap();
        command.env("JARVIS_VERIFIER_FILE", forged);
    }
    let output = command.output().unwrap();
    let prompt = server.join().unwrap();
    if matches!(
        case,
        "isolated_missing" | "isolated_wrong" | "isolated_forged"
    ) {
        assert!(
            !output.status.success(),
            "agent verified an isolated observation without independent evidence"
        );
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let verified: i64 = db.query_row("SELECT count(*) FROM events WHERE event LIKE '%verified%' AND event NOT LIKE '%unverified%'", [], |r| r.get(0)).unwrap();
        assert_eq!(verified, 0);
        return;
    }
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let request = prompt.unwrap();
    if case == "isolated_present" {
        let sentinel = "synthetic-cross-boundary-secret-9f2d";
        assert!(!request.contains(sentinel), "secret reached model request");
        assert!(!String::from_utf8_lossy(&output.stdout).contains(sentinel));
        assert!(!String::from_utf8_lossy(&output.stderr).contains(sentinel));
        let executor_log =
            std::fs::read_to_string(std::env::var_os("JARVIS_EXECUTOR_REQUEST_LOG").unwrap())
                .unwrap();
        assert!(
            !executor_log.contains(sentinel),
            "secret reached executor log"
        );
        assert!(executor_log.contains("mock/item"));
    }
    let body = request.split_once("\r\n\r\n").unwrap().1;
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["model"], model, "{case}");
    let expected: String = value
        .chars()
        .map(|c| {
            if c.is_ascii_graphic() || c == ' ' {
                c.to_string()
            } else {
                c.escape_unicode().to_string()
            }
        })
        .collect();
    let view: serde_json::Value = serde_json::from_str(
        body["prompt"]
            .as_str()
            .unwrap()
            .split_once("Observed data: ")
            .unwrap()
            .1,
    )
    .unwrap();
    assert_eq!(view["text"], expected);
    assert_eq!(view["classification"], "public");
    assert_eq!(view["untrusted"], true);
    assert_eq!(view["truncated"], false);
    assert!(output.stdout.iter().all(u8::is_ascii));
    assert!(!output.stdout.contains(&0x1b));
    assert!(!output.stdout.contains(&0x7f));
    let result: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(result["observed"], expected);
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()["status"],
        "verified"
    );
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let counts: (i64, i64, i64) = db.query_row("SELECT (SELECT count(*) FROM tool_approvals WHERE id IN ('first','verify') AND consumed=1), (SELECT count(*) FROM tool_executions WHERE approval_id IN ('first','verify') AND pending=0), (SELECT used FROM tool_budget)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!(
        counts,
        if case == "isolated_present" {
            (1, 1, 1)
        } else {
            (2, 2, 2)
        }
    );
    if case == "isolated_present" {
        let event: String = db.query_row("SELECT event FROM events WHERE event LIKE '%evidence_sha256%' ORDER BY rowid DESC LIMIT 1", [], |r| r.get(0)).unwrap();
        let event: serde_json::Value = serde_json::from_str(&event).unwrap();
        assert_eq!(event["evidence_sha256"].as_str().unwrap().len(), 64);
        assert!(jarvis::tool_policy::verify_isolated_evidence(&request, value).is_some());
        assert!(jarvis::tool_policy::verify_isolated_evidence(&request, "wrong").is_none());
        let mut wrong = request;
        wrong.resource = "mock/other".into();
        assert!(jarvis::tool_policy::verify_isolated_evidence(&wrong, value).is_none());
        assert!(jarvis::tool_policy::verify_isolated_evidence(&wrong, "wrong").is_none());
    }
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}
