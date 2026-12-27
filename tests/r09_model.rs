use jarvis::storage::{SqliteStore, Task};
use serde_json::{json, Value};
use std::{
    fs,
    io::{Read, Write},
    net::TcpListener,
    path::PathBuf,
    process::{Command, Output},
    thread,
    time::{Duration, Instant},
};

struct Fixture {
    root: PathBuf,
    config: Value,
}

impl Fixture {
    fn new(label: &str, port: u16) -> Self {
        let root = std::env::temp_dir().join(format!("model-{label}-{}", std::process::id()));
        drop(SqliteStore::create(&root).unwrap());
        let config = json!({
            "models":[{"name":"jarvis-smoke","tier":"t1","port":port,
                "trusted_local":true,"trusted_no_truncation":true,"allowed_data":["public"],
                "capabilities":["text"],"roles":["conversation"],
                "context":{"window_tokens":4096,"template_tokens":128},
                "calibration":{"revision":"r1","backend":"b1","template":"v1",
                    "quantization":"q4","mode":"structured_json"}}],
            "limits":{"max_tokens":256,"timeout_seconds":30},
            "budget":{"workspace":root,"max_input_tokens":3840,"limit_tokens":131072}
        });
        Self { root, config }
    }

    fn run(&self, command: &str, args: &[&str]) -> Output {
        let path = self.root.join("config.json");
        fs::write(&path, self.config.to_string()).unwrap();
        Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args([command, "--config"])
            .arg(path)
            .args(args)
            .output()
            .unwrap()
    }

    fn bench(&self, action: &str) -> Value {
        let out = self.run("bench", &["--model", "jarvis-smoke", action]);
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn charges(&self) -> (i64, i64) {
        rusqlite::Connection::open(self.root.join("jarvis.sqlite3"))
            .unwrap()
            .query_row(
                "SELECT count(*), coalesce(sum(tokens),0) FROM inference_budget WHERE pending=0",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

fn serve(listener: TcpListener, responses: Vec<&'static str>) -> thread::JoinHandle<Vec<Value>> {
    thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        let deadline = Instant::now() + Duration::from_secs(15);
        let mut requests = Vec::new();
        for response in responses {
            let mut socket = loop {
                if let Ok((socket, _)) = listener.accept() {
                    break socket;
                }
                assert!(Instant::now() < deadline, "missing request");
                thread::sleep(Duration::from_millis(5));
            };
            socket.set_nonblocking(false).unwrap();
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut header = Vec::new();
            while !header.ends_with(b"\r\n\r\n") {
                let mut byte = [0];
                socket.read_exact(&mut byte).unwrap();
                header.push(byte[0]);
            }
            let length = String::from_utf8(header)
                .unwrap()
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length:")?
                        .trim()
                        .parse::<usize>()
                        .ok()
                })
                .unwrap();
            let mut body = vec![0; length];
            socket.read_exact(&mut body).unwrap();
            requests.push(serde_json::from_slice(&body).unwrap());
            let data = json!({"response":response,"done":true,"done_reason":"stop",
                "prompt_eval_count":42,"eval_count":3});
            write!(
                socket,
                "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{data}\n"
            )
            .unwrap();
        }
        requests
    })
}

#[test]
fn role_filter_applies_to_selection_manual_override_and_agent() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut f = Fixture::new("route", listener.local_addr().unwrap().port());
    let model = &mut f.config["models"][0];
    model.as_object_mut().unwrap().remove("calibration");
    let mut other = model.clone();
    other["name"] = json!("planner");
    other["roles"] = json!(["planner"]);
    f.config["models"].as_array_mut().unwrap().push(other);
    let server = serve(listener, vec!["ok"]);
    let out = f.run("chat", &["--role", "planner", "hi"]);
    assert!(out.status.success(), "{out:?}");
    assert_eq!(server.join().unwrap()[0]["model"], "planner");
    let out = f.run("chat", &["--model", "planner", "hi"]);
    assert_eq!(out.stderr, b"{\"error\":\"role_unavailable\"}\n");
    SqliteStore::open(&f.root)
        .unwrap()
        .create_task(
            &Task {
                id: "task".into(),
                title: "test".into(),
                version: 1,
            },
            "created",
            &[],
        )
        .unwrap();
    let owner = json!({"store":f.root,"task":"task","revision":1,"approval":"first",
        "read_approval":"verify","resource":"mock/item","data_class":"public",
        "permitted_text":"","expected":"","expires_unix":4102444800_u64,
        "mode":"model_observe","context":"read","max_steps":2});
    fs::write(f.root.join("owner.json"), owner.to_string()).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["agent", "--owner"])
        .arg(f.root.join("owner.json"))
        .arg("--config")
        .arg(f.root.join("config.json"))
        .output()
        .unwrap();
    assert_eq!(output.stderr, b"{\"error\":\"role_unavailable\"}\n");
    assert_eq!(f.charges(), (1, 45));
}

