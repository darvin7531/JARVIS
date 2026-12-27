use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{DataClass, ToolRequest};
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    process::{Command, Output},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn read_request() -> ToolRequest {
    ToolRequest {
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/item".into(),
        data_class: DataClass::Public,
        arguments: json!({"text":""}),
    }
}

fn call(arguments: &str) -> Value {
    json!({"index":0,"id":"call_1","type":"function",
        "function":{"name":"request_tool","arguments":arguments}})
}

fn frame(delta: Value, finish: Option<&str>) -> String {
    let chunk = json!({"choices":[{"index":0,"delta":delta,"finish_reason":finish}]});
    format!("data: {chunk}\r\n\r\n")
}

const USAGE: &str = "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":32,\"completion_tokens\":8,\"total_tokens\":40}}\n\ndata: [DONE]\n\n";

fn serve(listener: TcpListener, responses: Vec<String>) -> Vec<Value> {
    listener.set_nonblocking(true).unwrap();
    let mut requests = Vec::new();
    for response in responses {
        let deadline = Instant::now() + Duration::from_secs(8);
        let mut socket = loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    assert!(Instant::now() < deadline, "provider request missing");
                    thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("{e}"),
            }
        };
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(&socket);
        let mut headers = String::new();
        while !headers.ends_with("\r\n\r\n") {
            assert_ne!(reader.read_line(&mut headers).unwrap(), 0);
        }
        assert!(headers.starts_with("POST /v1/chat/completions "));
        let length = headers
            .to_ascii_lowercase()
            .lines()
            .find_map(|line| line.strip_prefix("content-length:")?.trim().parse().ok())
            .unwrap();
        let mut body = vec![0; length];
        reader.read_exact(&mut body).unwrap();
        requests.push(serde_json::from_slice(&body).unwrap());
        write!(socket, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n").unwrap();
        for chunk in response.as_bytes().chunks(4096) {
            if socket.write_all(chunk).is_err() {
                break; // The decoder closes an invalid stream early.
            }
        }
    }
    requests
}

struct Run {
    output: Output,
    requests: Vec<Value>,
    executions: u32,
    settled: u32,
}

fn run(protocol: &str, steps: u32, responses: Vec<String>) -> Run {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let root = std::env::temp_dir().join(format!("native-{}-{port}", std::process::id()));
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
    for id in ["first", "verify"] {
        store
            .issue_tool_approval(id, "task", 1, &read_request(), expiry)
            .unwrap();
    }
    drop(store);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute(
        "INSERT INTO mock_state(resource,value,data_class) VALUES ('mock/item','ready','public')",
        [],
    )
    .unwrap();
    let owner = json!({"store":root,"task":"task","revision":1,"approval":"first",
        "read_approval":"verify","resource":"mock/item","data_class":"public",
        "permitted_text":"","expected":"","expires_unix":expiry.duration_since(UNIX_EPOCH).unwrap().as_secs(),
        "mode":"model_observe","context":"Read mock/item and report its value.","max_steps":steps});
    let config = json!({"models":[{"name":"local","provider":protocol,"tier":"t1",
        "capabilities":["text","tools"],"allowed_data":["public"],"port":port,
        "trusted_local":true,"trusted_no_truncation":true,
        "context":{"window_tokens":8192,"template_tokens":128}}],
        "limits":{"max_tokens":256,"max_output_bytes":512,"timeout_seconds":5},
        "budget":{"workspace":root,"limit_tokens":16384,"max_input_tokens":7936}});
    fs::write(root.join("owner.json"), owner.to_string()).unwrap();
    fs::write(root.join("config.json"), config.to_string()).unwrap();
    let server = thread::spawn(move || serve(listener, responses));
    let output = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["agent", "--owner"])
        .arg(root.join("owner.json"))
        .arg("--config")
        .arg(root.join("config.json"))
        .output()
        .unwrap();
    let requests = server.join().unwrap();
    let (executions, settled) = db
        .query_row(
            "SELECT (SELECT count(*) FROM tool_executions),
             (SELECT coalesce(sum(tokens),0) FROM inference_budget WHERE id>0 AND pending=0)",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    drop(db);
    fs::remove_dir_all(root).unwrap();
    Run {
        output,
        requests,
        executions,
        settled,
    }
}

