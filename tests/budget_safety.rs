use jarvis::storage::SqliteStore;
use std::{
    fs,
    io::Read,
    net::TcpListener,
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

#[test]
fn inventory_queries_only_the_selected_local_profile_without_inference() {
    use std::io::Write;
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let path = std::env::temp_dir().join(format!("jarvis-inventory-{}.json", std::process::id()));
    let run = |trusted| {
        let config = serde_json::json!({"models":[{
            "name":"local","provider":"chat_completions","tier":"t1","capabilities":["text"],
            "allowed_data":["public"],"port":listener.local_addr().unwrap().port(),"trusted_local":trusted
        }]});
        fs::write(&path, config.to_string()).unwrap();
        Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["models", "--config"])
            .arg(&path)
            .args(["--model", "local"])
            .output()
            .unwrap()
    };
    assert_eq!(run(false).stderr, b"{\"error\":\"data_not_allowed\"}\n");
    assert!(listener.accept().is_err());
    let peer = listener.try_clone().unwrap();
    peer.set_nonblocking(false).unwrap();
    let server = std::thread::spawn(move || {
        let (mut socket, _) = peer.accept().unwrap();
        let mut bytes = Vec::new();
        while !bytes.ends_with(b"\r\n\r\n") {
            let mut byte = [0];
            socket.read_exact(&mut byte).unwrap();
            bytes.push(byte[0]);
        }
        assert!(bytes.starts_with(b"GET /v1/models HTTP/"));
        let body = r#"{"data":[{"id":"local"},{"id":"other"},{"id":"other"}]}"#;
        write!(socket, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{body}").unwrap();
    });
    let result = run(true);
    assert!(result.status.success(), "{result:?}");
    let report: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
    assert_eq!(report["available"], true);
    assert_eq!(report["models"], serde_json::json!(["local", "other"]));
    assert_eq!(report["verified"], serde_json::json!([]));
    assert_eq!(report["eligible"], false);
    server.join().unwrap();
    fs::remove_file(path).unwrap();
}

#[test]
fn killed_process_retains_reservation() {
    interrupted_process_retains_reservation(true);
}

#[test]
fn cancelled_process_retains_reservation() {
    interrupted_process_retains_reservation(false);
}

fn interrupted_process_retains_reservation(kill: bool) {
    let root =
        std::env::temp_dir().join(format!("jarvis-budget-kill-{}-{kill}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    drop(SqliteStore::create(&root).unwrap());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let config = root.join("config.json");
    fs::write(&config, serde_json::json!({
        "models": [{"name":"model","tier":"t1","capabilities":["text"],"allowed_data":["public"],"trusted_no_truncation":true,"port":listener.local_addr().unwrap().port()}],
        "limits":{"max_tokens":5},
        "budget":{"workspace":root,"limit_tokens":100,"max_input_tokens":10}
    }).to_string()).unwrap();
    let (tx, rx) = mpsc::channel();
    let (stop_tx, stop_rx) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut buf = [0; 4096];
        assert!(stream.read(&mut buf).unwrap() > 0);
        tx.send(()).unwrap();
        stop_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    });
    let command = || {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_jarvis"));
        cmd.args(["chat", "--config"]).arg(&config).arg("hello");
        cmd
    };
    let mut child = command()
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    rx.recv_timeout(Duration::from_secs(10)).unwrap();
    if kill {
        child.kill().unwrap();
    } else {
        assert_eq!(unsafe { libc::kill(child.id() as i32, libc::SIGTERM) }, 0);
    }
    child.wait().unwrap();
    stop_tx.send(()).unwrap();
    server.join().unwrap();
    let next = command().output().unwrap();
    assert_eq!(next.stderr, b"{\"error\":\"budget_exceeded\"}\n");
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore]
fn real_ollama_budgeted_cli() {
    real_budgeted_chat("ollama");
}

#[test]
#[ignore]
fn real_local_chat_completions_cli() {
    real_budgeted_chat("chat_completions");
}

fn real_budgeted_chat(provider: &str) {
    let root = std::env::temp_dir().join(format!("jarvis-{provider}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    drop(SqliteStore::create(&root).unwrap());
    let config = root.join("config.json");
    let name = if provider == "ollama" {
        "jarvis-smoke"
    } else {
        "jarvis-smoke:latest"
    };
    fs::write(&config, serde_json::json!({
        "models":[{"name":name,"tier":"t1","capabilities":["text"],"allowed_data":["public"],
            "provider":provider,"trusted_local":true,"trusted_no_truncation":true,"port":11434,"context":{"window_tokens":2048,"template_tokens":64}}],
        "budget":{"workspace":root,"limit_tokens":2176,"max_input_tokens":2048}
    }).to_string()).unwrap();
    let inventory = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["models", "--config"])
        .arg(&config)
        .args(["--model", name])
        .output()
        .unwrap();
    assert!(inventory.status.success(), "{inventory:?}");
    let report: serde_json::Value = serde_json::from_slice(&inventory.stdout).unwrap();
    assert_eq!(report["provider"], provider);
    assert_eq!(report["available"], true);
    assert_eq!(report["declared"], serde_json::json!(["text"]));
    assert_eq!(report["verified"], serde_json::json!([]));
    assert!(report["models"]
        .as_array()
        .unwrap()
        .iter()
        .any(|id| id == "jarvis-smoke:latest"));
    let result = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["chat", "--config"])
        .arg(&config)
        .arg("Say hello in one word.")
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(!result.stdout.is_empty());
    let usage: serde_json::Value = serde_json::from_slice(&result.stderr).unwrap();
    let input = usage["input_tokens"].as_u64().unwrap();
    let output = usage["output_tokens"].as_u64().unwrap();
    assert!(input > 0 && input <= 1920 && output > 0 && output <= 128);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let tokens: i64 = db
        .query_row("SELECT sum(tokens) FROM inference_budget", [], |r| r.get(0))
        .unwrap();
    assert_eq!(u64::try_from(tokens).unwrap(), input + output);
    drop(db);
    fs::remove_dir_all(root).unwrap();
}

#[test]
#[ignore]
fn create_smoke_workspace() {
    let path = std::env::var_os("JARVIS_SMOKE_WORKSPACE").unwrap();
    drop(jarvis::storage::SqliteStore::create(std::path::Path::new(&path)).unwrap());
}

#[test]
#[ignore]
fn real_ollama_rejects_oversized_prompt() {
    let root = std::env::temp_dir().join(format!("jarvis-oversized-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    drop(SqliteStore::create(&root).unwrap());
    let config = root.join("config.json");
    fs::write(&config, serde_json::json!({
        "models":[{"name":"smollm2:135m-instruct-q4_0","tier":"t1","capabilities":["text"],"allowed_data":["public"],"trusted_no_truncation":true,"port":11434}],
        "budget":{"workspace":root,"limit_tokens":2176,"max_input_tokens":2048}
    }).to_string()).unwrap();
    let prompt = "hello ".repeat(12000);
    let result = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["chat", "--config"])
        .arg(&config)
        .arg(&prompt)
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(result.stdout.is_empty());
    assert_eq!(
        result.stderr,
        b"{\"usage\":null}\n{\"error\":\"inference_failed\"}\n"
    );
    fs::remove_dir_all(root).unwrap();
}
