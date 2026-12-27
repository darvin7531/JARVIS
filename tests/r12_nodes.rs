use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

struct Lab(PathBuf);

impl Drop for Lab {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn private(path: &Path, data: &Value) {
    fs::write(path, data.to_string()).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

fn cli() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_jarvis"));
    cmd.arg("nodes");
    cmd
}

impl Lab {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("nodes-{name}-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        Self(root)
    }

    fn add(&self, id: &str, role: &str, capability: &str) {
        let node = self.0.join(id);
        fs::DirBuilder::new().mode(0o700).create(&node).unwrap();
        let mut policy = json!({"version":1,"id":id,"role":role,"capabilities":[capability]});
        private(&node.join("node.json"), &policy);
        policy["transport"] = json!({"kind":"unix","path":node.join("node.sock")});
        private(&self.0.join(format!("{id}.json")), &policy);
        self.call("enroll", &[id], true);
    }

    fn call(&self, action: &str, args: &[&str], ok: bool) -> Value {
        let out = cli().arg(action).arg(&self.0).args(args).output().unwrap();
        assert_eq!(out.status.success(), ok, "{action}: {out:?}");
        if !ok {
            assert!(out.stdout.is_empty());
            return Value::Null;
        }
        serde_json::from_slice(&out.stdout).unwrap()
    }

    fn sync(&self, id: &str) {
        let dir = self.0.join(id);
        let mut node = cli().arg("serve-once").arg(&dir).spawn().unwrap();
        let end = Instant::now() + Duration::from_secs(3);
        while !dir.join("node.sock").exists() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
        let out = cli().arg("sync").arg(&self.0).arg(id).output().unwrap();
        let status = node.wait().unwrap();
        assert!(status.success() && out.status.success(), "{id}: {out:?}");
    }
}

#[test]
fn two_nodes_reconnect_without_crossing_scopes_and_revocation_drops_pending_work() {
    let w = Lab::new("pair");
    w.add("desk", "desktop", "heartbeat");
    w.add("srv", "server", "memory_available_kib");
    w.call("queue", &["desk", "memory_available_kib", "30000"], false);
    w.call("queue", &["srv", "heartbeat", "30000"], false);
    w.call("queue", &["desk", "heartbeat", "30000"], true);
    w.call("queue", &["srv", "memory_available_kib", "30000"], true);
    w.call("sync", &["desk"], false);
    let offline = w.call("status", &["desk"], true);
    assert_eq!(offline["connected"], false);
    assert_eq!(offline["commands"][0]["state"], "queued");
    w.sync("srv");
    w.sync("desk");
    let server = w.call("status", &["srv"], true);
    let desk = w.call("status", &["desk"], true);
    assert_eq!(desk["connected"], true);
    assert_eq!(desk["commands"][0]["value"], 1);
    assert_eq!(server["commands"][0]["state"], "done");
    assert!(server["commands"][0]["value"].is_u64());
    assert_eq!(server["commands"].as_array().unwrap().len(), 1);
    w.call("queue", &["desk", "heartbeat", "30000"], true);
    w.call("revoke", &["desk"], true);
    w.call("sync", &["desk"], false);
    w.call("queue", &["desk", "heartbeat", "30000"], false);
    let revoked = w.call("status", &["desk"], true);
    assert_eq!(revoked["revoked"], true);
    assert_eq!(revoked["connected"], false);
    assert_eq!(revoked["commands"][1]["state"], "revoked");
    w.call("enroll", &["desk"], true);
    w.call("queue", &["desk", "heartbeat", "30000"], true);
    w.sync("desk");
    let again = w.call("status", &["desk"], true);
    assert_eq!(again["commands"].as_array().unwrap().len(), 1);
    assert_eq!(again["commands"][0]["state"], "done");
}