#[test]
fn split_native_request_reaches_the_broker_then_accepts_a_json_claim() {
    let args = json!(read_request()).to_string();
    let (first, rest) = args.split_at(13);
    let mut name = call("");
    name["function"]
        .as_object_mut()
        .unwrap()
        .remove("arguments");
    let start = frame(
        json!({"role":"assistant","content":null,"tool_calls":[name]}),
        None,
    );
    let fragment = |part| {
        frame(
            json!({"tool_calls":[{"index":0,"function":{"arguments":part}}]}),
            None,
        )
    };
    let finish = frame(json!({}), Some("tool_calls"));
    let tool = start + &fragment(first) + &fragment(rest) + &finish + USAGE;
    let claim = json!({"kind":"claim","value":"ready"}).to_string();
    let text = frame(json!({"content":claim}), Some("stop")) + USAGE;
    for steps in [2, 3] {
        let result = run("chat_tools", steps, vec![tool.clone(), text.clone()]);
        assert!(result.output.status.success(), "{:?}", result.output);
        let output: Value = serde_json::from_slice(&result.output.stdout).unwrap();
        assert_eq!(output["status"], "verified");
        assert_eq!(output["observed"], "ready");
        assert_eq!((result.executions, result.settled), (2, 80));
        let decision = &result.requests[0];
        assert_eq!(decision["stream_options"]["include_usage"], true);
        assert_eq!(decision["parallel_tool_calls"], false);
        assert!(decision.get("response_format").is_none());
        assert_eq!(decision["tools"].as_array().unwrap().len(), 1);
        assert_eq!(decision["tools"][0]["type"], "function");
        let function = &decision["tools"][0]["function"];
        assert_eq!(function["name"], "request_tool");
        assert_eq!(function["parameters"]["additionalProperties"], false);
        assert_eq!(
            function["parameters"]["properties"]["arguments"]["required"],
            json!(["text"])
        );
        let followup = &result.requests[1];
        if steps == 2 {
            assert!(followup.get("tools").is_none());
            let schema = &followup["response_format"]["json_schema"]["schema"];
            assert_eq!(schema["properties"]["kind"]["const"], "claim");
        } else {
            assert_eq!(followup["tools"], decision["tools"]);
        }
    }
}

#[test]
fn native_proposals_need_approval_for_the_exact_resource() {
    let mut request = read_request();
    request.resource = "mock/other".into();
    let args = json!(request).to_string();
    let proposal = frame(json!({"tool_calls":[call(&args)]}), Some("tool_calls"));
    let result = run("chat_tools", 2, vec![proposal + USAGE]);
    assert!(result
        .output
        .stderr
        .ends_with(b"{\"error\":\"agent_tool\"}\n"));
    assert_eq!((result.executions, result.settled), (0, 40));
}

