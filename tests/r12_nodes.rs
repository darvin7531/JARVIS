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
    private(
        &w.0.join("world.json"),
        &json!({"entities":[{"id":"desk","source":{"kind":"node","capability":"heartbeat"},"ttl_ms":60000}]}),
    );
    let view = || {
        let out = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["world", "show"])
            .arg(&w.0)
            .output()
            .unwrap();
        assert!(out.status.success());
        serde_json::from_slice::<Value>(&out.stdout).unwrap()["entities"][0].clone()
    };
    assert_eq!(view()["state"], "unknown");
    w.sync("srv");
    w.sync("desk");
    let server = w.call("status", &["srv"], true);
    let desk = w.call("status", &["desk"], true);
    assert_eq!(desk["connected"], true);
    assert_eq!(view()["state"], "up");
    assert_eq!(view()["observed_ms"], desk["commands"][0]["observed_ms"]);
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
    assert!(view()["metric"].is_null());
    assert_eq!(revoked["connected"], false);
    assert_eq!(revoked["commands"][1]["state"], "revoked");
    w.call("enroll", &["desk"], true);
    w.call("queue", &["desk", "heartbeat", "30000"], true);
    w.sync("desk");
    let again = w.call("status", &["desk"], true);
    assert_eq!(again["commands"].as_array().unwrap().len(), 1);
    assert_eq!(again["commands"][0]["state"], "done");
}

#[test]
fn queue_is_bounded_expired_and_pinned_to_the_reviewed_profile() {
    let w = Lab::new("bounds");
    w.add("desk", "desktop", "heartbeat");
    w.call("queue", &["desk", "heartbeat", "60001"], false);
    w.call("queue", &["desk", "heartbeat", "1"], true);
    std::thread::sleep(Duration::from_millis(5));
    w.call("sync", &["desk"], false);
    let state = w.call("status", &["desk"], true);
    assert_eq!(state["commands"][0]["state"], "expired");
    for _ in 0..16 {
        w.call("queue", &["desk", "heartbeat", "30000"], true);
    }
    w.call("queue", &["desk", "heartbeat", "30000"], false);
    w.call("cancel", &["desk", "2"], true);
    w.call("queue", &["desk", "heartbeat", "30000"], true);
    let path = w.0.join("desk.json");
    let mut profile: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    profile["role"] = json!("server");
    private(&path, &profile);
    w.call("enroll", &["desk"], false);
    w.call("sync", &["desk"], false);
    let state = w.call("status", &["desk"], true);
    assert_eq!(state["commands"][1]["state"], "cancelled");
    assert!(state["error"].is_null());
}

#[test]
fn lost_reply_reuses_the_original_event_and_revocation_fences_a_late_reply() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;
    use std::process::Stdio;

    let w = Lab::new("loss");
    w.add("desk", "desktop", "heartbeat");
    let path = w.0.join("desk/node.sock");
    let interrupt = |revoke: bool| {
        w.call("queue", &["desk", "heartbeat", "30000"], true);
        let listener = UnixListener::bind(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        listener.set_nonblocking(true).unwrap();
        let mut sync = cli().arg("sync").arg(&w.0).arg("desk").spawn().unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        let mut socket = loop {
            if let Ok((socket, _)) = listener.accept() {
                break socket;
            }
            assert!(sync.try_wait().unwrap().is_none() && Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
        };
        let mut bytes = Vec::new();
        BufReader::new(&socket)
            .read_until(b'\n', &mut bytes)
            .unwrap();
        let mut endpoint = cli()
            .arg("stdio")
            .arg(w.0.join("desk"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        endpoint.stdin.take().unwrap().write_all(&bytes).unwrap();
        let reply = endpoint.wait_with_output().unwrap();
        assert!(reply.status.success());
        let event: Value = serde_json::from_slice(&reply.stdout).unwrap();
        if revoke {
            w.call("revoke", &["desk"], true);
            socket.write_all(&reply.stdout).unwrap();
        }
        drop(socket);
        assert!(!sync.wait().unwrap().success());
        fs::remove_file(&path).unwrap();
        event
    };
    let first = interrupt(false);
    w.sync("desk");
    let events = w.call("status", &["desk"], true)["commands"].clone();
    assert_eq!(events.as_array().unwrap().len(), 1);
    assert_eq!(events[0]["observed_ms"], first["observed_ms"]);
    assert_eq!(events[0]["sequence"], first["request"]["sequence"]);
    interrupt(true);
    let events = w.call("status", &["desk"], true)["commands"].clone();
    assert_eq!(events[1]["state"], "revoked");
    assert!(events[1]["value"].is_null());
}
