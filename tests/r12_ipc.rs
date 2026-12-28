use serde_json::{json, Value};
use std::{
    fs,
    io::{ErrorKind, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, PermissionsExt},
        io::AsRawFd,
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    process::{Child, Command, Output, Stdio},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Lab(PathBuf);

impl Drop for Lab {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn private(path: &Path, value: &Value) {
    fs::write(path, value.to_string()).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

fn cli(action: &str, root: &Path) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_jarvis"));
    cmd.args(["nodes", action])
        .arg(root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn finish(mut child: Child) -> Output {
    let end = Instant::now() + Duration::from_secs(7);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= end {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("node IPC exceeded deadline");
        }
        thread::sleep(Duration::from_millis(10));
    }
    child.wait_with_output().unwrap()
}

fn rejected(child: Child, code: &str) {
    let out = finish(child);
    assert!(!out.status.success() && out.stdout.is_empty(), "{out:?}");
    let error: Value = serde_json::from_slice(&out.stderr).unwrap();
    assert_eq!(error, json!({"error":code}));
}

impl Lab {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("ipc-{name}-{}", std::process::id()));
        let node = root.join("desk");
        for dir in [&root, &node] {
            fs::DirBuilder::new().mode(0o700).create(dir).unwrap();
        }
        let mut policy = json!({
            "version":1, "id":"desk", "role":"desktop", "capabilities":["heartbeat"]
        });
        private(&node.join("node.json"), &policy);
        policy["transport"] = json!({"kind":"unix","path":node.join("node.sock")});
        private(&root.join("desk.json"), &policy);
        Self(root)
    }

    fn socket(&self) -> PathBuf {
        self.0.join("desk/node.sock")
    }

    fn serve(&self) -> Child {
        cli("serve-once", &self.0.join("desk")).spawn().unwrap()
    }

    fn connect(&self) -> (Child, UnixStream) {
        let mut child = self.serve();
        let path = self.socket();
        let end = Instant::now() + Duration::from_secs(3);
        loop {
            // bind creates the socket with mode 0600 before listen makes it connectable.
            if fs::metadata(&path).is_ok_and(|m| m.permissions().mode() & 0o7777 == 0o600) {
                match UnixStream::connect(&path) {
                    Ok(stream) => return (child, stream),
                    Err(e) if e.kind() == ErrorKind::ConnectionRefused => {}
                    Err(e) => panic!("socket connect failed: {e}"),
                }
            }
            if child.try_wait().unwrap().is_some() || Instant::now() >= end {
                let _ = child.kill();
                panic!("socket not ready: {:?}", child.wait_with_output().unwrap());
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
}

#[test]
fn malformed_and_oversized_lines_return_no_data() {
    let lab = Lab::new("frames");
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let request = json!({
        "version":1, "id":"desk", "role":"desktop", "capability":"heartbeat",
        "sequence":1, "expires_ms":now.as_millis() as u64 + 30_000,
        "nonce":"0123456789abcdef0123456789abcdef"
    });
    let mut line = request.to_string().into_bytes();
    line.resize(4097, b' ');
    line.push(b'\n');
    let pair = format!("{request}\n{{}}\n");
    for invalid in [b"{broken\n".as_slice(), &line, pair.as_bytes()] {
        let (child, mut stream) = lab.connect();
        stream.write_all(invalid).unwrap();
        rejected(child, "node_denied");
        assert_eq!(stream.read(&mut [0]).unwrap(), 0);
        assert!(!lab.socket().exists());
    }
    line.remove(4096);
    let (child, mut stream) = lab.connect();
    stream.write_all(&line).unwrap();
    let out = finish(child);
    assert!(out.status.success(), "{out:?}");
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply).unwrap();
    assert_eq!(reply.pop(), Some(b'\n'));
    assert!(!reply.contains(&b'\n') && reply.len() <= 4096);
    let response: Value = serde_json::from_slice(&reply).unwrap();
    assert_eq!(response["request"], request);
}

#[test]
fn idle_listener_times_out_and_removes_its_socket() {
    let lab = Lab::new("idle");
    let start = Instant::now();
    rejected(lab.serve(), "node_timeout");
    assert!(start.elapsed() >= Duration::from_secs(5));
    assert!(!lab.socket().exists());
}

#[test]
fn slow_client_cannot_extend_deadline_or_unlink_a_replacement_socket() {
    let lab = Lab::new("slow");
    let (child, mut stream) = lab.connect();
    for _ in 0..4 {
        stream.write_all(b" ").unwrap();
        thread::sleep(Duration::from_millis(400));
    }
    let path = lab.socket();
    fs::remove_file(&path).unwrap();
    let _replacement = UnixListener::bind(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    let read = stream.read(&mut [0]);
    rejected(child, "node_timeout");
    assert_eq!(read.unwrap(), 0);
    assert!(path.exists());
}

#[test]
fn public_root_and_existing_file_are_not_used_as_a_listener() {
    let lab = Lab::new("root");
    let node = lab.0.join("desk");
    fs::set_permissions(&node, fs::Permissions::from_mode(0o755)).unwrap();
    rejected(lab.serve(), "node_denied");
    assert!(!lab.socket().exists());
    fs::set_permissions(&node, fs::Permissions::from_mode(0o700)).unwrap();
    fs::write(lab.socket(), "keep").unwrap();
    let out = finish(lab.serve());
    assert!(!out.status.success());
    assert_eq!(fs::read(lab.socket()).unwrap(), b"keep");
}

#[test]
fn sync_refuses_public_socket_before_connect_and_bounds_a_full_backlog() {
    let lab = Lab::new("connect");
    for args in [
        ["enroll", "desk"].as_slice(),
        ["queue", "desk", "heartbeat", "2500"].as_slice(),
    ] {
        let out = cli(args[0], &lab.0).args(&args[1..]).output().unwrap();
        assert!(out.status.success(), "{out:?}");
    }
    let path = lab.socket();
    let listener = UnixListener::bind(&path).unwrap();
    listener.set_nonblocking(true).unwrap();
    let sync = || cli("sync", &lab.0).arg("desk").spawn().unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
    rejected(sync(), "node_denied");
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);

    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let node = lab.0.join("desk");
    fs::set_permissions(&node, fs::Permissions::from_mode(0o755)).unwrap();
    rejected(sync(), "node_denied");
    assert_eq!(listener.accept().unwrap_err().kind(), ErrorKind::WouldBlock);

    fs::set_permissions(&node, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0);
    let _queued = UnixStream::connect(&path).unwrap();
    let start = Instant::now();
    rejected(sync(), "node_timeout");
    assert!(start.elapsed() < Duration::from_secs(4));
}

#[test]
fn cancel_during_connect_prevents_dispatch_when_the_backlog_clears() {
    let lab = Lab::new("cancel");
    let run = |op: &str, args: &[&str]| {
        let output = cli(op, &lab.0).args(args).output().unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    run("enroll", &["desk"]);
    run("queue", &["desk", "heartbeat", "30000"]);
    let path = lab.socket();
    let listener = UnixListener::bind(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 0) }, 0);
    let _queued = UnixStream::connect(&path).unwrap();
    let mut child = cli("sync", &lab.0).arg("desk").spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(2);
    loop {
        if let Ok(lock) = fs::File::open(lab.0.join("desk.sync.lock")) {
            if matches!(lock.try_lock(), Err(fs::TryLockError::WouldBlock)) {
                break;
            }
        }
        assert!(child.try_wait().unwrap().is_none() && Instant::now() < end);
        thread::sleep(Duration::from_millis(5));
    }
    run("cancel", &["desk", "1"]);
    drop(listener.accept().unwrap());
    listener.set_nonblocking(true).unwrap();
    rejected(child, "node_denied");
    if let Ok((mut stream, _)) = listener.accept() {
        assert_eq!(stream.read(&mut [0]).unwrap(), 0);
    }
}
