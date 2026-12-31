use jarvis::storage::{SqliteStore, Task};
use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("proactive-{name}-{}", std::process::id()));
        SqliteStore::create(&root).unwrap();
        Self(root)
    }

    fn config(&self, policy: Value) {
        let path = self.0.join("proactive.json");
        fs::write(&path, policy.to_string()).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn call(&self, op: &str, args: &[&str], success: bool) -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["proactive", op])
            .arg(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.success(), success, "{op}: {out:?}");
        if !success {
            assert!(out.stdout.is_empty());
            return Value::Null;
        }
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn run(&self, op: &str) -> Value {
        self.call(op, &[], true)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn reminder() -> Value {
    json!({"id":"review","trigger":{"kind":"schedule","at_ms":1},
        "action":{"kind":"notify"},"budget":3})
}

#[test]
fn scheduled_notice_survives_restart_yields_to_foreground_and_is_delivered_once() {
    let w = Workspace::new("schedule");
    w.config(json!({"rules":[reminder()]}));
    let mut store = SqliteStore::open(&w.0).unwrap();
    let task = Task {
        id: "primary".into(),
        title: "owner".into(),
        version: 1,
    };
    store.create_task(&task, "created", &[]).unwrap();
    store.enqueue_task("primary", "mock/item").unwrap();
    store.set_task_policy("primary", None, true, 0).unwrap();
    assert_eq!(w.run("tick")["status"], "foreground");
    assert_eq!(w.run("inbox")["notifications"], json!([]));
    store.queue_cancel("primary", 1).unwrap();
    let path = w.0.join("worker.json");
    let worker = json!({"store":w.0,"owners":[],"proactive":true});
    fs::write(&path, worker.to_string()).unwrap();
    for _ in 0..2 {
        let output = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["worker", "--once", "--config"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    }
    let inbox = w.run("inbox");
    let notices = inbox["notifications"].as_array().unwrap();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0]["rule"], "review");
    assert_eq!(notices[0]["outcome"], "notified");
    let id = notices[0]["id"].as_i64().unwrap().to_string();
    w.call("ack", &[&id], true);
    w.run("tick");
    assert_eq!(w.run("inbox")["notifications"], json!([]));
    fs::remove_file(w.0.join("proactive.sqlite3")).unwrap();
    w.call("tick", &[], false);
    assert!(!w.0.join("proactive.sqlite3").exists());
}

#[test]
fn expired_owner_of_a_closed_task_does_not_block_idle_notifications() {
    let w = Workspace::new("expired-owner");
    w.config(json!({"rules":[reminder()]}));
    let mut store = SqliteStore::open(&w.0).unwrap();
    let task = Task {
        id: "old".into(),
        title: "old".into(),
        version: 1,
    };
    store.create_task(&task, "created", &[]).unwrap();
    store.enqueue_task("old", "mock/item").unwrap();
    let owner = w.0.join("old.json");
    let plan = json!({
        "store":w.0,"task":"old","revision":1,"approval":"read","read_approval":"verify",
        "resource":"mock/item","data_class":"public","permitted_text":"","expected":"",
        "expires_unix":1,"context":"Read the item."
    });
    fs::write(&owner, plan.to_string()).unwrap();
    let path = w.0.join("worker.json");
    let config = json!({"store":w.0,"proactive":true,
        "owners":[{"owner":owner,"config":w.0.join("models.json")}]});
    fs::write(&path, config.to_string()).unwrap();
    let pass = || {
        let out = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["worker", "--once", "--config"])
            .arg(&path)
            .output()
            .unwrap();
        assert!(!out.status.success(), "{out:?}");
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(stderr.contains("worker entry 0 rejected: agent_expired"));
        assert!(stderr.contains(r#"{"error":"agent_expired"}"#));
    };
    pass();
    assert_eq!(w.run("inbox")["notifications"], json!([]));
    assert!(store.claim_task("old").unwrap());
    store
        .close_recovered_task(
            "old",
            jarvis::storage::RecoveryOutcome::NotExecuted,
            "owner confirmed no dispatch",
        )
        .unwrap();
    w.run("pause");
    pass();
    assert_eq!(w.run("inbox")["notifications"], json!([]));
    w.run("resume");
    let mut mixed = config.clone();
    mixed["owners"].as_array_mut().unwrap().push(json!({
        "owner":w.0.join("missing.json"),"config":w.0.join("models.json")
    }));
    fs::write(&path, mixed.to_string()).unwrap();
    pass();
    assert_eq!(w.run("inbox")["notifications"], json!([]));
    fs::write(&path, config.to_string()).unwrap();
    pass();
    pass();
    let inbox = w.run("inbox");
    assert_eq!(inbox["notifications"].as_array().unwrap().len(), 1);
    assert_eq!(inbox["notifications"][0]["rule"], "review");
    assert_eq!(inbox["notifications"][0]["outcome"], "notified");
    let state = json!(store.queue_diagnose("old").unwrap().unwrap());
    assert_eq!(state["state"], "closed");
    assert_eq!(state["claim_generation"], 1);
}

#[test]
fn policy_controls_do_not_reset_dedup_or_authorize_a_write() {
    let w = Workspace::new("controls");
    let mut rule = reminder();
    w.config(json!({"rules":[rule],"disabled":true}));
    assert_eq!(w.run("tick")["status"], "paused");
    w.config(json!({"rules":[rule]}));
    w.run("pause");
    assert_eq!(w.run("tick")["status"], "paused");
    w.run("resume");
    let mut bad = reminder();
    bad["action"] = json!({"kind":"write","command":"touch"});
    w.config(json!({"rules":[bad]}));
    w.call("tick", &[], false);
    w.config(json!({"rules":[rule, rule]}));
    w.call("tick", &[], false);
    w.config(json!({"rules":[rule]}));
    let lock = fs::File::open(w.0.join("proactive.lock")).unwrap();
    lock.try_lock().unwrap();
    assert_eq!(w.run("tick")["status"], "busy");
    drop(lock);
    assert_eq!(w.run("inbox")["notifications"], json!([]));
    assert_eq!(w.run("tick")["status"], "notified");
    rule["budget"] = json!(4);
    w.config(json!({"rules":[rule]}));
    w.call("tick", &[], false);
    assert_eq!(w.run("inbox")["notifications"].as_array().unwrap().len(), 1);
}

#[test]
fn inbox_reads_committed_notices_while_workers_hold_write_reservations() {
    let w = Workspace::new("readers");
    w.config(json!({"rules":[reminder()]}));
    w.run("tick");
    for name in ["jarvis.sqlite3", "proactive.sqlite3"] {
        let db = rusqlite::Connection::open(w.0.join(name)).unwrap();
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert_eq!(w.run("inbox")["notifications"][0]["rule"], "review");
        db.execute_batch("ROLLBACK").unwrap();
    }
}

#[test]
fn inbox_waits_for_a_short_exclusive_commit() {
    let w = Workspace::new("commit");
    w.config(json!({"rules":[reminder()]}));
    w.run("tick");
    let db = rusqlite::Connection::open(w.0.join("proactive.sqlite3")).unwrap();
    db.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(250));
        db.execute_batch("COMMIT").unwrap();
    });
    assert_eq!(w.run("inbox")["notifications"][0]["rule"], "review");
    release.join().unwrap();
}