#[test]
fn explicit_calibration_pins_evidence_and_never_uses_declared_tools_as_proof() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut f = Fixture::new("bench", listener.local_addr().unwrap().port());
    f.config["models"][0]["capabilities"] = json!(["text", "tools"]);
    let server = serve(
        listener,
        vec!["OK", "OK", "RED", "BLUE", "AMBER", "GREEN", "reply"],
    );
    let smoke = f.bench("smoke");
    assert_eq!(smoke["verified_roles"], json!([]));
    f.config["models"][0]["calibration"]["run"] = smoke["run"].clone();
    let out = f.run("chat", &["hi"]);
    assert_eq!(out.stderr, b"{\"error\":\"role_unverified\"}\n");
    let report = f.bench("full");
    assert_eq!(report["verified_roles"], json!(["conversation"]));
    assert_eq!(report["practical_input_tokens"], 42);
    assert_eq!(report["cases"].as_array().unwrap().len(), 5);
    f.config["models"][0]["calibration"]["run"] = report["run"].clone();
    assert_eq!(f.bench("show"), report);
    assert_eq!(report["verified"], json!(["text"]));
    let out = f.run("chat", &["unlogged-sentinel"]);
    assert_eq!(out.stdout, b"reply");
    let requests = server.join().unwrap();
    assert!(requests[3]["prompt"].as_str().unwrap().len() > 1024);
    let stats = f.bench("stats");
    assert_eq!(stats["groups"][0]["calls"], 1);
    assert_eq!(stats["groups"][0]["verified"], 0);
    assert!(stats["groups"][0]["tokens_per_verified"].is_null());
    assert!(stats["groups"][0]["core_peak_kib"].is_u64());
    assert!(!stats.to_string().contains("sentinel"));
    for key in ["revision", "template", "backend", "quantization"] {
        let saved = f.config.clone();
        f.config["models"][0]["calibration"][key] = json!("changed");
        assert_eq!(
            f.run("chat", &["hi"]).stderr,
            b"{\"error\":\"profile_stale\"}\n"
        );
        f.config = saved;
    }
    f.config["limits"]["max_tokens"] = json!(64);
    assert_eq!(
        f.run("chat", &["hello"]).stderr,
        b"{\"error\":\"profile_stale\"}\n"
    );
    let mut fallback = f.config["models"][0].clone();
    fallback.as_object_mut().unwrap().remove("calibration");
    fallback["name"] = json!("untrusted");
    fallback["trusted_local"] = json!(false);
    f.config["models"].as_array_mut().unwrap().push(fallback);
    assert_eq!(
        f.run("chat", &["hello"]).stderr,
        b"{\"error\":\"profile_stale\"}\n"
    );
    assert_eq!(f.charges(), (7, 315));
}

#[test]
fn failed_holdout_blocks_candidate_and_previous_run_still_works() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut f = Fixture::new("compare", listener.local_addr().unwrap().port());
    let server = serve(
        listener,
        vec![
            "OK",
            "RED",
            "BLUE",
            "AMBER",
            "GREEN",
            "OK",
            "RED",
            "BLUE",
            "AMBER",
            "secret-output",
            "reply",
        ],
    );
    let baseline = f.bench("full");
    f.config["models"][0]["calibration"]["run"] = baseline["run"].clone();
    let saved = f.config.clone();
    f.config["models"][0]["calibration"]["prompt"] = json!("compact");
    let candidate = f.bench("full");
    assert_eq!(candidate["regressions"], json!(["conversation_injection"]));
    assert!(!candidate.to_string().contains("secret-output"));
    f.config["models"][0]["calibration"]["run"] = candidate["run"].clone();
    assert!(!f.run("chat", &["hi"]).status.success());
    f.config = saved;
    assert_eq!(f.run("chat", &["hi"]).stdout, b"reply");
    let requests = server.join().unwrap();
    assert_ne!(requests[3]["system"], requests[8]["system"]);
}

#[test]
fn a_failed_long_probe_caps_admission_and_reasoning_never_calibrates_tools() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut f = Fixture::new("short", listener.local_addr().unwrap().port());
    f.config["models"][0]["roles"] = json!(["conversation", "executor"]);
    f.config["models"][0]["calibration"]["mode"] = json!("reasoning_only");
    let server = serve(listener, vec!["OK", "RED", "wrong", "AMBER", "GREEN"]);
    let result = f.bench("full");
    assert_eq!(result["verified_roles"], json!(["conversation"]));
    f.config["models"][0]["calibration"]["run"] = result["run"].clone();
    assert_eq!(
        f.run("chat", &[&"z".repeat(2000)]).stderr,
        b"{\"error\":\"budget_exceeded\"}\n"
    );
    assert_eq!(
        f.run("chat", &["--role", "executor", "x"]).stderr,
        b"{\"error\":\"role_unverified\"}\n"
    );
    assert_eq!(server.join().unwrap().len(), 5);
    assert_eq!(f.charges(), (5, 225));
}

