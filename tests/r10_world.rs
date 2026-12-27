use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::PathBuf;
use std::process::Command;

struct World(PathBuf);

impl World {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("world-{name}-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        Self(root)
    }

    fn write(&self, file: &str, data: Value) {
        let path = self.0.join(file);
        fs::write(&path, data.to_string()).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn run(&self, action: &str, success: bool) -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["world", action])
            .arg(&self.0)
            .output()
            .unwrap();
        assert_eq!(out.status.success(), success, "{action}: {out:?}");
        if !success {
            assert!(out.stdout.is_empty());
            return Value::Null;
        }
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn now() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
}

#[test]
fn correlated_outage_survives_reopen_without_duplicate_events() {
    let w = World::new("correlation");
    w.write(
        "world.json",
        json!({"entities":[
            {"id":"api","source":{"kind":"monitor"},"ttl_ms":60000,"depends_on":["db"]},
            {"id":"db","source":{"kind":"monitor"},"ttl_ms":60000}
        ]}),
    );
    assert_eq!(w.run("show", true)["entities"][0]["state"], "unknown");
    for i in 0..24 {
        let ts = now();
        w.write(
            "monitor.json",
            json!([
                {"id":"api","observed_ms":ts,"state":"down"},
                {"id":"db","observed_ms":ts,"state":"down"}
            ]),
        );
        let result = w.run("ingest", true);
        assert_eq!(result["entities"][0]["cause"], "db");
        assert_eq!(result["events"].as_array().unwrap().len(), 1, "{i}");
    }
    let snapshot = w.run("show", true);
    let event = &snapshot["events"][0];
    assert_eq!(event["entity"], "db");
    assert_eq!(event["transition"], "opened");
    assert_eq!(event["source"], "monitor");
    assert_eq!(event["schema_version"], 1);
    assert_eq!(event["affected"], json!(["api", "db"]));
    let ts = now();
    w.write(
        "monitor.json",
        json!([
            {"id":"db","observed_ms":ts,"state":"up"},
            {"id":"api","observed_ms":ts,"state":"up"}
        ]),
    );
    let recovery = w.run("ingest", true);
    let recovered = &recovery["events"][1];
    assert_eq!(recovered["transition"], "recovered");
    assert_eq!(recovered["correlation_id"], event["correlation_id"]);
    assert_ne!(recovered["id"], event["id"]);
    assert!(!w.0.join("memory.sqlite3").exists());
}
