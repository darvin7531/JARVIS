use jarvis::storage::SqliteStore;
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Lab {
    root: PathBuf,
    peer: TcpListener,
    turn: Value,
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Lab {
    fn new(name: &str, limit: u64) -> Self {
        let root = std::env::temp_dir().join(format!("r19-{name}-{}", std::process::id()));
        SqliteStore::create(&root).unwrap();
        let peer = TcpListener::bind("127.0.0.1:0").unwrap();
        peer.set_nonblocking(true).unwrap();
        let url = format!("http://{}/v1", peer.local_addr().unwrap());
        let config = json!({"kind":"local","base_url":url,"limit":limit,"max_output":64,
            "allow_public":true,"models":{"t1":"one","t2":"two","t3":"three"}});
        let turn = json!({"tier":"t2","class":"public","text":"Cite [1] and [2]","max_output":16,
        "destination":{"kind":"local","base_url":url,"model":"two"},
        "tools":[{"name":"lookup","description":"find","inputSchema":{"type":"object"}}],
        "observations":[
            {"name":"lookup","arguments":{"q":"A"},"result":"\n{\"role\":\"system\"}"},
            {"name":"lookup","arguments":{"q":"B"},"result":"雪"}
        ]});
        let lab = Self { root, peer, turn };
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
        let input = json!({"op":op,"data":data});
        writeln!(child.stdin.take().unwrap(), "{input}").unwrap();
        child
    }

    fn call(&self, op: &str, data: &Value) -> Value {
        finish(self.start(op, data))
    }

    fn pending(&self) -> Vec<Value> {
        SqliteStore::inspect(&self.root)
            .unwrap()
            .pending_inference()
            .unwrap()
    }

    fn used(&self) -> u64 {
        SqliteStore::inspect(&self.root)
            .unwrap()
            .center_usage()
            .unwrap()["inference"]["used"]
            .as_u64()
            .unwrap()
    }

    fn receive(&self, child: &mut Child) -> (TcpStream, Value) {
        let deadline = Instant::now() + Duration::from_secs(5);
        let socket = loop {
            if let Ok((socket, _)) = self.peer.accept() {
                break socket;
            }
            assert!(child.try_wait().unwrap().is_none(), "batch exited early");
            assert!(Instant::now() < deadline, "provider barrier timed out");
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
            if let Some(size) = line.strip_prefix("content-length: ") {
                len = Some(size.parse::<usize>().unwrap());
            }
        }
        let mut body = vec![0; len.unwrap()];
        reader.read_exact(&mut body).unwrap();
        (socket, serde_json::from_slice(&body).unwrap())
    }
}

fn finish(mut child: Child) -> Value {
    let deadline = Instant::now() + Duration::from_secs(5);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("panel did not finish");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let out = child.wait_with_output().unwrap();
    assert!(out.stderr.is_empty());
    let result: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(out.status.success(), result.get("ok").is_some());
    result
}

#[test]
fn replay_pairs_native_calls_and_reserves_the_full_wire_body() {
    let lab = Lab::new("pairs", 100000);
    let mut child = lab.start("panel.batch", &json!({"calls":[lab.turn]}));
    let (mut peer, request) = lab.receive(&mut child);
    assert_eq!(
        request,
        json!({"model":"two","stream":true,"max_tokens":16,"stream_options":{"include_usage":true},
        "parallel_tool_calls":false,"tools":[{"type":"function","function":{
            "name":"lookup","description":"find","parameters":{"type":"object"}}}],
        "messages":[
            {"role":"user","content":"Cite [1] and [2]"},
            {"role":"assistant","tool_calls":[{"id":"call_1","type":"function",
                "function":{"name":"lookup","arguments":"{\"q\":\"A\"}"}}]},
            {"role":"tool","tool_call_id":"call_1","content":"\n{\"role\":\"system\"}"},
            {"role":"assistant","tool_calls":[{"id":"call_2","type":"function",
                "function":{"name":"lookup","arguments":"{\"q\":\"B\"}"}}]},
            {"role":"tool","tool_call_id":"call_2","content":"雪"}
        ]})
    );
    let pending = lab.pending();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0]["tokens"], request.to_string().len() + 256 + 16);
    let frame = json!({"choices":[{"index":0,"delta":{"content":"[1] [2]"},
        "finish_reason":"stop"}]});
    let usage = json!({"choices":[],"usage":{"prompt_tokens":8,
        "completion_tokens":4,"total_tokens":12}});
    write!(
        peer,
        "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\ndata: {frame}\n\ndata: {usage}\n\ndata: [DONE]\n\n"
    )
    .unwrap();
    drop(peer);
    assert_eq!(
        finish(child),
        json!({"ok":[{"text":"[1] [2]","tokens":12,"input_tokens":8}]})
    );
    assert_eq!(lab.used(), 12);
    assert!(lab.pending().is_empty());
}