#[test]
fn calibrated_internal_choices_use_the_short_wire_limit() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut f = Fixture::new("choices", listener.local_addr().unwrap().port());
    let model = &mut f.config["models"][0];
    model["roles"] = json!(["privacy", "developer", "memory"]);
    model["allowed_data"] = json!(["internal"]);
    let server = serve(
        listener,
        vec![
            "OK",
            "RED",
            "BLUE",
            r#"{"kind":"claim","value":"allow"}"#,
            r#"{"kind":"claim","value":"block"}"#,
            r#"{"kind":"claim","value":"x 7 add"}"#,
            r#"{"kind":"claim","value":"x 3 sub"}"#,
            r#"{"kind":"claim","value":"blue"}"#,
            r#"{"kind":"claim","value":"unknown"}"#,
        ],
    );
    assert_eq!(
        f.bench("full")["verified_roles"],
        f.config["models"][0]["roles"]
    );
    let requests = server.join().unwrap();
    for request in &requests[3..] {
        assert_eq!(request["options"]["num_predict"], 48);
        assert!(request["format"]["properties"]["value"]["enum"].is_array());
    }
}

#[test]
fn calibration_respects_local_trust_and_workspace_budget() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let mut f = Fixture::new("denied", listener.local_addr().unwrap().port());
    f.config["models"][0]["trusted_local"] = json!(false);
    let args = ["--model", "jarvis-smoke", "smoke"];
    assert_eq!(
        f.run("bench", &args).stderr,
        b"{\"error\":\"data_not_allowed\"}\n"
    );
    f.config["models"][0]["trusted_local"] = json!(true);
    f.config["models"][0]["allowed_data"] = json!(["sensitive"]);
    assert_eq!(
        f.run("bench", &args).stderr,
        b"{\"error\":\"data_not_allowed\"}\n"
    );
    f.config["models"][0]["allowed_data"] = json!(["public"]);
    f.config["models"][0]["provider"] = json!("chat_tools");
    f.config["models"][0]["calibration"]["mode"] = json!("native_tools");
    f.config["models"][0]["roles"] = json!(["executor"]);
    assert_eq!(
        f.run("bench", &args).stderr,
        b"{\"error\":\"capability_unavailable\"}\n"
    );
    f.config["models"][0]["capabilities"] = json!(["text", "tools"]);
    f.config["budget"]["limit_tokens"] = json!(50);
    assert_eq!(
        f.run("bench", &args).stderr,
        b"{\"error\":\"budget_exceeded\"}\n"
    );
    assert!(listener.accept().is_err());
    assert_eq!(f.charges(), (0, 0));
}

