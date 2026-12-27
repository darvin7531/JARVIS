use serde_json::{json, Value};
use std::{
    fs::{self, DirBuilder, OpenOptions},
    io::{ErrorKind, Read, Write},
    net::{TcpListener, TcpStream},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    process::Command,
    thread,
    time::{Duration, Instant},
};

fn sample(port: u16, proxy: &str) -> Value {
    let root = std::env::temp_dir().join(format!("world-{}-{port}", std::process::id()));
    DirBuilder::new().mode(0o700).create(&root).unwrap();
    let file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(root.join("world.json"))
        .unwrap();
    let config = json!({"entities":[
        {"id":"db","source":{"kind":"http","port":port},"ttl_ms":10000},
        {"id":"node","source":{"kind":"linux"},"ttl_ms":10000}
    ]});
    serde_json::to_writer(file, &config).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["world", "sample"])
        .arg(&root)
        .env("http_proxy", proxy)
        .env("HTTP_PROXY", proxy)
        .env("no_proxy", "")
        .env("NO_PROXY", "")
        .output()
        .unwrap();
    fs::remove_dir_all(root).unwrap();
    assert!(output.status.success(), "{output:?}");
    for bytes in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(bytes).contains("private-marker"));
    }
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    let entities = report["entities"].as_array().unwrap();
    let node = entities.iter().find(|e| e["id"] == "node").unwrap();
    assert_eq!(node["state"], "up");
    assert!(node["metric"].is_u64());
    entities.iter().find(|e| e["id"] == "db").unwrap().clone()
}

fn receive(listener: TcpListener) -> TcpStream {
    let addr = listener.local_addr().unwrap();
    listener.set_nonblocking(true).unwrap();
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut stream = loop {
        match listener.accept() {
            Ok((socket, _)) => break socket,
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                assert!(Instant::now() < deadline, "no health request");
                thread::sleep(Duration::from_millis(2));
            }
            Err(e) => panic!("{e}"),
        }
    };
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    let expected = format!("GET /health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    let mut request = vec![0; expected.len()];
    stream.read_exact(&mut request).unwrap();
    assert_eq!(request, expected.as_bytes());
    stream
}

#[test]
fn disposable_health_responses_and_refusal() {
    if std::env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted") {
        return;
    }
    let trap = TcpListener::bind("127.0.0.1:0").unwrap();
    trap.set_nonblocking(true).unwrap();
    let proxy = format!("http://{}", trap.local_addr().unwrap());
    let redirect = format!("HTTP/1.1 302 Found\r\nLocation: {proxy}/health\r\n\r\n");
    let oversized = format!("HTTP/1.1 200 OK\r\nX: {}\r\n\r\n", "x".repeat(16384));
    let bad_length = "HTTP/1.1 200 OK\r\nContent-Length: -1\r\n\r\n";
    let conflict = "HTTP/1.1 503 Bad\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n";
    for (reply, state, metric) in [
        ("HTTP/1.1 200 OK\r\n\r\nprivate-marker", "up", Some(200)),
        ("HTTP/1.0 503 Unavailable\r\n\r\n", "down", Some(503)),
        ("HTTP/1.1 204 No Content\r\n\r\n", "unknown", Some(204)),
        ("HTTP/1.1 404 Missing\r\n\r\n", "unknown", Some(404)),
        (redirect.as_str(), "unknown", Some(302)),
        ("private-marker 200 OK\r\n\r\n", "unknown", None),
        ("HTTP/1.1 5000 Oops\r\n\r\n", "unknown", None),
        ("HTTP/1.1 503 Bad\r\n", "unknown", None),
        ("HTTP/1.1 200 OK\r\nnot-a-header\r\n\r\n", "unknown", None),
        (bad_length, "unknown", None),
        (conflict, "unknown", None),
        (oversized.as_str(), "unknown", None),
        ("", "unknown", None),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        thread::scope(|scope| {
            scope.spawn(move || {
                let mut socket = receive(listener);
                let _ = socket.write_all(reply.as_bytes());
            });
            let db = sample(port, &proxy);
            assert_eq!(db["state"], state);
            assert_eq!(db["metric"], json!(metric));
        });
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);
    let db = sample(port, &proxy);
    assert_eq!(db["state"], "down");
    assert!(db["metric"].is_null());
    assert_eq!(trap.accept().unwrap_err().kind(), ErrorKind::WouldBlock);
}

#[test]
fn trickled_headers_do_not_renew_the_deadline() {
    if std::env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted") {
        return;
    }
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = thread::spawn(move || {
        let mut socket = receive(listener);
        let start = Instant::now();
        socket.write_all(b"HTTP/1.1 200 OK\r\n").unwrap();
        thread::sleep(Duration::from_millis(250));
        socket.write_all(b"X: partial").unwrap();
        assert_eq!(socket.read(&mut [0]).unwrap(), 0);
        let elapsed = start.elapsed();
        assert!(elapsed <= Duration::from_millis(500), "{elapsed:?}");
    });
    let db = sample(port, "");
    server.join().unwrap();
    assert_eq!(db["state"], "unknown");
    assert!(db["metric"].is_null());
}