#[test]
fn ambiguous_invalid_and_unadvertised_calls_never_reach_the_broker() {
    let args = json!(read_request()).to_string();
    let valid = call(&args);
    let first = frame(json!({"tool_calls":[valid]}), None);
    let finish = frame(json!({}), Some("tool_calls"));
    let text = frame(json!({"content":"other"}), None);
    let changed = frame(
        json!({"tool_calls":[{"index":1,"function":{"arguments":" "}}]}),
        None,
    );
    let raw = json!({"kind":"tool","request":read_request()}).to_string();
    let positional = json!([0, "id", "function", ["request_tool", args]]);
    let duplicate = args.replace("\"text\":", "\"text\":\"x\",\"text\":");
    let wrong_class = args.replace("\"public\"", "{\"public\":null}");
    let mut invalid = vec![
        first.replace("\"delta\":", "\"extra\":true,\"delta\":") + &finish,
        first.replace("\"choices\":", "\"extra\":true,\"choices\":") + &finish,
        text.clone() + &first + &finish,
        first.clone() + &text + &finish,
        first.clone() + &first + &finish,
        first.clone() + &changed + &finish,
        first.clone() + &frame(json!({}), Some("stop")),
        finish.clone(),
        frame(json!({"tool_calls":[valid,valid]}), Some("tool_calls")),
        frame(json!({"tool_calls":[positional]}), Some("tool_calls")),
        frame(
            json!({"content":"mixed","tool_calls":[valid]}),
            Some("tool_calls"),
        ),
        frame(json!({"content":raw}), Some("stop")),
    ];
    for (field, value) in [
        ("/index", json!(1)),
        ("/id", json!("")),
        ("/type", json!("other")),
        ("/function/name", json!("read")),
        ("/function/arguments", json!("{}")),
        ("/function/arguments", json!(duplicate)),
        ("/function/arguments", json!(wrong_class)),
        (
            "/function/arguments",
            json!(args.replace("read", "unknown")),
        ),
    ] {
        let mut bad = valid.clone();
        *bad.pointer_mut(field).unwrap() = value;
        invalid.push(frame(json!({"tool_calls":[bad]}), Some("tool_calls")));
    }
    for field in ["", "/function"] {
        let mut bad = valid.clone();
        bad.pointer_mut(field).unwrap()["extra"] = json!(true);
        invalid.push(frame(json!({"tool_calls":[bad]}), Some("tool_calls")));
    }
    for response in invalid {
        let result = run("chat_tools", 2, vec![response.clone() + USAGE]);
        assert!(
            result
                .output
                .stderr
                .ends_with(b"{\"error\":\"inference_failed\"}\n"),
            "{response}: {:?}",
            result.output
        );
        assert_eq!(result.executions, 0);
    }
    let complete = first.clone() + &finish + USAGE;
    let legacy = run("chat_completions", 2, vec![complete.clone()]);
    assert!(legacy.requests[0].get("tools").is_none());
    assert!(!legacy.output.status.success());
    assert_eq!(legacy.executions, 0);
    let final_step = run("chat_tools", 2, vec![complete.clone(), complete]);
    let schema = &legacy.requests[0]["response_format"]["json_schema"]["schema"];
    let tools = &final_step.requests[0]["tools"];
    assert_eq!(
        tools[0]["function"]["parameters"],
        schema["oneOf"][0]["properties"]["request"]
    );
    assert!(tools.to_string().len() <= schema.to_string().len());
    assert!(!final_step.output.status.success());
    assert_eq!(final_step.executions, 1);
    assert_eq!(final_step.settled, 40);
    let partial = first.clone() + &frame(json!({}), Some("length")) + USAGE;
    let limited = run("chat_tools", 2, vec![partial]);
    assert!(limited
        .output
        .stderr
        .ends_with(b"{\"error\":\"budget_exceeded\"}\n"));
    assert_eq!((limited.executions, limited.settled), (0, 40));
    for terminal in [
        "data: [DONE]\n\n",
        "data: {\"choices\":[],\"usage\":[32,8,40]}\n\ndata: [DONE]\n\n",
        USAGE.trim_end_matches("data: [DONE]\n\n"),
    ] {
        let truncated = run("chat_tools", 2, vec![first.clone() + &finish + terminal]);
        assert!(!truncated.output.status.success());
        assert_eq!((truncated.executions, truncated.settled), (0, 0));
    }
}

#[test]
fn sse_comments_cannot_bypass_the_stream_limit() {
    let comments = format!(":{}\n\n", " ".repeat(512 * 1024)).repeat(16);
    let over = run("chat_tools", 2, vec![comments]);
    assert!(over
        .output
        .stderr
        .ends_with(b"{\"error\":\"budget_exceeded\"}\n"));
    assert_eq!((over.executions, over.settled), (0, 0));
}

#[test]
fn split_arguments_and_normalized_decision_both_have_byte_limits() {
    let args = json!(read_request()).to_string();
    let start = frame(json!({"tool_calls":[call(&" ".repeat(450))]}), None);
    let end = frame(
        json!({"tool_calls":[{"index":0,"function":{"arguments":args}}]}),
        None,
    );
    let over = run("chat_tools", 2, vec![start + &end]);
    assert!(over
        .output
        .stderr
        .ends_with(b"{\"error\":\"budget_exceeded\"}\n"));
    assert_eq!((over.executions, over.settled), (0, 0));

    let padded = format!("{args:>512}");
    let last = frame(json!({"tool_calls":[call(&padded)]}), Some("tool_calls"));
    let over = run("chat_tools", 2, vec![last + USAGE]);
    assert!(over
        .output
        .stderr
        .ends_with(b"{\"error\":\"budget_exceeded\"}\n"));
    assert_eq!((over.executions, over.settled), (0, 40));
}
