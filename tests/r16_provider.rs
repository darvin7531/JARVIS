use jarvis::storage::SqliteStore;
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const BIN: &str = env!("CARGO_BIN_EXE_jarvis");
const KEY: &str = "test-only-auth-sentinel";

struct Lab(PathBuf);

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

impl Lab {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("r16-{name}-{}", std::process::id()));
        SqliteStore::create(&root).unwrap();
        assert!(Command::new(BIN)
            .args(["secret", "init", "--store"])
            .arg(root.join("secrets"))
            .status()
            .unwrap()
            .success());
        Self(root)
    }

    fn start(&self, op: &str, data: &Value) -> Child {
        let mut child = Command::new(BIN)
            .arg("panel-api")
            .arg(&self.0)
            .arg(self.0.join("secrets"))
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
        let out = self.start(op, data).wait_with_output().unwrap();
        assert!(out.stderr.is_empty());
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(!text.contains(KEY));
        let value: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(out.status.success(), value.get("ok").is_some());
        value
    }

    fn usage(&self) -> Value {
        SqliteStore::inspect(&self.0)
            .unwrap()
            .center_usage()
            .unwrap()["inference"]
            .clone()
    }
}

fn config(kind: &str, url: &str) -> Value {
    json!({"kind":kind,"base_url":url,"limit":100000,"max_output":64,
        "models":{"t1":"one","t2":"lab/two:1","t3":"three"},"allow_public":true})
}

#[test]
fn catalog_respects_local_only_and_never_saves_a_draft_key() {
    let lab = Lab::new("catalog");
    fs::write(lab.0.join("local-only"), []).unwrap();
    let draft = json!({"kind":"openai","base_url":"https://api.example.org/v1","key":KEY});
    assert_eq!(lab.call("provider_models", &draft)["error"], "local_only");
    assert_eq!(lab.call("provider", &json!({}))["ok"]["configured"], false);
}

#[test]
fn cloud_keys_are_write_only_rotatable_and_bound_to_the_exact_endpoint() {
    let lab = Lab::new("rotation");
    let initial = lab.call("provider", &json!({}));
    assert_eq!(initial["ok"]["configured"], false);
    assert_eq!(initial["ok"]["kind"], "openai");
    let mut c = config("openai", "https://api.example.org/v1");
    assert!(lab.call("save_provider", &c)["error"].is_string());
    c["key"] = KEY.into();
    let saved = lab.call("save_provider", &c);
    assert_eq!(saved["ok"]["has_key"], true);
    assert_eq!(saved["ok"]["configured"], true);
    assert!(saved["ok"].get("key").is_none());
    assert_eq!(lab.call("provider", &json!({})), saved);
    let path = lab.0.join("provider.json");
    let first = fs::read_to_string(&path).unwrap();
    c["key"] = format!("{KEY}-rotated").into();
    assert_eq!(lab.call("save_provider", &c), saved);
    assert_ne!(first, fs::read_to_string(&path).unwrap());
    c.as_object_mut().unwrap().remove("key");
    c["models"]["t1"] = "new".into();
    assert_eq!(lab.call("save_provider", &c)["ok"]["models"]["t1"], "new");
    for (kind, url) in [
        ("anthropic", "https://api.example.org/v1"),
        ("openai", "https://other.example.org/v1"),
        ("openai", "https://api.example.org/other/v1"),
    ] {
        let response = lab.call("save_provider", &config(kind, url));
        assert!(response["error"].is_string());
    }
    let file = fs::read_to_string(&path).unwrap();
    assert!(!file.contains(KEY));
    let updated = file.replace("api.example.org", "other.example.org");
    fs::write(&path, updated).unwrap();
    let changed = config("openai", "https://other.example.org/v1");
    assert!(lab.call("save_provider", &changed)["error"].is_string());
}

