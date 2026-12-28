use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{DataClass, ToolRequest};
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
    path::PathBuf,
    process::{Command, Output, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Fixture {
    root: PathBuf,
    db: rusqlite::Connection,
    listener: TcpListener,
    owner: Value,
    config: Value,
    request: ToolRequest,
}

impl Fixture {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!("r09-context-{label}-{}", std::process::id()));
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut store = SqliteStore::create(&root).unwrap();
        store
            .create_task(
                &Task {
                    id: "main".into(),
                    version: 1,
                    title: "private-title".into(),
                },
                "private-event",
                &["private-evidence".into()],
            )
            .unwrap();
        let request = ToolRequest {
            tool: "read".into(),
            action: "read".into(),
            resource: "mock/item".into(),
            data_class: DataClass::Public,
            arguments: json!({"text":""}),
        };
        let expires = SystemTime::now() + Duration::from_secs(300);
        store.initialize_tool_budget(8).unwrap();
        let ids = (1..=7).map(|i| format!("permit-{i}")).collect::<Vec<_>>();
        for id in ids
            .iter()
            .map(String::as_str)
            .chain(["verify-only", "spare"])
        {
            store
                .issue_tool_approval(id, "main", 1, &request, expires)
                .unwrap();
        }
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        db.execute(
            "INSERT INTO mock_state VALUES ('mock/item','ready','public')",
            [],
        )
        .unwrap();
        let owner = json!({
            "store":root,"task":"main","revision":1,"mode":"model_observe","max_steps":8,
            "resource":"mock/item","context":"Track FLAG42; read only.","data_class":"public",
            "approval":ids[0],"additional_approvals":ids[1..],"read_approval":"verify-only",
            "expected":"","permitted_text":"","expires_unix":expires.duration_since(UNIX_EPOCH).unwrap().as_secs(),
            "checkpoint_after_reads":[5],"tool_query":"nohitxyz"
        });
        let config = json!({
            "models":[{"name":"local-a","tier":"t1","capabilities":["text"],"allowed_data":["public","internal"],
                "trusted_local":true,"trusted_no_truncation":true,"port":listener.local_addr().unwrap().port(),
                "context":{"window_tokens":8192,"template_tokens":64}}],
            "limits":{"max_tokens":128,"timeout_seconds":5},
            "budget":{"workspace":root,"limit_tokens":50000,"max_input_tokens":32768}
        });
        fs::write(root.join("old"), config.to_string()).unwrap();
        fs::write(root.join("owner"), owner.to_string()).unwrap();
        Self {
            root,
            db,
            listener,
            owner,
            config,
            request,
        }
    }

    fn run(&self, args: &[&str], input: &[u8]) -> Output {
        let mut child = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .current_dir(&self.root)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        child.wait_with_output().unwrap()
    }

    fn serve(&self, decisions: Vec<Value>) -> std::thread::JoinHandle<Vec<Value>> {
        self.serve_with(decisions, |_, _| {})
    }

    fn serve_with(
        &self,
        decisions: Vec<Value>,
        after_read: impl Fn(&rusqlite::Connection, i64) + Send + 'static,
    ) -> std::thread::JoinHandle<Vec<Value>> {
        let listener = self.listener.try_clone().unwrap();
        let path = self.root.join("jarvis.sqlite3");
        std::thread::spawn(move || {
            let mut requests = Vec::new();
            for decision in decisions {
                let until = Instant::now() + Duration::from_secs(15);
                let mut stream = loop {
                    if let Ok((stream, _)) = listener.accept() {
                        break stream;
                    }
                    assert!(Instant::now() < until, "missing call {}", requests.len());
                    std::thread::sleep(Duration::from_millis(5));
                };
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut reader = BufReader::new(&stream);
                let mut headers = String::new();
                while !headers.ends_with("\r\n\r\n") {
                    assert_ne!(reader.read_line(&mut headers).unwrap(), 0);
                }
                let length: usize = headers
                    .to_ascii_lowercase()
                    .lines()
                    .find_map(|s| s.strip_prefix("content-length:")?.trim().parse().ok())
                    .unwrap();
                let mut data = vec![0; length];
                reader.read_exact(&mut data).unwrap();
                let body: Value = serde_json::from_slice(&data).unwrap();
                let prompt: Value = serde_json::from_str(body["prompt"].as_str().unwrap()).unwrap();
                assert!(!prompt.to_string().contains("private-"));
                if let Some(ids) = prompt["context"]["outcomes"]
                    .as_array()
                    .filter(|v| !v.is_empty())
                {
                    let db = rusqlite::Connection::open(&path).unwrap();
                    let raw: String = db.query_row(
                        "SELECT value FROM mock_observation_checkpoint WHERE consumed=1 AND authorized=0",
                        [], |r| r.get(0),
                    ).unwrap();
                    let history: Value = serde_json::from_str(&raw).unwrap();
                    assert_eq!(history["outcomes"], json!(ids));
                    assert!(history["values"][0]
                        .as_str()
                        .unwrap()
                        .ends_with("FLAG42 first"));
                }
                requests.push(body);
                if decision["kind"] == "tool" && decision["request"]["tool"] == "read" {
                    let db = rusqlite::Connection::open(&path).unwrap();
                    let step: i64 = db
                        .query_row("SELECT steps FROM agent_runtime", [], |r| r.get(0))
                        .unwrap();
                    let value = match step {
                        1 => format!("{}FLAG42 first", "\"".repeat(2500)),
                        7 => "ready".into(),
                        _ => format!("observation-{step}-{}", "y".repeat(2020)),
                    };
                    db.execute("UPDATE mock_state SET value=?1", [value])
                        .unwrap();
                    after_read(&db, step);
                }
                let data = json!({"response":decision.to_string(),"done":true,"done_reason":"stop",
                    "prompt_eval_count":20,"eval_count":10});
                write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{data}\n"
                )
                .unwrap();
            }
            requests
        })
    }

    fn scalar(&self, sql: &str) -> i64 {
        self.db.query_row(sql, [], |r| r.get(0)).unwrap()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

#[test]
fn long_read_history_survives_compactions_owner_switch_and_restart() {
    let f = Fixture::new("switch");
    let privacy = |op, input: &Value| {
        fs::write(f.root.join("diagnostic"), input.to_string()).unwrap();
        let output = f.run(&["privacy", op, ".", "diagnostic"], b"");
        assert!(output.status.success(), "{output:?}");
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let request = json!({"task":"main","revision":1,"session":"owner","child":"analysis",
        "observations":[{"host":"private-node.internal","evidence":"obs-3","port":5432,
        "error":"refused","class":"internal"}]});
    let preview = privacy("preview", &request);
    let run = |config| f.run(&["agent", "--owner", "owner", "--config", config], b"");
    let switch = |input: &[u8]| {
        f.run(
            &[
                "side", "switch", "--owner", "owner", "--config", "old", "--to", "new",
            ],
            input,
        )
    };
    let read = json!({"kind":"tool","request":f.request});
    let choice = json!({"kind":"claim","value":"read"});
    fs::write(f.root.join("question"), "previous-side-input").unwrap();
    let question = f.serve(vec![json!({"kind":"claim","value":"previous-side-reply"})]);
    let output = f.run(
        &[
            "side", "ask", "--owner", "owner", "--config", "old", "--input", "question",
        ],
        b"",
    );
    assert!(output.status.success(), "{output:?}");
    question.join().unwrap();
    let mut replies = vec![choice.clone(), choice];
    replies.extend(vec![read.clone(); 5]);
    let server = f.serve(replies);
    let paused = run("old");
    assert!(paused.status.success(), "{paused:?}");
    assert!(String::from_utf8_lossy(&paused.stdout).contains("awaiting_resume"));
    let mut calls = server.join().unwrap();
    assert_eq!(f.scalar("SELECT steps FROM agent_runtime"), 5);
    assert_eq!(f.scalar("SELECT pending FROM agent_runtime"), 1);
    let paused: Value = serde_json::from_slice(&paused.stdout).unwrap();
    assert_eq!(paused["outcomes"].as_array().unwrap().len(), 5);
    let status = f.run(&["side", "status", "--owner", "owner"], b"");
    assert!(status.status.success(), "{status:?}");
    let progress: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(
        progress,
        json!({"revision":1,"steps":5,"terminal":false,"pending":true})
    );
    let retrieve = |id: &str, offset: &str| {
        f.run(
            &[
                "side",
                "original",
                "--owner",
                "owner",
                "--config",
                "old",
                "--outcome",
                id,
                "--offset",
                offset,
            ],
            b"",
        )
    };
    let first = f
        .scalar("SELECT min(id) FROM events WHERE event LIKE '%tool_execution_outcome%'")
        .to_string();
    assert!(!retrieve("1", "0").status.success());
    assert!(!retrieve(&first, "3000").status.success());
    let page = retrieve(&first, "2500");
    assert!(page.status.success(), "{page:?}");
    let page: Value = serde_json::from_slice(&page.stdout).unwrap();
    assert_eq!(page["text"], "FLAG42 first");
    assert_eq!(page["untrusted"], true);
    assert_eq!(page["offset_bytes"], 2500);
    assert!(page["next_offset_bytes"].is_null());
    let head: Value = serde_json::from_slice(&retrieve(&first, "0").stdout).unwrap();
    assert_eq!(head["next_offset_bytes"], 256);
    assert_eq!(head["text"], "\"".repeat(256));
    fs::write(f.root.join("question"), "side-canary").unwrap();
    let blocked = f.run(
        &[
            "side", "ask", "--owner", "owner", "--config", "old", "--input", "question",
        ],
        b"",
    );
    assert!(String::from_utf8_lossy(&blocked.stderr).contains("foreground_pending"));
    let mut next = f.config.clone();
    next["models"][0]["name"] = json!("local-b");
    next["models"][0]["context"]["window_tokens"] = json!(32768);
    let save = |config: &Value| fs::write(f.root.join("new"), config.to_string()).unwrap();
    let mut bad = next.clone();
    bad["models"][0]["trusted_local"] = json!(false);
    save(&bad);
    assert!(!switch(b"approve\n").status.success());
    bad = next.clone();
    bad["budget"]["limit_tokens"] = json!(60000);
    save(&bad);
    assert!(!switch(b"approve\n").status.success());
    bad = next.clone();
    bad["models"][0]["context"]["window_tokens"] = json!(512);
    save(&bad);
    assert!(!switch(b"approve\n").status.success());
    bad = next.clone();
    bad["models"][0]["roles"] = json!(["conversation"]);
    save(&bad);
    assert!(!switch(b"approve\n").status.success());
    bad = next.clone();
    bad["budget"]["max_input_tokens"] = json!(1);
    save(&bad);
    assert!(!switch(b"approve\n").status.success());
    save(&next);
    let original: String =
        f.db.query_row("SELECT value FROM mock_observation_checkpoint", [], |r| {
            r.get(0)
        })
        .unwrap();
    f.db.execute("UPDATE mock_observation_checkpoint SET value='{}'", [])
        .unwrap();
    assert!(!switch(b"approve\n").status.success());
    f.db.execute(
        "UPDATE mock_observation_checkpoint SET value=?1",
        [original],
    )
    .unwrap();
    f.db.execute("UPDATE evidence SET reference='changed'", [])
        .unwrap();
    assert!(!switch(b"approve\n").status.success());
    f.db.execute("UPDATE evidence SET reference='private-evidence'", [])
        .unwrap();
    f.db.execute("UPDATE agent_runtime SET max_steps=9", [])
        .unwrap();
    assert!(!switch(b"approve\n").status.success());
    f.db.execute("UPDATE agent_runtime SET max_steps=8", [])
        .unwrap();
    f.db.execute_batch("INSERT INTO tasks VALUES ('other',1,'conflict');
        INSERT INTO task_queue(task_id,state,resource,revision) VALUES ('other','queued','mock/item',1);").unwrap();
    assert!(!switch(b"approve\n").status.success());
    f.db.execute("DELETE FROM task_queue WHERE task_id='other'", [])
        .unwrap();
    f.db.execute("UPDATE events SET event=replace(event,'succeeded','failed') WHERE event LIKE '%tool_execution_outcome%'", []).unwrap();
    assert!(!switch(b"approve\n").status.success());
    f.db.execute("UPDATE events SET event=replace(event,'failed','succeeded') WHERE event LIKE '%tool_execution_outcome%'", []).unwrap();
    assert!(!run("new").status.success());
    assert!(!switch(b"deny\n").status.success());
    let mut changed = f.owner.clone();
    changed["context"] = json!("replace objective");
    fs::write(f.root.join("owner"), changed.to_string()).unwrap();
    assert!(!switch(b"approve\n").status.success());
    fs::write(f.root.join("owner"), f.owner.to_string()).unwrap();
    f.db.execute("INSERT INTO tool_executions VALUES ('spare',1)", [])
        .unwrap();
    assert!(!switch(b"approve\n").status.success());
    f.db.execute("DELETE FROM tool_executions WHERE approval_id='spare'", [])
        .unwrap();
    f.db.execute(
        "UPDATE tool_approvals SET consumed=1 WHERE id='verify-only'",
        [],
    )
    .unwrap();
    assert!(!switch(b"approve\n").status.success());
    f.db.execute(
        "UPDATE tool_approvals SET consumed=0 WHERE id='verify-only'",
        [],
    )
    .unwrap();
    f.db.execute("UPDATE mock_state SET data_class='sensitive'", [])
        .unwrap();
    assert!(!retrieve(&first, "0").status.success());
    assert!(!switch(b"approve\n").status.success());
    f.db.execute("UPDATE mock_state SET data_class='public'", [])
        .unwrap();
    assert_eq!(
        f.scalar("SELECT authorized FROM mock_observation_checkpoint"),
        0
    );
    let approved = switch(b"approve\n");
    assert!(approved.status.success(), "{approved:?}");
    let details = String::from_utf8_lossy(&approved.stdout);
    assert!(details.contains("local-a") && details.contains("local-b"));
    let reply = json!({"task":"main","revision":1,"session":"owner","child":"analysis",
        "host":preview["observations"][0]["host"],"action":"check_listener","request":preview["request"]});
    let resolved = privacy("resolve", &reply);
    assert_eq!(resolved["evidence"], "obs-3");
    assert_eq!(resolved["executed"], false);
    assert!(!retrieve(&first, "0").status.success());
    f.db.execute(
        "INSERT INTO inference_budget(tokens,pending,task_id,revision) VALUES(1,1,'main',1)",
        [],
    )
    .unwrap();
    assert!(!run("new").status.success());
    f.db.execute("UPDATE inference_budget SET pending=0 WHERE tokens=1", [])
        .unwrap();
    assert!(!run("new").status.success());
    f.db.execute("DELETE FROM inference_budget WHERE tokens=1", [])
        .unwrap();
    assert!(!run("old").status.success());
    assert_eq!(f.scalar("SELECT used FROM tool_budget"), 5);
    assert_eq!(
        f.scalar("SELECT count(*) FROM inference_budget WHERE task_id='main'"),
        7
    );
    f.db.execute(
        "UPDATE tool_approvals SET consumed=1 WHERE id='permit-6'",
        [],
    )
    .unwrap();
    assert!(!run("new").status.success());
    f.db.execute(
        "UPDATE tool_approvals SET consumed=0 WHERE id='permit-6'",
        [],
    )
    .unwrap();
    f.db.execute(
        "UPDATE tool_approvals SET request='{}' WHERE id='verify-only'",
        [],
    )
    .unwrap();
    assert!(!run("new").status.success());
    f.db.execute("UPDATE tool_approvals SET request=(SELECT request FROM tool_approvals WHERE id='spare') WHERE id='verify-only'", []).unwrap();
    assert!(f.listener.accept().is_err());
    let server = f.serve(vec![
        read.clone(),
        read,
        json!({"kind":"claim","value":"ready"}),
    ]);
    let result = run("new");
    assert!(result.status.success(), "{result:?}");
    calls.extend(server.join().unwrap());
    let outcomes: String = f.db.query_row(
        "SELECT json_group_array(id) FROM (SELECT id FROM events WHERE event LIKE '%tool_execution_outcome%' ORDER BY id)",
        [], |r| r.get(0)).unwrap();
    let ids: Vec<i64> = serde_json::from_str(&outcomes).unwrap();
    assert_eq!(ids.len(), 8);
    for (step, body) in calls.iter().skip(2).enumerate() {
        assert_eq!(body["model"], if step < 5 { "local-a" } else { "local-b" });
        let text = body["prompt"].as_str().unwrap();
        assert!(!text.contains("permit-") && !text.contains("verify-only"));
        let window = if step < 5 { 8192 } else { 32768 };
        assert_eq!(body["options"]["num_ctx"], window);
        assert!(text.len() + body["format"].to_string().len() + 64 + 128 <= window);
        assert!(!text.contains("side-canary") && !text.contains("previous-side-"));
        let prompt: Value = serde_json::from_str(text).unwrap();
        assert_eq!(prompt["objective"], f.owner["context"]);
        assert_eq!(prompt["context"]["outcomes"], json!(ids[..step]));
        assert_eq!(prompt["context"]["revision"], 1);
        assert_eq!(prompt["context"]["tool"]["id"], "core.read");
        if step >= 3 {
            assert_eq!(prompt["observation_views"].as_array().unwrap().len(), 1);
            assert!(prompt["retrieved_untrusted"]["text"]
                .as_str()
                .unwrap()
                .contains("FLAG42 first"));
            assert_eq!(prompt["retrieved_untrusted"]["outcome"], ids[0]);
        }
    }
    assert_eq!(f.scalar("SELECT used FROM tool_budget"), 8);
    assert_eq!(f.scalar("SELECT count(*) FROM events WHERE json_extract(CASE WHEN json_valid(event) THEN event END,'$.model_switch')=1"), 1);
    assert_eq!(
        f.scalar("SELECT consumed FROM tool_approvals WHERE id='verify-only'"),
        1
    );
    assert_eq!(
        f.scalar("SELECT consumed FROM tool_approvals WHERE id='spare'"),
        0
    );
    assert_eq!(
        f.scalar("SELECT sum(tokens) FROM inference_budget WHERE pending=0 AND task_id='main'"),
        300
    );
    assert_eq!(
        f.scalar("SELECT sum(tokens) FROM inference_budget WHERE pending=0"),
        330
    );
    assert_eq!(
        f.scalar("SELECT terminal FROM agent_runtime WHERE pending=0 AND steps=8"),
        1
    );
    assert_eq!(
        f.scalar("SELECT length(value) FROM mock_observation_checkpoint WHERE consumed=1"),
        0
    );
    assert_eq!(
        f.scalar("SELECT count(*) FROM events WHERE event LIKE '%FLAG42%'"),
        0
    );
    let report = f.run(&["context", "inspect", "."], b"");
    assert!(report.status.success(), "{report:?}");
    let report: Value = serde_json::from_slice(&report.stdout).unwrap();
    assert!(!report.to_string().contains("FLAG42"));
    let compacted = report["samples"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["compacted"] == true)
        .collect::<Vec<_>>();
    for window in [8192, 32768] {
        assert!(
            compacted
                .iter()
                .filter(|s| s["window_tokens"] == window)
                .count()
                >= 2
        );
    }
    assert!(!run("new").status.success());
}

#[test]
fn center_question_is_isolated_and_cannot_dispatch_a_tool() {
    use std::os::unix::fs::PermissionsExt;
    let mut f = Fixture::new("center");
    f.owner["checkpoint_after_reads"] = json!([]);
    fs::write(f.root.join("owner"), f.owner.to_string()).unwrap();
    let worker = json!({"store":f.root, "owners":[{"owner":f.root.join("owner"), "config":f.root.join("models.json")}]});
    fs::write(f.root.join("worker.json"), worker.to_string()).unwrap();
    fs::rename(f.root.join("old"), f.root.join("models.json")).unwrap();
    for file in ["worker.json", "models.json", "owner"] {
        fs::set_permissions(f.root.join(file), fs::Permissions::from_mode(0o600)).unwrap();
    }
    let server = f.serve(vec![
        json!({"kind":"claim","value":"answer\u{1b}[3m"}),
        json!({"kind":"tool","request":{"tool":"write","action":"write","resource":"mock/item","data_class":"public","arguments":{"text":"new"}}}),
    ]);
    let out = f.run(&["center", "."], b"1\n?\nside-one\n1\n?\nside-two\nc\nq\n");
    let shown = String::from_utf8(out.stdout).unwrap();
    assert!(out.status.success() && shown.contains("answer"), "{shown}");
    assert!(!shown.contains('\x1b') && !shown.contains("private-event"));
    assert!(shown.contains("usage_source"), "{shown}");
    assert!(shown.contains("output_reserve"), "{shown}");
    let calls = server.join().unwrap();
    for (i, body) in calls.iter().enumerate() {
        let prompt = body["prompt"].as_str().unwrap();
        assert_eq!(prompt.contains("side-one"), i == 0);
        assert_eq!(prompt.contains("side-two"), i == 1);
        assert!(!prompt.contains("FLAG42") && !prompt.contains("private-"));
    }
    assert_eq!(f.scalar("SELECT count(*) FROM tool_executions"), 0);
    assert_eq!(f.scalar("SELECT count(*) FROM agent_runtime"), 0);
}

#[test]
fn side_questions_have_no_tools_history_or_main_authority() {
    let f = Fixture::new("side");
    let ask = || {
        f.run(
            &[
                "side", "ask", "--owner", "owner", "--config", "old", "--input", "question",
            ],
            b"",
        )
    };
    fs::write(f.root.join("question"), "first-canary").unwrap();
    let mut remote = f.config.clone();
    remote["models"][0]["trusted_local"] = json!(false);
    fs::write(f.root.join("old"), remote.to_string()).unwrap();
    assert!(!ask().status.success());
    remote = f.config.clone();
    remote["models"][0]["allowed_data"] = json!(["public"]);
    fs::write(f.root.join("old"), remote.to_string()).unwrap();
    assert!(!ask().status.success());
    remote = f.config.clone();
    remote["models"][0]["roles"] = json!(["reviewer"]);
    fs::write(f.root.join("old"), remote.to_string()).unwrap();
    assert!(!ask().status.success());
    remote = f.config.clone();
    remote["models"][0]
        .as_object_mut()
        .unwrap()
        .remove("context");
    fs::write(f.root.join("old"), remote.to_string()).unwrap();
    assert!(!ask().status.success());
    remote = f.config.clone();
    remote["budget"]["limit_tokens"] = json!(1);
    fs::write(f.root.join("old"), remote.to_string()).unwrap();
    assert!(!ask().status.success());
    assert_eq!(f.scalar("SELECT count(*) FROM inference_budget"), 0);
    fs::write(f.root.join("old"), f.config.to_string()).unwrap();
    assert!(f.listener.accept().is_err());
    let server = f.serve(vec![
        json!({"kind":"claim","value":"answer\u{1b}[3m"}),
        json!({"kind":"tool","request":{"tool":"write","action":"write","resource":"mock/item","data_class":"public","arguments":{"text":"new"}}}),
    ]);
    let first = ask();
    assert!(first.status.success(), "{first:?}");
    assert!(!first.stdout.contains(&0x1b));
    let result: Value = serde_json::from_slice(&first.stdout).unwrap();
    assert_eq!(result["answer"]["untrusted"], true);
    assert_eq!(result["answer"]["classification"], "internal");
    fs::write(f.root.join("question"), "second-canary").unwrap();
    assert!(!ask().status.success());
    let calls = server.join().unwrap();
    for (i, body) in calls.iter().enumerate() {
        let text = body["prompt"].as_str().unwrap();
        assert_eq!(text.contains("first-canary"), i == 0);
        assert_eq!(text.contains("second-canary"), i == 1);
        for secret in [
            "private-",
            "permit-",
            "verify-only",
            "FLAG42",
            "mock/item",
            "answer",
        ] {
            assert!(!text.contains(secret), "{text}");
        }
        assert_eq!(body["format"]["properties"]["kind"]["const"], "claim");
    }
    assert_eq!(f.scalar("SELECT count(DISTINCT task_id) FROM inference_budget WHERE task_id!='main' AND pending=0"), 2);
    assert_eq!(f.scalar("SELECT sum(tokens) FROM inference_budget"), 60);
    assert_eq!(f.scalar("SELECT count(*) FROM events"), 1);
    assert_eq!(f.scalar("SELECT count(*) FROM agent_runtime"), 0);
    assert_eq!(f.scalar("SELECT used FROM tool_budget"), 0);
    assert_eq!(f.scalar("SELECT sum(consumed) FROM tool_approvals"), 0);
    let mut store = SqliteStore::open(&f.root).unwrap();
    store.enqueue_task("main", "mock/item").unwrap();
    store.set_task_policy("main", None, true, 1).unwrap();
    assert!(!ask().status.success());
    assert!(f.listener.accept().is_err());
    assert_eq!(f.scalar("SELECT count(*) FROM inference_budget"), 2);
    let mut invalid = f.owner.clone();
    invalid["revision"] = json!(2);
    fs::write(f.root.join("owner"), invalid.to_string()).unwrap();
    assert!(!f
        .run(&["side", "status", "--owner", "owner"], b"")
        .status
        .success());
}

#[test]
fn same_model_restart_rechecks_displayed_budget_and_consumes_each_pause_once() {
    let f = Fixture::new("resume");
    let mut profile = f.config.clone();
    profile["models"][0]["context"]["prefer_compact"] = json!(true);
    profile["models"][0]["context"]["preferred_input_tokens"] = json!(5000);
    fs::write(f.root.join("old"), profile.to_string()).unwrap();
    let mut owner = f.owner.clone();
    owner["checkpoint_after_reads"] = json!([1, 2]);
    owner["max_steps"] = json!(3);
    owner.as_object_mut().unwrap().remove("tool_query");
    fs::write(f.root.join("owner"), owner.to_string()).unwrap();
    let run = || f.run(&["agent", "--owner", "owner", "--config", "old"], b"");
    let authorize = [
        "agent",
        "authorize-resume",
        "--owner",
        "owner",
        "--config",
        "old",
    ];
    for step in 1..=2 {
        let server = f.serve(vec![json!({"kind":"tool","request":f.request})]);
        let paused = run();
        assert!(paused.status.success(), "{paused:?}");
        server.join().unwrap();
        assert_eq!(f.scalar("SELECT steps FROM agent_runtime"), step);
        assert!(!run().status.success());
        let mut child = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .current_dir(&f.root)
            .args(authorize)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut prompt = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        prompt.read_line(&mut line).unwrap();
        assert!(line.contains("authorize_checkpoint_resume"));
        f.db.execute("UPDATE tool_budget SET call_limit=9", [])
            .unwrap();
        child.stdin.take().unwrap().write_all(b"approve\n").unwrap();
        assert!(!child.wait().unwrap().success());
        assert_eq!(
            f.scalar("SELECT authorized FROM mock_observation_checkpoint"),
            0
        );
        f.db.execute("UPDATE tool_budget SET call_limit=8", [])
            .unwrap();
        assert!(f.run(&authorize, b"approve\n").status.success());
        assert!(!f.run(&authorize, b"approve\n").status.success());
    }
    let value = format!("observation-2-{}", "y".repeat(2020));
    let server = f.serve(vec![json!({"kind":"claim","value":value})]);
    let result = run();
    assert!(result.status.success(), "{result:?}");
    server.join().unwrap();
    assert_eq!(f.scalar("SELECT used FROM tool_budget"), 3);
    assert_eq!(
        f.scalar("SELECT consumed FROM tool_approvals WHERE id='verify-only'"),
        1
    );
    assert_eq!(f.scalar("SELECT count(*) FROM tool_executions"), 3);
    let inspect = f.run(&["context", "inspect", "."], b"");
    let report: Value = serde_json::from_slice(&inspect.stdout).unwrap();
    let last = &report["samples"][0];
    assert_eq!(last["compaction_reason"], "owner");
    assert_eq!(last["preferred_input_tokens"], 5000);
    assert_eq!(last["tool_context"], "claim_only");
    assert!(last["sections_bytes"]["retrieval"].as_u64().unwrap() > 0);
    assert!(!run().status.success());
}

#[test]
fn invalid_pauses_and_mixed_actions_fail_before_admission() {
    let f = Fixture::new("pauses");
    let args = ["agent", "--owner", "owner", "--config", "old"];
    for steps in [json!([0]), json!([8]), json!([2, 1]), json!([1, 1])] {
        let mut owner = f.owner.clone();
        owner["checkpoint_after_reads"] = steps;
        fs::write(f.root.join("owner"), owner.to_string()).unwrap();
        assert_eq!(f.run(&args, b"").stderr, b"{\"error\":\"agent_input\"}\n");
    }
    let mut owner = f.owner.clone();
    owner["write_approval"] = json!("spare");
    fs::write(f.root.join("owner"), owner.to_string()).unwrap();
    assert_eq!(f.run(&args, b"").stderr, b"{\"error\":\"agent_input\"}\n");
    assert!(f.listener.accept().is_err());
    assert_eq!(f.scalar("SELECT count(*) FROM inference_budget"), 0);
    assert_eq!(f.scalar("SELECT count(*) FROM agent_runtime"), 0);
    assert_eq!(f.scalar("SELECT used FROM tool_budget"), 0);
}

#[test]
fn discarded_history_does_not_reappear_on_the_next_read() {
    let f = Fixture::new("discarded");
    let mut owner = f.owner.clone();
    owner["checkpoint_after_reads"] = json!([2]);
    owner.as_object_mut().unwrap().remove("tool_query");
    fs::write(f.root.join("owner"), owner.to_string()).unwrap();
    let read = json!({"kind":"tool","request":f.request});
    let server = f.serve_with(vec![read.clone(), read], |db, step| {
        if step == 2 {
            assert_eq!(
                db.execute("UPDATE mock_observation_checkpoint SET value=''", [])
                    .unwrap(),
                1
            );
        }
    });
    let result = f.run(&["agent", "--owner", "owner", "--config", "old"], b"");
    server.join().unwrap();
    assert!(!result.status.success());
    assert_eq!(
        f.scalar("SELECT count(*) FROM mock_observation_checkpoint WHERE value!=''"),
        0
    );
    assert_eq!(f.scalar("SELECT count(*) FROM inference_budget"), 2);
    assert_eq!(f.scalar("SELECT used FROM tool_budget"), 2);
    assert_eq!(f.scalar("SELECT pending FROM agent_runtime"), 1);
}

#[test]
fn closing_a_paused_task_discards_only_its_observations() {
    let f = Fixture::new("closed");
    let mut next = f.config.clone();
    next["budget"]["limit_tokens"] = json!(32768);
    fs::write(f.root.join("old"), next.to_string()).unwrap();
    let mut owner = f.owner.clone();
    owner["checkpoint_after_reads"] = json!([1]);
    owner.as_object_mut().unwrap().remove("tool_query");
    fs::write(f.root.join("owner"), owner.to_string()).unwrap();
    let server = f.serve(vec![json!({"kind":"tool","request":f.request})]);
    let args = ["agent", "--owner", "owner", "--config", "old"];
    assert!(f.run(&args, b"").status.success());
    server.join().unwrap();
    assert_eq!(
        f.scalar("SELECT count(*) FROM mock_observation_checkpoint WHERE value LIKE '%FLAG42%'"),
        1
    );
    next["models"][0]["name"] = json!("local-b");
    next["models"][0]["context"]["window_tokens"] = json!(32768);
    fs::write(f.root.join("new"), next.to_string()).unwrap();
    let switch = f.run(
        &[
            "side", "switch", "--owner", "owner", "--config", "old", "--to", "new",
        ],
        b"approve\n",
    );
    assert_eq!(switch.stderr, b"{\"error\":\"budget_exceeded\"}\n");
    assert_eq!(
        f.scalar("SELECT authorized FROM mock_observation_checkpoint"),
        0
    );
    let closure = json!({"operation":"agent","store":f.root,"task":"main","revision":1,
        "outcome":"failed","evidence":"owner closed after independent review"});
    fs::write(f.root.join("closure"), closure.to_string()).unwrap();
    let result = f.run(
        &["agent", "reconcile", "--input", "closure"],
        b"reconcile\n",
    );
    assert!(result.status.success(), "{result:?}");
    assert_eq!(
        f.scalar("SELECT count(*) FROM mock_observation_checkpoint WHERE value!=''"),
        0
    );
    assert_eq!(
        f.scalar("SELECT count(*) FROM events WHERE event LIKE '%tool_execution_outcome%'"),
        1
    );
    assert_eq!(f.scalar("SELECT used FROM tool_budget"), 1);
    assert!(!f.run(&args, b"").status.success());
}

#[test]
fn closing_legacy_json_keeps_historical_evidence() {
    use jarvis::storage::ReconciliationOutcome;
    let f = Fixture::new("legacy");
    let mut store = SqliteStore::open(&f.root).unwrap();
    assert!(store
        .fresh_agent_step_with_claim("main", 1, 2, 1, None)
        .unwrap());
    f.db.execute(
        "INSERT INTO mock_observation_checkpoint(task_id,revision,binding,value)
        VALUES ('main',1,zeroblob(32),?1)",
        [r#"{"values":["original"],"outcomes":[1]}"#],
    )
    .unwrap();
    store
        .reconcile_agent_runtime("main", 1, ReconciliationOutcome::Failed, "reviewed")
        .unwrap();
    assert_eq!(f.scalar("SELECT count(*) FROM mock_observation_checkpoint WHERE consumed=0 AND value LIKE '%original%'"), 1);
}

#[test]
fn mandatory_context_too_large_does_not_dispatch_or_reserve_the_next_call() {
    let f = Fixture::new("blocked");
    let mut owner = f.owner.clone();
    owner.as_object_mut().unwrap().remove("tool_query");
    let mut config = f.config.clone();
    config["models"][0]["context"]["window_tokens"] = json!(3072);
    fs::write(f.root.join("owner"), owner.to_string()).unwrap();
    fs::write(f.root.join("old"), config.to_string()).unwrap();
    let server = f.serve(vec![json!({"kind":"tool","request":f.request})]);
    let args = ["agent", "--owner", "owner", "--config", "old"];
    let result = f.run(&args, b"");
    assert!(!result.status.success());
    assert!(
        result
            .stderr
            .ends_with(b"{\"error\":\"budget_exceeded\"}\n"),
        "{result:?}"
    );
    server.join().unwrap();
    assert_eq!(f.scalar("SELECT count(*) FROM inference_budget"), 1);
    assert_eq!(f.scalar("SELECT pending FROM agent_runtime"), 1);
    assert_eq!(f.scalar("SELECT used FROM tool_budget"), 1);
    assert_eq!(
        f.scalar("SELECT consumed FROM tool_approvals WHERE id='verify-only'"),
        0
    );
    assert!(!f.run(&args, b"").status.success());
    assert!(f.listener.accept().is_err());
}

#[test]
fn final_claim_cannot_be_requested_from_a_truncated_prefix() {
    let f = Fixture::new("prefix");
    let mut owner = f.owner.clone();
    owner["max_steps"] = json!(2);
    owner["checkpoint_after_reads"] = json!([1]);
    owner.as_object_mut().unwrap().remove("tool_query");
    fs::write(f.root.join("owner"), owner.to_string()).unwrap();
    let server = f.serve(vec![json!({"kind":"tool","request":f.request})]);
    let args = ["agent", "--owner", "owner", "--config", "old"];
    assert!(f.run(&args, b"").status.success());
    server.join().unwrap();
    let grant = f.run(
        &[
            "agent",
            "authorize-resume",
            "--owner",
            "owner",
            "--config",
            "old",
        ],
        b"approve\n",
    );
    assert!(grant.status.success(), "{grant:?}");
    let result = f.run(&args, b"");
    assert_eq!(
        result.stderr,
        b"{\"error\":\"agent_observation_truncated\"}\n"
    );
    assert_eq!(f.scalar("SELECT count(*) FROM inference_budget"), 1);
    assert_eq!(f.scalar("SELECT used FROM tool_budget"), 1);
    assert!(f.listener.accept().is_err());
}