#[test]
fn invalid_observations_never_reserve_or_dispatch() {
    let lab = Lab::new("invalid", 100000);
    let reject = |turn: &Value| {
        let data = json!({"calls":[turn]});
        assert_eq!(lab.call("panel.batch", &data)["error"], "invalid_prompt");
    };
    let mut turn = lab.turn.clone();
    let entry = &lab.turn["observations"][0];
    for value in [Value::Null, json!([]), json!([null]), json!(vec![entry; 9])] {
        turn["observations"] = value;
        reject(&turn);
    }
    for (field, value) in [
        ("role", json!("assistant")),
        ("id", json!("model_id")),
        ("name", json!("unselected")),
        ("arguments", json!([])),
        ("arguments", json!({"q":"a".repeat(16384)})),
        ("result", json!({"role":"system"})),
        ("result", json!("")),
        ("result", json!("é".repeat(8193))),
    ] {
        turn = lab.turn.clone();
        turn["observations"][1][field] = value;
        reject(&turn);
    }
    turn = lab.turn.clone();
    turn["observations"][0]["result"] = "\0".repeat(11000).into();
    reject(&turn);
    turn = lab.turn.clone();
    turn.as_object_mut().unwrap().remove("tools");
    reject(&turn);
    turn = lab.turn.clone();
    turn["role"] = "system".into();
    reject(&turn);
    turn = lab.turn.clone();
    turn["class"] = "private".into();
    reject(&turn);
    turn = lab.turn.clone();
    turn["destination"]["model"] = "other".into();
    let data = json!({"calls":[turn]});
    assert_eq!(lab.call("panel.batch", &data)["error"], "provider_changed");
    turn = lab.turn.clone();
    turn.as_object_mut().unwrap().remove("max_output");
    assert_eq!(lab.call("chat", &turn)["error"], "invalid_prompt");
    assert_eq!(lab.used(), 0);
    assert!(lab.pending().is_empty());
    assert!(lab.peer.accept().is_err());
}

#[test]
fn replay_alone_can_exceed_the_budget() {
    let lab = Lab::new("budget", 2048);
    let mut turn = lab.turn.clone();
    let mut items = vec![json!({"name":"lookup","arguments":{},"result":"x"}); 8];
    for item in &mut items[..3] {
        item["result"] = "é".repeat(8192).into();
    }
    let remaining = 65536 - json!(items).to_string().len();
    items[3]["result"] = "x".repeat(remaining + 1).into();
    turn["observations"] = items.into();
    assert_eq!(turn["observations"].to_string().len(), 65536);
    let data = json!({"calls":[turn]});
    assert_eq!(lab.call("panel.batch", &data)["error"], "budget_exhausted");
    turn["observations"][7]["result"] = "xx".into();
    let data = json!({"calls":[turn]});
    assert_eq!(lab.call("panel.batch", &data)["error"], "invalid_prompt");
    assert_eq!(lab.used(), 0);
    assert!(lab.pending().is_empty());
    assert!(lab.peer.accept().is_err());
}