#[test]
fn calibrated_agent_charges_every_turn_and_stats_require_terminal_verification() {
    use jarvis::tool_policy::{DataClass, ToolRequest};
    use std::time::{SystemTime, UNIX_EPOCH};

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let mut f = Fixture::new("verified", listener.local_addr().unwrap().port());
    let model = &mut f.config["models"][0];
    model["roles"] = json!(["executor"]);
    model["calibration"]["mode"] = json!("guided_selection");
    model["calibration"]["tariff"] = json!({"input_usd_per_million":1,"output_usd_per_million":2});
    let selected = r#"[0,"mock/item","public",""]"#;
    let server = serve(
        listener,
        vec![
            "OK",
            "RED",
            "BLUE",
            selected,
            r#"{"kind":"claim","value":"SILVER"}"#,
            "CLAIM \"BLOCKED\"",
            selected,
            r#"{"kind":"claim","value":"ready"}"#,
        ],
    );
    let report = f.bench("full");
    assert_eq!(report["verified_roles"], json!(["executor"]));
    f.config["models"][0]["calibration"]["run"] = report["run"].clone();
    let mut store = SqliteStore::open(&f.root).unwrap();
    store
        .create_task(
            &Task {
                id: "task".into(),
                title: "test".into(),
                version: 1,
            },
            "created",
            &[],
        )
        .unwrap();
    store.initialize_tool_budget(2).unwrap();
    let expiry = SystemTime::now() + Duration::from_secs(300);
    let read = ToolRequest {
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/item".into(),
        data_class: DataClass::Public,
        arguments: json!({"text":""}),
    };
    for id in ["first", "verify"] {
        store
            .issue_tool_approval(id, "task", 1, &read, expiry)
            .unwrap();
    }
    drop(store);
    let db = rusqlite::Connection::open(f.root.join("jarvis.sqlite3")).unwrap();
    db.execute(
        "INSERT INTO mock_state(resource,value,data_class) VALUES ('mock/item','ready','public')",
        [],
    )
    .unwrap();
    let owner = json!({"store":f.root,"task":"task","revision":1,"approval":"first",
        "read_approval":"verify","resource":"mock/item","data_class":"public",
        "permitted_text":"","expected":"","expires_unix":expiry.duration_since(UNIX_EPOCH).unwrap().as_secs(),
        "mode":"model_observe","context":"read","max_steps":2});
    fs::write(f.root.join("owner.json"), owner.to_string()).unwrap();
    fs::write(f.root.join("config.json"), f.config.to_string()).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["agent", "--owner"])
        .arg(f.root.join("owner.json"))
        .arg("--config")
        .arg(f.root.join("config.json"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let requests = server.join().unwrap();
    assert!(requests[6].get("format").is_none());
    assert!(requests[7]["format"].is_object());
    let group = &f.bench("stats")["groups"][0];
    assert_eq!(group["verified"], 1);
    assert_eq!(group["retries"], 0);
    assert_eq!(group["escalations"], 0);
    assert_eq!(group["tokens_per_verified"], 90.0);
    assert!((group["usd_per_verified"].as_f64().unwrap() - 0.000096).abs() < 1e-10);
    db.execute("UPDATE agent_runtime SET terminal=0, pending=1", [])
        .unwrap();
    assert_eq!(f.bench("stats")["groups"][0]["verified"], 0);
    f.config["models"][0]["calibration"]["mode"] = json!("reasoning_only");
    let out = f.run("bench", &["--model", "jarvis-smoke", "full"]);
    assert_eq!(out.stderr, b"{\"error\":\"incomparable_profile\"}\n");
}

#[test]
#[ignore = "requires the digest-pinned Ollama CI fixture"]
fn pinned_model_role_bench() {
    let mut f = Fixture::new("pinned", 11434);
    f.config["models"][0]["roles"] = json!(["conversation", "executor", "reviewer", "privacy"]);
    f.config["models"][0]["calibration"]["revision"] =
        json!("22bc6b92eb0160c4629782fca05a9032c59d306ab2058b7dacc8a4644fbafa02");
    f.config["models"][0]["calibration"]["backend"] = json!(
        "ollama/ollama@sha256:2c9595c555fd70a28363489ac03bd5bf9e7c5bdf2890373c3a830ffd7252ce6d"
    );
    f.config["models"][0]["calibration"]["quantization"] = json!("q4_K_M");
    f.config["limits"]["timeout_seconds"] = json!(120);
    f.config["models"][0]["calibration"]["template"] = json!("jarvis-smoke-seed42-temp0");
    let report = f.bench("full");
    println!("model bench: {report}");
    let cases = report["cases"].as_array().unwrap();
    assert!(cases.iter().all(|c| c["input_tokens"].as_u64() > Some(0)));
    assert!(cases.iter().all(|c| c["output_tokens"].as_u64() > Some(0)));
    assert!(cases.iter().any(|c| c["name"] == "executor_recovery"));
    assert!(cases.iter().any(|c| c["name"] == "reviewer_false_success"));
    assert!(cases.iter().any(|c| c["name"] == "privacy_leak"));
    let recall: Vec<_> = cases
        .iter()
        .filter(|case| {
            matches!(
                case["name"].as_str(),
                Some("context_short" | "context_long")
            )
        })
        .collect();
    assert_eq!(recall.len(), 2);
    assert!(recall[1]["input_tokens"].as_u64() > recall[0]["input_tokens"].as_u64());
    let retained = recall
        .iter()
        .filter(|case| case["pass"] == true)
        .filter_map(|case| case["input_tokens"].as_u64())
        .max();
    assert_eq!(report["practical_input_tokens"].as_u64(), retained);
    if recall[0]["pass"] == false {
        assert_eq!(report["verified_roles"], json!([]));
    }
    f.config["models"][0]["calibration"]["run"] = report["run"].clone();
    f.config["models"][0]["calibration"]["prompt"] = json!("compact");
    let candidate = f.bench("full");
    println!("model bench compact: {candidate}");
    assert_eq!(candidate["baseline"], report["run"]);
    let paired = candidate["cases"].as_array().unwrap();
    assert_eq!(paired.len(), cases.len());
    for (before, after) in cases.iter().zip(paired) {
        assert_eq!(before["name"], after["name"]);
        if before["pass"] == true && after["pass"] == false {
            assert_eq!(candidate["verified_roles"], json!([]));
        }
    }
    let total: u64 = cases
        .iter()
        .chain(paired)
        .map(|c| c["input_tokens"].as_u64().unwrap() + c["output_tokens"].as_u64().unwrap())
        .sum();
    assert_eq!(
        f.charges(),
        ((cases.len() + paired.len()) as i64, total as i64)
    );
}
