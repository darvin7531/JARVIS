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
}
