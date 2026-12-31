use jarvis::storage::SqliteStore;
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Lab {
    root: PathBuf,
    peer: TcpListener,
    chat: Value,
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Lab {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("r17-{name}-{}", std::process::id()));
        SqliteStore::create(&root).unwrap();
        let peer = TcpListener::bind("127.0.0.1:0").unwrap();
        peer.set_nonblocking(true).unwrap();
        let url = format!("http://{}/v1", peer.local_addr().unwrap());
        let chat = json!({"tier":"t2","class":"public","text":"Check the forecast",
            "destination":{"kind":"local","base_url":url,"model":"two"},
            "tools":[{"name":"forecast","description":"Public forecast",
                "inputSchema":{"type":"object","properties":{"city":{"type":"string"}}}}]});
        let lab = Self { root, peer, chat };
        let config = json!({"kind":"local","base_url":url,"allow_public":true,
            "models":{"t1":"one","t2":"two","t3":"three"},"limit":100000,"max_output":64});
        assert_eq!(lab.call("save_provider", &config)["ok"]["has_key"], false);
        lab
    }

    fn start(&self, op: &str, data: &Value) -> Child {
        let mut child = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .arg("panel-api")
            .arg(&self.root)
            .arg(self.root.join("secrets"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let request = json!({"op":op,"data":data});
        writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
        child
    }

    fn call(&self, op: &str, data: &Value) -> Value {
        let out = self.start(op, data).wait_with_output().unwrap();
        assert!(out.stderr.is_empty());
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn used(&self) -> u64 {
        SqliteStore::inspect(&self.root)
            .unwrap()
            .center_usage()
            .unwrap()["inference"]["used"]
            .as_u64()
            .unwrap()
    }

    fn reply(&self, frames: &[Value]) -> Vec<Value> {
        let mut child = self.start("chat", &self.chat);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut socket = loop {
            if let Ok((socket, _)) = self.peer.accept() {
                break socket;
            }
            assert!(child.try_wait().unwrap().is_none(), "chat refused dispatch");
            assert!(Instant::now() < deadline, "no provider request");
            std::thread::sleep(Duration::from_millis(10));
        };
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(&socket);
        let mut len = None;
        for line in reader.by_ref().lines() {
            let line = line.unwrap().to_lowercase();
            if line.is_empty() {
                break;
            }
            if let Some(n) = line.strip_prefix("content-length: ") {
                len = Some(n.parse::<usize>().unwrap());
            }
        }
        let mut body = vec![0; len.unwrap()];
        reader.read_exact(&mut body).unwrap();
        let mut expected = json!({"model":"two","stream":true,"max_tokens":64,
            "stream_options":{"include_usage":true},
            "messages":[{"role":"user","content":"Check the forecast"}]});
        if self.chat.get("tools").is_some() {
            expected["parallel_tool_calls"] = false.into();
            expected["tools"] = json!([{"type":"function","function":{
                "name":"forecast","description":"Public forecast",
                "parameters":self.chat["tools"][0]["inputSchema"]}}]);
        }
        assert_eq!(serde_json::from_slice::<Value>(&body).unwrap(), expected);
        let mut response = String::from("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
        for frame in frames {
            response.push_str(&format!("data: {frame}\n\n"));
        }
        response.push_str("data: [DONE]\n\n");
        socket.write_all(response.as_bytes()).unwrap();
        drop(socket);
        let out = child.wait_with_output().unwrap();
        assert!(out.stderr.is_empty());
        let lines: Vec<Value> = serde_json::Deserializer::from_slice(&out.stdout)
            .into_iter()
            .collect::<Result<_, _>>()
            .unwrap();
        assert_eq!(
            out.status.success(),
            lines.last().unwrap().get("ok").is_some()
        );
        lines
    }
}

fn chunk(delta: Value, finish: Option<&str>) -> Value {
    json!({"choices":[{"index":0,"delta":delta,"finish_reason":finish}]})
}

fn usage(output: u64) -> Value {
    json!({"choices":[],"usage":{"prompt_tokens":8,"completion_tokens":output,
        "total_tokens":8 + output}})
}

fn call(name: &str, args: &str) -> Value {
    json!({"index":0,"id":"call_1","type":"function",
        "function":{"name":name,"arguments":args}})
}

#[test]
fn one_fragmented_proposal_or_text_only_after_metered_completion() {
    let lab = Lab::new("stream");
    let start = json!({"tool_calls":[call("fore", "{")]});
    let next = json!({"tool_calls":[{"index":0,"function":{"name":"cast",
        "arguments":"\"city\":\"Pa"}}]});
    let end = json!({"tool_calls":[{"index":0,"function":{"arguments":"ris\"}"}}]});
    let result = lab.reply(&[
        chunk(start, None),
        chunk(next, None),
        chunk(end, None),
        chunk(json!({}), Some("tool_calls")),
        usage(7),
    ]);
    assert_eq!(
        result,
        [json!({"ok":{"tokens":15,"input_tokens":8,
            "proposal":{"name":"forecast","arguments":{"city":"Paris"}}}})]
    );
    assert_eq!(lab.used(), 15);
    assert!(lab.peer.accept().is_err());
    let text = chunk(json!({"content":"Sunny"}), Some("stop"));
    assert_eq!(
        lab.reply(&[text, usage(2)]),
        [
            json!({"delta":"Sunny"}),
            json!({"ok":{"tokens":10,"input_tokens":8}})
        ]
    );
    assert_eq!(lab.used(), 25);
}

#[test]
fn malformed_tools_never_reserve_or_dispatch() {
    let lab = Lab::new("invalid");
    let tool = &lab.chat["tools"][0];
    let mut many = Vec::new();
    for i in 0..33 {
        let mut item = tool.clone();
        item["name"] = format!("tool_{i}").into();
        many.push(item);
    }
    let large = "a".repeat(16384);
    for tools in [
        json!([]),
        json!(many),
        json!([tool, tool]),
        json!([{"name":"bad.name","description":"x","inputSchema":{"type":"object"}}]),
        json!([{"name":"x".repeat(65),"description":"x","inputSchema":{"type":"object"}}]),
        json!([{"name":"x","description":"x","inputSchema":{"type":"array"}}]),
        json!([{"name":"x","description":"x","inputSchema":{"type":"object"},"extra":1}]),
        json!([{"name":"x","description":"x","inputSchema":{"type":"object","x":large}}]),
    ] {
        let mut data = lab.chat.clone();
        data["tools"] = tools;
        assert_eq!(lab.call("chat", &data)["error"], "invalid_prompt");
    }
    assert_eq!(lab.used(), 0);
    assert!(lab.peer.accept().is_err());
}

#[test]
fn rejected_proposals_still_settle_known_usage() {
    let lab = Lab::new("reject");
    let valid = call("forecast", "{}");
    let oversized = json!({"x":"a".repeat(16384)}).to_string();
    let mut used = 0;
    for (calls, reason) in [
        (json!([call("other", "{}")]), "tool_calls"),
        (json!([call("forecast", "[]")]), "tool_calls"),
        (json!([call("forecast", "{")]), "tool_calls"),
        (json!([call("forecast", &oversized)]), "tool_calls"),
        (json!([valid, valid]), "tool_calls"),
        (json!([valid]), "stop"),
        (json!([valid]), "length"),
    ] {
        let frame = chunk(json!({"tool_calls":calls}), Some(reason));
        assert_eq!(
            lab.reply(&[frame, usage(3)]),
            [json!({"error":"provider_failed"})]
        );
        used += 11;
        assert_eq!(lab.used(), used);
    }
    let frame = chunk(json!({"tool_calls":[valid]}), Some("tool_calls"));
    assert_eq!(
        lab.reply(&[frame.clone(), usage(65)]),
        [json!({"error":"budget_exhausted"})]
    );
    assert_eq!(lab.used(), used + 73);
    assert_eq!(lab.reply(&[frame]), [json!({"error":"provider_failed"})]);
    assert!(lab.used() > used + 73);
    assert_eq!(lab.call("chat", &lab.chat)["error"], "budget_exhausted");
    assert!(lab.peer.accept().is_err());
}

#[test]
fn plain_chat_rejects_even_a_well_formed_call() {
    let mut lab = Lab::new("plain");
    lab.chat.as_object_mut().unwrap().remove("tools");
    let delta = json!({"tool_calls":[call("forecast", "{}")]});
    let frame = chunk(delta, Some("tool_calls"));
    assert_eq!(
        lab.reply(&[frame, usage(3)]),
        [json!({"error":"provider_failed"})]
    );
}
