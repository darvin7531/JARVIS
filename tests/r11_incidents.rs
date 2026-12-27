use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

struct Workspace(PathBuf);

impl Workspace {
    fn new(name: &str, entities: Value, rules: Value) -> Self {
        let root = std::env::temp_dir().join(format!("incidents-{name}-{}", std::process::id()));
        assert!(!root.try_exists().unwrap());
        let w = Self(root);
        w.run("memory", "init");
        w.write("world.json", json!({"entities":entities}));
        w.write("proactive.json", json!({"rules":rules}));
        w
    }

    fn write(&self, file: &str, data: Value) {
        let path = self.0.join(file);
        fs::write(&path, data.to_string()).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn run(&self, group: &str, action: &str) -> Vec<u8> {
        let out = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args([group, action])
            .arg(&self.0)
            .output()
            .unwrap();
        assert!(out.status.success(), "{group} {action}: {out:?}");
        out.stdout
    }

    fn ingest(&self, batch: Value) -> Value {
        self.write("monitor.json", batch);
        serde_json::from_slice(&self.run("world", "ingest")).unwrap()
    }

    fn tick(&self) -> Value {
        self.run("proactive", "tick");
        let inbox: Value = serde_json::from_slice(&self.run("proactive", "inbox")).unwrap();
        inbox["notifications"].clone()
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn base_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis()
        - 1000
}

fn rule(id: &str, entity: &str) -> Value {
    json!({"id":id,"trigger":{"kind":"incident","entity":entity},
           "action":{"kind":"notify"},"budget":10})
}

#[test]
fn only_the_root_notifies_once_per_outage_even_after_history_rolls_over() {
    let mut entities = vec![
        json!({"id":"api","source":{"kind":"monitor"},"ttl_ms":60000,"depends_on":["db"]}),
        json!({"id":"db","source":{"kind":"monitor"},"ttl_ms":60000}),
    ];
    for i in 0..32 {
        let id = format!("other{i}");
        entities.push(json!({"id":id,"source":{"kind":"monitor"},"ttl_ms":60000}));
    }
    let rules = json!([rule("ops", "db"), rule("web", "api")]);
    let w = Workspace::new("root", Value::Array(entities), rules);
    let base = base_ms();
    let observe = |delta: u128, state: &str| {
        w.ingest(json!([
            {"id":"db","observed_ms":base+delta,"state":state},
            {"id":"api","observed_ms":base+delta,"state":state}
        ]))
    };
    let opened = observe(0, "down");
    let first = &opened["events"][0]["correlation_id"];
    assert!(first.is_string());
    assert_eq!(opened["entities"][0]["cause"], "db");
    for (i, state) in ["down", "up", "down", "up"].into_iter().enumerate() {
        let ts = base + i as u128;
        let mut batch = Vec::new();
        for j in 0..32 {
            let id = format!("other{j}");
            batch.push(json!({"id":id,"observed_ms":ts,"state":state}));
        }
        w.ingest(Value::Array(batch));
    }
    let repeated = observe(4, "down");
    assert!(repeated["events"]
        .as_array()
        .unwrap()
        .iter()
        .all(|e| e["correlation_id"] != *first));
    fs::remove_file(w.0.join("monitor.json")).unwrap();
    let inbox = w.tick();
    assert_eq!(inbox.as_array().unwrap().len(), 1);
    assert_eq!(inbox[0]["rule"], "ops");
    assert_eq!(inbox[0]["occurrence"], *first);
    assert_eq!(inbox[0]["suggest_plugin"], false);
    observe(5, "down");
    assert_eq!(w.tick(), inbox);
    observe(6, "up");
    assert_eq!(w.tick(), inbox);
    let reopened = observe(7, "down");
    let second = &reopened["entities"][1]["correlation_id"];
    assert!(second.is_string());
    assert_ne!(second, first);
    let both = w.tick();
    let notes = both.as_array().unwrap();
    assert_eq!(notes.len(), 2);
    assert!(notes.contains(&inbox[0]));
    let next = notes.iter().find(|n| n["occurrence"] == *second).unwrap();
    assert_eq!(next["rule"], "ops");
    assert_eq!(next["suggest_plugin"], true);
    assert_eq!(w.tick(), both);
}

#[test]
fn an_opening_alone_does_not_notify_after_expiry_uncertainty_or_recovery() {
    let w = Workspace::new(
        "expiry",
        json!([{"id":"db","source":{"kind":"monitor"},"ttl_ms":60000}]),
        json!([rule("ops", "db")]),
    );
    let base = base_ms();
    let observe = |delta: u128, state: &str| {
        w.ingest(json!([{"id":"db","observed_ms":base+delta,"state":state}]))
    };
    assert_eq!(observe(0, "down")["events"][0]["transition"], "opened");
    // Age the stored observation without sleeping or closing the incident.
    let db = rusqlite::Connection::open(w.0.join("world.sqlite3")).unwrap();
    db.execute(
        "UPDATE world_v1 SET snapshot=json_set(snapshot,
            '$.slots[0].last.observed_ms', ?1, '$.slots[0].down_since', ?1)",
        [base as u64 - 61000],
    )
    .unwrap();
    let stale: Value = serde_json::from_slice(&w.run("world", "show")).unwrap();
    assert_eq!(stale["entities"][0]["state"], "stale");
    assert_eq!(w.tick(), json!([]));
    observe(1, "unknown");
    assert_eq!(w.tick(), json!([]));
    assert_eq!(observe(2, "up")["events"][1]["transition"], "recovered");
    assert_eq!(w.tick(), json!([]));
}
