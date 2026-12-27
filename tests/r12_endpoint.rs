use serde_json::{json, Value};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::Write,
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64
}

fn profile(root: &Path, capabilities: &[&str]) {
    let file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(root.join("node.json"))
        .unwrap();
    let config = json!({"version":1,"id":"alpha","role":"server","capabilities":capabilities});
    serde_json::to_writer(file, &config).unwrap();
}

fn setup(name: &str) -> (PathBuf, Value) {
    let root = std::env::temp_dir().join(format!("jarvis-node-{}-{name}", std::process::id()));
    DirBuilder::new().mode(0o700).create(&root).unwrap();
    profile(&root, &["heartbeat", "memory_available_kib"]);
    let request = json!({
        "version":1, "id":"alpha", "role":"server", "capability":"heartbeat",
        "sequence":1, "expires_ms":now()+30_000, "nonce":"0123456789abcdef0123456789abcdef"
    });
    (root, request)
}

fn spawn(root: &Path) -> Child {
    Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["nodes", "stdio"])
        .arg(root)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap()
}

fn send(root: &Path, frame: &str) -> Output {
    let mut child = spawn(root);
    let mut input = child.stdin.take().unwrap();
    input.write_all(frame.as_bytes()).unwrap();
    drop(input);
    child.wait_with_output().unwrap()
}

fn call(root: &Path, request: &Value) -> Output {
    send(root, &format!("{request}\n"))
}

fn success(root: &Path, request: &Value) -> Value {
    let output = call(root, request);
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout.last(), Some(&b'\n'));
    let response: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["request"], *request);
    let observed = response["observed_ms"].as_u64().unwrap();
    assert!(observed < request["expires_ms"].as_u64().unwrap());
    response
}

fn rejected(output: Output, code: &str) {
    assert!(!output.status.success(), "{output:?}");
    assert!(output.stdout.is_empty());
    let error: Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(error, json!({"error":code}));
}

#[test]
fn reconnect_reuses_only_the_latest_exact_request_while_still_authorized() {
    let (root, first) = setup("retry");
    let reply = success(&root, &first);
    assert_eq!(reply["value"], 1);
    for (key, value) in [
        ("nonce", json!("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")),
        ("capability", json!("memory_available_kib")),
        ("expires_ms", json!(now() + 50_000)),
    ] {
        let mut changed = first.clone();
        changed[key] = value;
        rejected(call(&root, &changed), "node_denied");
    }
    assert_eq!(success(&root, &first), reply);

    let mut next = first.clone();
    next["sequence"] = json!(3);
    next["nonce"] = json!("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb");
    next["capability"] = json!("memory_available_kib");
    let memory = success(&root, &next);
    assert!(memory["value"].is_u64());
    rejected(call(&root, &first), "node_denied");
    assert_eq!(success(&root, &next), memory);
    profile(&root, &["heartbeat"]);
    rejected(call(&root, &next), "node_denied");
    next["sequence"] = json!(4);
    rejected(call(&root, &next), "node_denied");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn protocol_and_profile_rejections_do_not_advance_the_sequence() {
    let (root, request) = setup("policy");
    for (key, value) in [
        ("version", json!(2)),
        ("role", json!("desktop")),
        ("id", json!("beta")),
        ("capability", json!("exec")),
        ("sequence", json!(0)),
        ("nonce", json!("0123456789abcdef0123456789abcdeF")),
        ("nonce", json!("ab")),
        ("expires_ms", json!(now())),
        ("expires_ms", json!(now() + 120_000)),
        ("extra", json!("private-marker")),
    ] {
        let mut invalid = request.clone();
        invalid[key] = value;
        rejected(call(&root, &invalid), "node_denied");
    }
    assert_eq!(success(&root, &request)["value"], 1);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn expired_retry_cannot_read_the_cache() {
    let (root, mut request) = setup("expiry");
    let expires = now() + 1500;
    request["expires_ms"] = json!(expires);
    success(&root, &request);
    thread::sleep(Duration::from_millis(expires.saturating_sub(now())));
    rejected(call(&root, &request), "node_denied");
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn missing_terminator_and_extra_frames_are_denied() {
    let (root, request) = setup("framing");
    rejected(send(&root, &request.to_string()), "node_denied");
    let pair = format!("{request}\n{request}\n");
    rejected(send(&root, &pair), "node_denied");
    assert_eq!(success(&root, &request)["value"], 1);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn complete_json_without_line_feed_cannot_hold_the_pipe_open() {
    let (root, request) = setup("timeout");
    let mut child = spawn(&root);
    write!(child.stdin.as_mut().unwrap(), "{request}").unwrap();
    let deadline = Instant::now() + Duration::from_secs(4);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("node waited for EOF");
        }
        thread::sleep(Duration::from_millis(10));
    }
    rejected(child.wait_with_output().unwrap(), "node_timeout");
    assert_eq!(success(&root, &request)["value"], 1);
    fs::remove_dir_all(root).unwrap();
}