#[test]
fn daemon_handles_an_empty_queue_and_persists_delivery_across_restart() {
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    struct Guard(std::process::Child);
    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    let w = Workspace::new("daemon");
    let cfg = w.0.join("worker.json");
    let socket = w.0.join("daemon.sock");
    let worker = json!({"store":w.0,"owners":[],"proactive":true});
    fs::write(&cfg, worker.to_string()).unwrap();
    let mut second = reminder();
    second["id"] = json!("second");
    w.config(json!({"rules":[reminder(), second]}));
    for expected in ["review", "second"] {
        let mut daemon = Guard(
            Command::new(env!("CARGO_BIN_EXE_jarvis"))
                .args(["daemon", "--config"])
                .arg(&cfg)
                .arg("--socket")
                .arg(&socket)
                .stdin(Stdio::null())
                .spawn()
                .unwrap(),
        );
        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            assert!(daemon.0.try_wait().unwrap().is_none());
            assert!(Instant::now() < deadline, "missing notice for {expected}");
            if socket.exists() {
                let notices = w.run("inbox");
                if notices["notifications"]
                    .as_array()
                    .unwrap()
                    .last()
                    .is_some_and(|n| n["rule"] == expected)
                {
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(40));
        }
        assert_eq!(
            unsafe { libc::kill(daemon.0.id() as i32, libc::SIGTERM) },
            0
        );
        while daemon.0.try_wait().unwrap().is_none() {
            assert!(Instant::now() < deadline);
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(daemon.0.wait().unwrap().success());
    }
    let inbox = w.run("inbox");
    assert_eq!(inbox["notifications"].as_array().unwrap().len(), 2);
}

#[test]
fn killed_dream_leaves_one_uncertain_notice_and_is_not_replayed() {
    use std::time::{Duration, Instant};

    let w = Workspace(std::env::temp_dir().join(format!("r11-loss-{}", std::process::id())));
    let jarvis = env!("CARGO_BIN_EXE_jarvis");
    let memory = |op: &str, args: &[&str]| {
        let out = Command::new(jarvis)
            .args(["memory", op])
            .arg(&w.0)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        out.stdout
    };
    memory("init", &[]);
    memory("alias", &["alpha", "one"]);
    memory("persona", &["one", "enable"]);
    let mut rule = reminder();
    rule["action"] = json!({"kind":"dream","host":"alpha"});
    w.config(json!({"rules":[rule]}));
    w.run("inbox");
    let ledger = rusqlite::Connection::open(w.0.join("proactive.sqlite3")).unwrap();
    let db = rusqlite::Connection::open(w.0.join("memory.sqlite3")).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    let mut child = Command::new(jarvis)
        .args(["proactive", "tick"])
        .arg(&w.0)
        .spawn()
        .unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    let reserved = loop {
        let pending: rusqlite::Result<bool> = ledger.query_row(
            "SELECT EXISTS(SELECT 1 FROM notices WHERE outcome IS NULL)",
            [],
            |r| r.get(0),
        );
        if matches!(pending, Ok(true)) {
            break true;
        }
        if child.try_wait().unwrap().is_some() || Instant::now() >= until {
            break false;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let _ = child.kill();
    let status = child.wait().unwrap();
    assert!(reserved && !status.success());
    db.execute_batch("ROLLBACK").unwrap();
    assert_eq!(w.run("tick")["status"], "reconciliation_required");
    assert_eq!(w.run("tick")["status"], "idle");
    let inbox = w.run("inbox");
    assert_eq!(inbox["notifications"].as_array().unwrap().len(), 1);
    let outcome = &inbox["notifications"][0]["outcome"];
    assert_eq!(outcome, "reconciliation_required");
    let checkpoint = memory("persona", &["alpha", "checkpoint"]);
    let checkpoint: Value = serde_json::from_slice(&checkpoint).unwrap();
    assert!(checkpoint.is_null());
}
