use jarvis::secret_store::SecretStore;
use jarvis::storage::SqliteStore;
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

struct Lab {
    root: PathBuf,
    peer: TcpListener,
    config: Value,
}

impl Drop for Lab {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

impl Lab {
    fn new(name: &str, limit: u64) -> Self {
        let root = std::env::temp_dir().join(format!("r18-{name}-{}", std::process::id()));
        SqliteStore::create(&root)
            .unwrap()
            .initialize_tool_budget(1)
            .unwrap();
        let peer = TcpListener::bind("127.0.0.1:0").unwrap();
        peer.set_nonblocking(true).unwrap();
        let url = format!("http://{}/v1", peer.local_addr().unwrap());
        let config = json!({"kind":"local","base_url":url,"limit":limit,"max_output":64,
            "allow_public":true,"models":{"t1":"one","t2":"two","t3":"three"}});
        let lab = Self { root, peer, config };
        assert_eq!(
            lab.call("save_provider", &lab.config)["ok"]["has_key"],
            false
        );
        lab
    }

    fn turn(&self, tier: &str, text: &str, max: u32) -> Value {
        json!({"tier":tier,"class":"public","text":text,"max_output":max,
            "destination":{"kind":self.config["kind"],"base_url":self.config["base_url"],
                "model":self.config["models"][tier]}})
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

fn finish(child: Child) -> Value {
    finish_within(child, Duration::from_secs(5))
}

fn finish_within(mut child: Child, timeout: Duration) -> Value {
    let deadline = Instant::now() + timeout;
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

fn reply(mut peer: TcpStream, delta: Value, reason: &str, usage: Option<(u64, u64)>) {
    let frame = json!({"choices":[{"index":0,"delta":delta,"finish_reason":reason}]});
    let mut body = format!("HTTP/1.1 200 OK\r\nConnection: close\r\n\r\ndata: {frame}\n\n");
    if let Some((input, output)) = usage {
        let meter = json!({"choices":[],"usage":{"prompt_tokens":input,
            "completion_tokens":output,"total_tokens":input+output}});
        body.push_str(&format!("data: {meter}\n\n"));
    }
    body.push_str("data: [DONE]\n\n");
    peer.write_all(body.as_bytes()).unwrap();
}

#[test]
#[ignore = "requires the isolated Ollama Actions service"]
fn pinned_team() {
    let mut lab = Lab::new("ollama", 100000);
    lab.config["base_url"] = "http://127.0.0.1:11434/v1".into();
    lab.config["max_output"] = 256.into();
    let model = "jarvis-smoke:latest";
    lab.config["models"] = json!({"t1":model,"t2":model,"t3":model});
    assert_eq!(
        lab.call("save_provider", &lab.config)["ok"]["kind"],
        "local"
    );
    let first = lab.turn("t1", "Give one reason to use backups in one sentence.", 128);
    let second = lab.turn("t2", "Name one way to test a backup in one sentence.", 128);
    // Give real inference its transport deadline plus process overhead. Fixture peers
    // still have the short timeout used by the concurrency and admission checks.
    let infer =
        |data: Value| finish_within(lab.start("panel.batch", &data), Duration::from_secs(70));
    let batch = infer(json!({"calls":[first,second]}));
    let replies = batch["ok"].as_array().unwrap();
    assert_eq!(replies.len(), 2);
    let mut total = 0;
    let mut summary = String::from("Summarize these public reports in one sentence:");
    for reply in replies {
        let answer = reply["text"].as_str().unwrap();
        assert!(!answer.trim().is_empty());
        summary.push('\n');
        summary.push_str(answer);
        total += reply["tokens"].as_u64().unwrap();
    }
    let join = lab.turn("t3", &summary, 256);
    let result = infer(json!({"calls":[join]}));
    let answer = &result["ok"][0];
    assert!(!answer["text"].as_str().unwrap().trim().is_empty());
    total += answer["tokens"].as_u64().unwrap();
    assert!(lab.pending().is_empty());
    assert_eq!(lab.used(), total);
    println!("R18: two real responses and one synthesis; tokens settled: {total}");
}

#[test]
fn all_charged_at_first_dispatch_and_settled_as_each_finishes() {
    let lab = Lab::new("parallel", 100000);
    let first = lab.turn("t1", "first", 1);
    let mut second = lab.turn("t2", "second", 64);
    second["tools"] =
        json!([{"name":"lookup","description":"find","inputSchema":{"type":"object"}}]);
    let wave = json!({"calls":[first,second]});
    let mut child = lab.start("panel.batch", &wave);
    let a = lab.receive(&mut child);
    let pending = lab.pending();
    assert_eq!(pending.len(), 2);
    // Neither socket is answered until both full requests have crossed the barrier.
    let b = lab.receive(&mut child);
    let [(one, plain), (two, tools)] = if a.1["model"] == "one" {
        [a, b]
    } else {
        [b, a]
    };
    assert_eq!(
        plain["messages"],
        json!([{"role":"user","content":"first"}])
    );
    assert_eq!(plain["max_tokens"], 1);
    assert!(plain.get("tools").is_none());
    assert_eq!(tools["model"], "two");
    assert_eq!(
        tools["messages"],
        json!([{"role":"user","content":"second"}])
    );
    assert_eq!(tools["max_tokens"], 64);
    assert_eq!(tools["tools"][0]["function"]["name"], "lookup");
    assert_eq!(pending[0]["tokens"], plain.to_string().len() + 256 + 1);
    assert_eq!(pending[1]["tokens"], tools.to_string().len() + 256 + 64);
    assert_eq!(lab.call("panel.batch", &wave)["error"], "budget_exhausted");
    assert_eq!(lab.pending(), pending);
    assert!(lab.peer.accept().is_err());
    let proposal = json!({"tool_calls":[{"index":0,"id":"c","type":"function",
        "function":{"name":"lookup","arguments":"{}"}}]});
    reply(two, proposal, "tool_calls", Some((9, 5)));
    let deadline = Instant::now() + Duration::from_secs(5);
    while lab.pending().len() == 2 {
        assert!(
            Instant::now() < deadline,
            "second call waited for the first"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(lab.pending(), pending[..1]);
    reply(one, json!({"content":"A"}), "stop", Some((8, 1)));
    assert_eq!(
        finish(child),
        json!({"ok":[{"text":"A","tokens":9,"input_tokens":8},
            {"text":"","tokens":14,"input_tokens":9,
                "proposal":{"name":"lookup","arguments":{}}}]})
    );
    assert_eq!(lab.used(), 23);
    assert!(lab.pending().is_empty());
}

#[test]
fn gentle_accounts_only_its_failed_call_and_allows_the_next_wave() {
    let mut lab = Lab::new("gentle", 100000);
    lab.config["gentle"] = true.into();
    let saved = lab.call("save_provider", &lab.config);
    assert_eq!(saved["ok"]["gentle"], true);
    let call = lab.turn("t2", "first", 24);
    let wave = json!({"calls":[call]});
    let mut child = lab.start("panel.batch", &wave);
    let (peer, _) = lab.receive(&mut child);
    let pending = lab.pending();
    let reserve = pending[0]["tokens"].as_u64().unwrap();
    assert_eq!(lab.call("panel.batch", &wave)["error"], "budget_exhausted");
    assert_eq!(lab.pending(), pending);
    drop(peer);
    let failure = finish(child);
    assert_eq!(failure["ok"][0]["error"], "usage_estimated");
    assert_eq!(failure["ok"][0]["estimated"], true);
    assert_eq!(failure["ok"][0]["tokens"], reserve);
    assert!(lab.pending().is_empty());
    assert_eq!(lab.used(), reserve);
    assert!(lab.peer.accept().is_err());
    let mut next = lab.start("panel.batch", &wave);
    let (peer, _) = lab.receive(&mut next);
    reply(peer, json!({"content":"ok"}), "stop", Some((8, 2)));
    assert_eq!(finish(next)["ok"][0]["tokens"], 10);
    assert_eq!(lab.used(), reserve + 10);
    let system = lab.call("ctl.system", &json!({}));
    assert_eq!(
        system["ok"]["estimated"],
        json!({"calls":1,"tokens":reserve})
    );
    let mut missing = lab.start("panel.batch", &wave);
    let (peer, _) = lab.receive(&mut missing);
    reply(peer, json!({"content":"done"}), "stop", None);
    let result = finish(missing);
    let reply = &result["ok"][0];
    assert_eq!(reply["text"], "done");
    assert_eq!(reply["estimated"], true);
    assert_eq!(reply["tokens"], reserve);
    assert!(reply.get("input_tokens").is_none());
    assert_eq!(lab.used(), 2 * reserve + 10);
    assert!(lab.pending().is_empty());
}

#[test]
fn rejected_and_over_limit_results_settle_but_unknown_usage_blocks_replay() {
    let lab = Lab::new("partial", 100000);
    let calls = ["ok", "excess", "cut", "lost"].map(|text| lab.turn("t1", text, 2));
    let data = json!({"calls":calls});
    let mut child = lab.start("panel.batch", &data);
    let peers: Vec<_> = (0..4).map(|_| lab.receive(&mut child)).collect();
    let pending = lab.pending();
    assert_eq!(pending.len(), 4);
    for (peer, request) in peers {
        let text = &request["messages"][0]["content"];
        let (reason, usage) = match text.as_str().unwrap() {
            "ok" => ("stop", Some((8, 2))),
            "excess" => ("stop", Some((8, 60))),
            "cut" => ("length", Some((8, 2))),
            "lost" => ("stop", None),
            _ => panic!(),
        };
        reply(peer, json!({"content":text}), reason, usage);
    }
    assert_eq!(
        finish(child),
        json!({"ok":[{"text":"ok","tokens":10,"input_tokens":8},{"error":"budget_exhausted"},
            {"error":"provider_failed"},{"error":"provider_failed"}]})
    );
    assert_eq!(lab.pending(), pending[3..]);
    assert_eq!(
        lab.used(),
        10 + 68 + 10 + pending[3]["tokens"].as_u64().unwrap()
    );
    assert_eq!(lab.call("panel.batch", &data)["error"], "budget_exhausted");
    let mut chat = calls[0].clone();
    chat.as_object_mut().unwrap().remove("max_output");
    assert_eq!(lab.call("chat", &chat)["error"], "budget_exhausted");
    assert_eq!(lab.call("panel.charge", &json!({})), json!({"ok":false}));
    assert!(lab.peer.accept().is_err());
    let reserved = pending[3]["tokens"].as_u64().unwrap();
    SqliteStore::open(&lab.root)
        .unwrap()
        .reconcile_inference(
            pending[3]["id"].as_i64().unwrap(),
            reserved,
            reserved,
            "loopback receipt",
        )
        .unwrap();
    assert_eq!(lab.used(), 10 + 68 + 10 + reserved);
    assert_eq!(lab.call("panel.charge", &json!({})), json!({"ok":true}));
}

#[test]
fn reject_entire_wave_before_dispatch_or_charge() {
    let lab = Lab::new("invalid", 100000);
    let valid = lab.turn("t1", "ok", 8);
    let mut missing = valid.clone();
    missing.as_object_mut().unwrap().remove("max_output");
    for data in [
        json!({"calls":[]}),
        json!({"calls":[valid,valid,valid,valid,valid]}),
        json!({"calls":[valid],"other":1}),
        json!({"calls":[valid,missing]}),
        json!({"calls":[valid,null]}),
    ] {
        assert!(lab.call("panel.batch", &data)["error"].is_string());
    }
    let tool = json!({"name":"x","description":"test","inputSchema":{"type":"object"}});
    for (field, value) in [
        ("tier", json!("t0")),
        ("class", json!("private")),
        ("destination", json!(lab.turn("t2", "ok", 8)["destination"])),
        ("text", json!(" ")),
        ("history", json!([])),
        ("tools", json!([tool, tool])),
        ("tools", Value::Null),
        ("input_tokens", json!(1)),
        ("max_output", json!(0)),
        ("max_output", json!(65)),
        ("max_output", json!(1.5)),
        ("max_output", json!(true)),
    ] {
        let mut bad = valid.clone();
        bad[field] = value;
        let data = json!({"calls":[valid,bad]});
        assert!(lab.call("panel.batch", &data)["error"].is_string());
    }
    assert!(lab.call("chat", &valid)["error"].is_string());
    assert_eq!(lab.used(), 0);
    assert!(lab.pending().is_empty());
    assert!(lab.peer.accept().is_err());
}

#[test]
fn core_limit_supersedes_stale_panel_settings_without_resetting_usage() {
    let lab = Lab::new("core-limit", 1_024_000);
    let mut db = SqliteStore::open(&lab.root).unwrap();
    let id = db.reserve_tokens(512_000, 100).unwrap().unwrap();
    db.settle_tokens(id, 100).unwrap();
    assert_eq!(lab.call("provider", &json!({}))["ok"]["limit"], 512_000);
    let wave = json!({"calls":[lab.turn("t2", "ok", 64)]});
    let mut child = lab.start("panel.batch", &wave);
    let (peer, _) = lab.receive(&mut child);
    reply(peer, json!({"content":"ok"}), "stop", Some((8, 2)));
    assert_eq!(finish(child)["ok"][0]["tokens"], 10);
    db.update_budget("inference", 512_000, 110).unwrap();
    let saved = lab.call("save_provider", &lab.config);
    assert_eq!(saved["ok"]["limit"], 110);
    assert_eq!(lab.call("provider", &json!({})), saved);
    assert_eq!(lab.call("panel.batch", &wave)["error"], "budget_exhausted");
    assert!(lab.peer.accept().is_err());
    assert_eq!(lab.used(), 110);
    assert!(lab.pending().is_empty());
}

#[test]
fn budget_must_cover_the_sum_including_prior_usage() {
    let lab = Lab::new("sum", 1000);
    let mut db = SqliteStore::open(&lab.root).unwrap();
    let id = db.reserve_tokens(1000, 300).unwrap().unwrap();
    db.settle_tokens(id, 300).unwrap();
    let turn = lab.turn("t1", "ok", 8);
    let data = json!({"calls":[turn,turn]});
    assert_eq!(lab.call("panel.batch", &data)["error"], "budget_exhausted");
    assert_eq!(lab.used(), 300);
    assert!(lab.pending().is_empty());
    assert!(lab.peer.accept().is_err());
    let mut child = lab.start("panel.batch", &json!({"calls":[turn]}));
    let (peer, _) = lab.receive(&mut child);
    reply(peer, json!({"content":"ok"}), "stop", Some((8, 2)));
    assert_eq!(
        finish(child),
        json!({"ok":[{"text":"ok","tokens":10,"input_tokens":8}]})
    );
    assert_eq!(lab.used(), 310);
}

#[test]
fn blocked_or_missing_bound_key_never_admits_cloud_requests() {
    let mut lab = Lab::new("policy", 100000);
    let path = lab.root.join("secrets");
    SecretStore::create(&path).unwrap();
    lab.config["kind"] = "openai".into();
    lab.config["base_url"] = "https://api.example.org/v1".into();
    lab.config["key"] = "test-only-auth-sentinel".into();
    assert_eq!(
        lab.call("save_provider", &lab.config)["ok"]["has_key"],
        true
    );
    let data = json!({"calls":[lab.turn("t1", "x", 16)]});
    assert_eq!(lab.call("panel.batch", &data)["error"], "local_only");
    fs::remove_dir_all(path).unwrap();
    fs::File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(lab.root.join("panel-public"))
        .unwrap();
    assert_eq!(lab.call("panel.batch", &data)["error"], "invalid_provider");
    assert_eq!(lab.used(), 0);
    assert!(lab.pending().is_empty());
}