#[test]
fn blocked_or_ambiguous_submissions_do_not_reserve_or_dispatch() {
    let lab = Lab::new("privacy");
    let mut c = config("anthropic", "https://api.example.org/v1");
    c["key"] = KEY.into();
    assert_eq!(lab.call("save_provider", &c)["ok"]["has_key"], true);
    let chat = json!({"tier":"t1","class":"public","text":"test",
        "destination":{"kind":"anthropic","base_url":"https://api.example.org/v1","model":"one"}});
    assert_eq!(lab.call("chat", &chat)["error"], "local_only");
    fs::File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(lab.0.join("panel-public"))
        .unwrap();
    assert_eq!(lab.call("provider", &json!({}))["ok"]["blocked"], false);
    std::os::unix::fs::symlink("missing", lab.0.join("local-only")).unwrap();
    assert_eq!(lab.call("provider", &json!({}))["ok"]["blocked"], true);
    assert_eq!(lab.call("chat", &chat)["error"], "local_only");
    fs::remove_file(lab.0.join("local-only")).unwrap();
    for class in ["internal", "sensitive", "private"] {
        let mut data = chat.clone();
        data["class"] = class.into();
        assert_eq!(lab.call("chat", &data)["error"], "public_required");
    }
    for field in ["history", "tools", "memory", "system", "base_url"] {
        let mut data = chat.clone();
        data[field] = json!([]);
        assert!(lab.call("chat", &data)["error"].is_string());
    }
    c["allow_public"] = false.into();
    assert_eq!(lab.call("save_provider", &c)["ok"]["allow_public"], false);
    assert_eq!(lab.call("chat", &chat)["error"], "public_required");
    assert_eq!(lab.usage(), json!({"used":0,"limit":null}));
    for url in [
        "http://api.example.org/v1",
        "https://localhost/v1",
        "https://[::1]/v1",
        "https://127.0.0.1/v1",
        "https://0x7f.0x0.0x0.0x1a/v1",
        "https://169.254.169.254/v1",
        "https://user@api.example.org/v1",
        "https://api.example.org/%2e%2e/v1",
        "https://api.example.org/../v1",
        "https://api.example.org/v1?redirect",
        "https://api.example.org/{a,b}",
    ] {
        c["base_url"] = url.into();
        assert_eq!(lab.call("save_provider", &c)["error"], "invalid_provider");
    }
    let mut local = config("local", "http://127.0.0.1:12345/v1");
    local["key"] = KEY.into();
    assert_eq!(
        lab.call("save_provider", &local)["error"],
        "invalid_provider"
    );
    local.as_object_mut().unwrap().remove("key");
    local["base_url"] = "http://127.0.0.1.example.org:12345/v1".into();
    assert_eq!(
        lab.call("save_provider", &local)["error"],
        "invalid_provider"
    );
}

fn request(peer: &TcpListener) -> TcpStream {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut stream = loop {
        if let Ok((stream, _)) = peer.accept() {
            break stream;
        }
        assert!(Instant::now() < deadline, "no provider request");
        std::thread::sleep(Duration::from_millis(10));
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut reader = BufReader::new(&stream);
    let mut len = None;
    for line in reader.by_ref().lines() {
        let line = line.unwrap().to_lowercase();
        if line.is_empty() {
            break;
        }
        assert!(!line.contains("authorization") && !line.contains("x-api-key"));
        if line.starts_with("post ") {
            assert_eq!(line, "post /v1/chat/completions http/1.1");
        }
        if let Some(n) = line.strip_prefix("content-length: ") {
            len = Some(n.parse::<usize>().unwrap());
        }
    }
    let mut body = vec![0; len.unwrap()];
    reader.read_exact(&mut body).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&body).unwrap(),
        json!({"model":"lab/two:1","messages":[{"role":"user","content":"hello\n\"test\""}],
            "stream":true,"stream_options":{"include_usage":true},"max_tokens":64})
    );
    stream
        .write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
        )
        .unwrap();
    stream
}

#[test]
fn loopback_stream_is_incremental_and_charged_once_even_with_local_only() {
    let lab = Lab::new("stream");
    fs::write(lab.0.join("local-only"), []).unwrap();
    let peer = TcpListener::bind("127.0.0.1:0").unwrap();
    peer.set_nonblocking(true).unwrap();
    let url = format!("http://{}/v1", peer.local_addr().unwrap());
    let c = config("local", &url);
    assert_eq!(lab.call("save_provider", &c)["ok"]["has_key"], false);
    let data = json!({"tier":"t2","class":"public","text":"hello\n\"test\"",
        "destination":{"kind":"local","base_url":url,"model":"lab/two:1"}});
    let mut forged = data.clone();
    forged["input_tokens"] = 1.into();
    assert_eq!(lab.call("chat", &forged)["error"], "invalid_prompt");
    let mut child = lab.start("chat", &data);
    let mut stream = request(&peer);
    let chunk = json!({"choices":[{"index":0,"delta":{"content":"Привет"}}]});
    for bytes in format!("data: {chunk}\r\n\r\n").as_bytes().chunks(3) {
        stream.write_all(bytes).unwrap();
    }
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let mut next = || serde_json::from_str::<Value>(&lines.next().unwrap().unwrap()).unwrap();
    assert_eq!(next(), json!({"delta":"Привет"}));
    let stop = json!({"choices":[{"index":0,"delta":{"content":"!"},"finish_reason":"stop"}]});
    let counts = json!({"choices":[],"usage":{
        "prompt_tokens":8,"completion_tokens":2,"total_tokens":10}});
    let end = format!("data: {stop}\n\ndata: {counts}\n\ndata: [DONE]\n\n");
    stream.write_all(end.as_bytes()).unwrap();
    drop(stream);
    assert_eq!(next(), json!({"delta":"!"}));
    assert_eq!(next(), json!({"ok":{"tokens":10,"input_tokens":8}}));
    assert!(child.wait().unwrap().success());
    assert_eq!(lab.usage(), json!({"used":10,"limit":100000}));
    let mut child = lab.start("chat", &data);
    let mut stream = request(&peer);
    stream.write_all(b"data: [DONE]\n\n").unwrap();
    drop(stream);
    assert!(!child.wait().unwrap().success());
    assert!(lab.usage()["used"].as_u64().unwrap() > 10);
    assert_eq!(lab.call("chat", &data)["error"], "budget_exhausted");
    assert!(peer.accept().is_err());
}
