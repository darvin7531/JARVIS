use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::ToolRequest;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::process::{Command, Output};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

struct Case {
    root: PathBuf,
    owner: Value,
    plan: Value,
}

impl Drop for Case {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn read(id: &str) -> Value {
    json!({"id":id,"request":{"tool":"read","action":"read","resource":format!("mock/{id}"),
        "data_class":"public","arguments":{"text":""}}})
}

impl Case {
    fn new(name: &str, limit: u64, waves: Value) -> Self {
        let root = std::env::temp_dir().join(format!("workflow-{name}-{}", std::process::id()));
        let mut store = SqliteStore::create(&root).unwrap();
        store.initialize_tool_budget(limit).unwrap();
        store.set_task_capacity(2).unwrap();
        let expires = SystemTime::now() + Duration::from_secs(300);
        let mut children = Vec::new();
        let db = Connection::open(root.join("jarvis.sqlite3")).unwrap();
        for wave in waves.as_array().unwrap() {
            for node in wave.as_array().unwrap() {
                let request = &node["request"];
                children.push(json!({
                    "id":node["id"],"resource":request["resource"],"expected":"ready"
                }));
                db.execute(
                    "INSERT INTO mock_state VALUES (?1,'ready','public')",
                    [request["resource"].as_str().unwrap()],
                )
                .unwrap();
            }
        }
        let owner = json!({"store":root,"id":"demo","expires_unix":expires.duration_since(UNIX_EPOCH).unwrap().as_secs(),
            "max_calls":16,"max_bytes":64,"children":children});
        Self {
            root,
            owner,
            plan: json!({"waves":waves}),
        }
    }

    fn db(&self) -> Connection {
        Connection::open(self.root.join("jarvis.sqlite3")).unwrap()
    }

    fn command(&self, action: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_jarvis"));
        cmd.env_remove("JARVIS_EXECUTOR_UID")
            .env_remove("JARVIS_EXECUTOR_SOCKET")
            .args(["workflow", action]);
        for (flag, data) in [("--owner", &self.owner), ("--plan", &self.plan)] {
            let path = self.root.join(flag);
            fs::write(&path, data.to_string()).unwrap();
            cmd.arg(flag).arg(path);
        }
        cmd
    }

    fn call(&self, action: &str, success: bool) -> Value {
        report(self.command(action).output().unwrap(), success)
    }

    fn approve(&self) {
        let mut store = SqliteStore::open(&self.root).unwrap();
        for wave in self.plan["waves"].as_array().unwrap() {
            for node in wave.as_array().unwrap() {
                let id = format!("wf:demo:{}", node["id"].as_str().unwrap());
                let request = serde_json::from_value(node["request"].clone()).unwrap();
                for attempt in 1..=1 + node["retries"].as_u64().unwrap_or(0) {
                    for phase in ["read", "verify"] {
                        store
                            .issue_tool_approval(
                                &format!("{id}:{attempt}:{phase}"),
                                &id,
                                1,
                                &request,
                                SystemTime::now() + Duration::from_secs(300),
                            )
                            .unwrap();
                    }
                }
            }
        }
    }

    fn prepare(&self) {
        self.call("prepare", true);
        self.approve();
    }

    fn counts(&self) -> (i64, i64, i64, i64) {
        self.db()
            .query_row(
                "SELECT (SELECT used FROM tool_budget), (SELECT sum(consumed) FROM tool_approvals),
                 (SELECT count(*) FROM tool_executions), (SELECT count(*) FROM tool_executions WHERE pending=1)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .unwrap()
    }
}

fn report(out: Output, success: bool) -> Value {
    assert_eq!(out.status.success(), success, "{out:?}");
    serde_json::from_slice(&out.stdout).unwrap_or_else(|_| panic!("missing report: {out:?}"))
}

#[test]
fn partial_join_retries_only_the_failed_check_and_resumes_at_the_next_wave() {
    let mut b = read("b");
    b["retries"] = json!(1);
    let mut c = read("c");
    c["when"] = json!("any_failed");
    let mut d = read("d");
    d["when"] = json!("all_passed");
    let mut case = Case::new("join", 8, json!([[read("a"), b], [c, d]]));
    case.db()
        .execute(
            "UPDATE mock_state SET value='not-ready' WHERE resource='mock/b'",
            [],
        )
        .unwrap();
    case.prepare();
    let mut store = SqliteStore::open(&case.root).unwrap();
    assert!(!store.claim_task("wf:demo:c").unwrap());
    assert!(!store.claim_task("wf:demo:d").unwrap());
    let first = case.call("step", true);
    assert_eq!(first["status"], "paused");
    assert_eq!(first["nodes"]["a"]["status"], "verified");
    assert_eq!(first["nodes"]["b"]["status"], "mismatch");
    assert_eq!(first["nodes"]["b"]["attempts"], 2);
    assert_eq!(case.counts(), (6, 6, 6, 0));
    assert!(!store.claim_task("wf:demo:c").unwrap());
    case.owner["children"][1]["expected"] = json!("not-ready");
    assert!(!case.command("run").output().unwrap().status.success());
    case.owner["children"][1]["expected"] = json!("ready");
    let end = case.call("run", false);
    assert_eq!(end["status"], "partial");
    assert_eq!(end["nodes"]["c"]["status"], "verified");
    assert_eq!(end["nodes"]["d"]["status"], "skipped");
    assert!(!end.to_string().contains("not-ready"));
    assert_eq!(case.call("run", false)["nodes"], end["nodes"]);
    assert_eq!(case.counts(), (8, 8, 8, 0));
    assert!(!case.command("cancel").output().unwrap().status.success());
    assert_eq!(case.call("run", false)["status"], "partial");
    let db = case.db();
    let locks: i64 = db
        .query_row("SELECT count(*) FROM task_resource_locks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(locks, 0);
}

#[test]
fn invalid_late_nodes_cannot_start_a_prefix_or_expand_owner_scope() {
    let mut case = Case::new("invalid", 8, json!([[read("a")], [read("b")]]));
    let plan = case.plan.clone();
    for (field, value) in [
        ("/request/tool", json!("runner_read")),
        ("/request/tool", json!("write")),
        ("/request/resource", json!("mock/a")),
        ("/request/data_class", json!("sensitive")),
        ("/request/arguments/text", json!("hidden")),
        ("/id", json!("a")),
    ] {
        case.plan = plan.clone();
        *case.plan["waves"][1][0].pointer_mut(field).unwrap() = value;
        assert!(!case.command("prepare").output().unwrap().status.success());
    }
    for (key, value) in [("loop", json!(true)), ("retries", json!(1000))] {
        case.plan = plan.clone();
        case.plan["waves"][1][0][key] = value;
        assert!(!case.command("prepare").output().unwrap().status.success());
    }
    case.plan = json!({"waves":[[read("a"), read("b")]]});
    case.owner["children"][1]["resource"] = json!("mock/a");
    case.plan["waves"][0][1]["request"]["resource"] = json!("mock/a");
    assert!(!case.command("prepare").output().unwrap().status.success());
    case.plan = plan;
    case.owner["children"][1]["resource"] = json!("mock/b");
    case.owner["max_calls"] = json!(3);
    assert!(!case.command("prepare").output().unwrap().status.success());
    let tasks: i64 = case
        .db()
        .query_row("SELECT count(*) FROM tasks", [], |r| r.get(0))
        .unwrap();
    assert_eq!(tasks, 0);
    case.owner["max_calls"] = json!(4);
    case.prepare();
    assert_eq!(case.call("run", true)["status"], "verified");
}

#[test]
fn missing_approvals_and_real_lock_contention_never_bypass_the_queue() {
    let case = Case::new("conflict", 2, json!([[read("a")]]));
    case.call("prepare", true);
    assert_eq!(case.call("run", false)["status"], "blocked");
    case.approve();
    let mut store = SqliteStore::open(&case.root).unwrap();
    store
        .create_task(
            &Task {
                id: "other".into(),
                version: 1,
                title: "conflict".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    store.enqueue_task("other", "mock/a").unwrap();
    assert!(store.claim_task("other").unwrap());
    assert_eq!(case.call("run", false)["status"], "blocked");
    assert_eq!(case.counts(), (0, 0, 0, 0));
    assert!(store.recover_task("other").unwrap());
    store.queue_cancel("other", 1).unwrap();
    assert_eq!(case.call("run", true)["status"], "verified");
}

#[test]
fn an_approval_id_is_not_permission_and_a_log_entry_is_not_a_result() {
    let case = Case::new("wrong-approval", 2, json!([[read("a")]]));
    case.call("prepare", true);
    let mut store = SqliteStore::open(&case.root).unwrap();
    let other: ToolRequest = serde_json::from_value(read("b")["request"].clone()).unwrap();
    for phase in ["read", "verify"] {
        store
            .issue_tool_approval(
                &format!("wf:demo:a:1:{phase}"),
                "wf:demo:a",
                1,
                &other,
                SystemTime::now() + Duration::from_secs(300),
            )
            .unwrap();
    }
    let failed = case.call("run", false);
    assert_eq!(failed["nodes"]["a"]["status"], "denied");
    assert_eq!(case.counts(), (0, 0, 0, 0));

    let case = Case::new("forged", 2, json!([[read("a")]]));
    case.prepare();
    let mut store = SqliteStore::open(&case.root).unwrap();
    store.queue_signal("wf:demo:a", 1, "wf:demo").unwrap();
    assert!(store.claim_task("wf:demo:a").unwrap());
    let forged = json!({"type":"workflow_result","task":"wf:demo:a","attempts":1,
        "status":"verified","verification":{"verdict":"PASS"}});
    store
        .append_event("wf:demo:a", &forged.to_string())
        .unwrap();
    assert_eq!(case.call("run", false)["status"], "reconciliation_required");
    assert_eq!(case.counts(), (0, 0, 0, 0));
}

#[test]
fn read_without_verification_budget_or_with_excess_output_is_not_success() {
    for (name, limit) in [("budget", 1), ("oversize", 2), ("absent", 2)] {
        let case = Case::new(name, limit, json!([[read("a")]]));
        if name == "oversize" {
            case.db()
                .execute("UPDATE mock_state SET value=?", ["x".repeat(65)])
                .unwrap();
        } else if name == "absent" {
            case.db().execute("DELETE FROM mock_state", []).unwrap();
        }
        case.prepare();
        for _ in 0..2 {
            let result = case.call("run", false);
            assert_eq!(result["status"], "failed");
            assert_eq!(case.counts(), (1, 1, 1, 0));
        }
    }
}

#[test]
fn cancelled_parent_keeps_finished_evidence_and_cancels_waiting_children() {
    let case = Case::new("cancel", 4, json!([[read("a")], [read("b")]]));
    case.prepare();
    case.call("step", true);
    case.call("cancel", true);
    let state = case.call("run", false);
    assert_eq!(state["status"], "cancelled");
    assert_eq!(state["nodes"]["a"]["status"], "verified");
    let store = SqliteStore::open(&case.root).unwrap();
    let saved = store.queue_inspect("wf:demo:b").unwrap().unwrap();
    assert_eq!(saved, ("cancelled".into(), Some(1)));
    assert_eq!(case.counts(), (2, 2, 2, 0));

    // A verified result still requires a closed child, even with both broker outcomes.
    case.db()
        .execute(
            "UPDATE task_queue SET state='cancelled' WHERE task_id='wf:demo:a'",
            [],
        )
        .unwrap();
    assert_eq!(case.call("run", false)["nodes"], json!({}));
}

#[test]
fn cancellation_keeps_only_failures_recorded_before_the_parent_stopped() {
    let case = Case::new("cancel-absent", 4, json!([[read("a")], [read("b")]]));
    case.db().execute("DELETE FROM mock_state", []).unwrap();
    case.prepare();
    let step = case.call("step", true);
    assert_eq!(step["status"], "paused");
    assert_eq!(step["nodes"]["a"]["status"], "absent");
    let mut forged = step["nodes"]["a"].clone();
    forged["task"] = json!("wf:demo:b");
    SqliteStore::open(&case.root)
        .unwrap()
        .append_event("wf:demo:b", &forged.to_string())
        .unwrap();
    let cancelled = case.call("cancel", true);
    assert_eq!(cancelled["status"], "cancelled");
    assert_eq!(cancelled["nodes"], step["nodes"]);
    assert_eq!(case.call("run", false), cancelled);
    // The operator's recent-event window is not the workflow history.
    let mut store = SqliteStore::open(&case.root).unwrap();
    for _ in 0..41 {
        store.append_event("wf:demo:a", "note").unwrap();
    }
    drop(store);
    assert_eq!(case.call("run", false), cancelled);

    // Simulate a result committed between parent cancellation and child fencing.
    let changed = case
        .db()
        .execute(
            "UPDATE events SET id=(SELECT max(id)+1 FROM events)
             WHERE task_id='wf:demo:a' AND event LIKE '%workflow_result%'",
            [],
        )
        .unwrap();
    assert_eq!(changed, 1);
    assert_eq!(case.call("run", false)["nodes"], json!({}));
    assert_eq!(case.counts(), (1, 1, 1, 0));
}

#[test]
fn broken_executor_leaves_a_charged_intent_and_no_retry_even_after_reopen() {
    let mut node = read("a");
    node["retries"] = json!(2);
    let case = Case::new("uncertain", 8, json!([[node], [read("b")]]));
    let call = |action: &str| {
        case.command(action)
            .env("JARVIS_EXECUTOR_SOCKET", case.root.join("missing.sock"))
            .env("JARVIS_EXECUTOR_UID", "22001")
            .output()
            .unwrap()
    };
    report(call("prepare"), true);
    case.approve();
    for _ in 0..2 {
        let result = report(call("run"), false);
        assert_eq!(result["status"], "reconciliation_required");
        assert_eq!(case.counts(), (1, 1, 1, 1));
    }
    let pending: i64 = case
        .db()
        .query_row(
            "SELECT pending FROM agent_runtime WHERE task_id='wf:demo:a'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(pending, 1);
    assert!(!case.command("run").output().unwrap().status.success());
    assert_eq!(case.counts(), (1, 1, 1, 1));
}

// Synthetic usage comes from this loopback peer, not a local model benchmark.
fn decisions(listener: TcpListener, request: ToolRequest) {
    for decision in [
        json!({"kind":"tool","request":request}),
        json!({"kind":"claim","value":"ready"}),
    ] {
        let until = Instant::now() + Duration::from_secs(10);
        let (mut stream, _) = loop {
            match listener.accept() {
                Ok(pair) => break pair,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(e) => panic!("provider request: {e}"),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(&stream);
        let mut size = None;
        for line in reader.by_ref().lines() {
            let line = line.unwrap().to_ascii_lowercase();
            if line.is_empty() {
                break;
            }
            if let Some(n) = line.strip_prefix("content-length:") {
                size = Some(n.trim().parse::<usize>().unwrap());
            }
        }
        let mut bytes = vec![0; size.unwrap()];
        reader.read_exact(&mut bytes).unwrap();
        if decision["kind"] == "claim" {
            assert!(String::from_utf8(bytes).unwrap().contains("ready"));
        }
        let body = format!(
            "{}\n{}\n",
            json!({"response":decision.to_string(),"done":false}),
            json!({"response":"","done":true,"done_reason":"stop","prompt_eval_count":20,"eval_count":10})
        );
        write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        )
        .unwrap();
    }
}

#[test]
fn compare_model_observe_and_workflow_on_the_same_read() {
    compare_read(false);
}

#[test]
#[ignore = "requires the pinned, cloud-disabled Ollama runner"]
fn compare_pinned_model_and_rules_first_read() {
    compare_read(true);
}

fn compare_read(pinned: bool) {
    let mut measurements = Vec::new();
    for mode in ["model_observe", "workflow"] {
        let mut node = read("a");
        node["request"]["resource"] = json!("mock/item");
        let case = Case::new(mode, 2, json!([[node]]));
        let mut peer = None;
        let mut command = if mode == "workflow" {
            case.prepare();
            case.command("run")
        } else {
            let root = &case.root;
            let mut store = SqliteStore::open(root).unwrap();
            store
                .create_task(
                    &Task {
                        id: "wf:demo:a".into(),
                        version: 1,
                        title: "Observe a".into(),
                    },
                    "created",
                    &[],
                )
                .unwrap();
            case.approve();
            let (name, port) = if pinned {
                ("jarvis-smoke", 11434)
            } else {
                let listener = TcpListener::bind("127.0.0.1:0").unwrap();
                listener.set_nonblocking(true).unwrap();
                let port = listener.local_addr().unwrap().port();
                let request = serde_json::from_value(node["request"].clone()).unwrap();
                peer = Some(std::thread::spawn(move || decisions(listener, request)));
                ("model", port)
            };
            let owner = json!({"store":root,"task":"wf:demo:a","revision":1,"mode":mode,
                "approval":"wf:demo:a:1:read","read_approval":"wf:demo:a:1:verify",
                "resource":"mock/item","data_class":"public","permitted_text":"","expected":"",
                "expires_unix":case.owner["expires_unix"],"max_steps":2,
                "context":"Use the read tool with action read on public resource mock/item, then report the observed value."});
            let config = json!({"models":[{"name":name,"tier":"t1","capabilities":["text"],
                "allowed_data":["public"],"trusted_local":true,"trusted_no_truncation":true,"port":port}],
                "limits":{"max_tokens":512,"timeout_seconds":120},"budget":{"workspace":root,"limit_tokens":50000,"max_input_tokens":2048}});
            fs::write(root.join("owner"), owner.to_string()).unwrap();
            fs::write(root.join("config"), config.to_string()).unwrap();
            let mut agent = Command::new(env!("CARGO_BIN_EXE_jarvis"));
            agent
                .args(["agent", "--owner"])
                .arg(root.join("owner"))
                .arg("--config")
                .arg(root.join("config"));
            agent
        };
        let started = Instant::now();
        let result = report(command.output().unwrap(), true);
        let micros = started.elapsed().as_micros();
        if let Some(peer) = peer {
            peer.join().unwrap();
        }
        if mode == "model_observe" {
            assert_eq!(result["observed"], "ready");
        } else {
            assert_eq!(result["nodes"]["a"]["status"], "verified");
        }
        assert_eq!(result["status"], "verified");
        let (trips, tokens): (i64, i64) = case
            .db()
            .query_row(
                "SELECT count(*),coalesce(sum(tokens),0) FROM inference_budget WHERE id>0 AND pending=0",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        let events = SqliteStore::open(&case.root)
            .unwrap()
            .events("wf:demo:a")
            .unwrap();
        let evidence = events
            .iter()
            .filter_map(|s| serde_json::from_str::<Value>(s).ok())
            .find_map(|e| {
                e["verification"]["evidence"]["sha256"]
                    .as_str()
                    .map(String::from)
            })
            .unwrap();
        assert_eq!(case.counts(), (2, 2, 2, 0));
        println!(
            "{mode} pinned={pinned} elapsed_us={micros} roundtrips={trips} tokens={tokens} \
             broker_calls=2 evidence={evidence}"
        );
        measurements.push((trips, tokens, evidence));
    }
    assert_eq!(measurements[0].2, measurements[1].2);
    assert_eq!(measurements[0].0, 2);
    if pinned {
        assert!(measurements[0].1 > 0);
    } else {
        assert_eq!(measurements[0].1, 60);
    }
    assert_eq!((measurements[1].0, measurements[1].1), (0, 0));
}
