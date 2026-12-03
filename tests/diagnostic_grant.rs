use jarvis::storage::{SqliteStore, Task};
use serde_json::json;
use std::process::{Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn owner_can_issue_bounded_mock_read_grant() {
    let path = std::env::temp_dir().join(format!("jarvis-grant-{}", std::process::id()));
    let mut store = SqliteStore::create(&path).unwrap();
    store.create_task(&Task { id: "task".into(), version: 1, title: "test".into() }, "created", &[]).unwrap();
    drop(store);
    let expires = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() + 300;
    let input = path.join("grant.json");
    std::fs::write(&input, json!({"store":path,"task":"task","revision":1,"grant":"diagnostic","expires_unix":expires,"max_calls":2,"request":{"tool":"read","action":"read","resource":"mock/item","data_class":"public","arguments":{"text":""}}}).to_string()).unwrap();
    let decision = path.join("decision.txt");
    std::fs::write(&decision, b"approve\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["agent", "grant", "--input"])
        .arg(&input)
        .stdin(Stdio::from(std::fs::File::open(&decision).unwrap()))
        .stdout(Stdio::piped()).stderr(Stdio::piped())
        .output().unwrap();
    assert!(output.status.success(), "owner grant issuance unavailable: {}", String::from_utf8_lossy(&output.stderr));
    std::fs::remove_dir_all(path).unwrap();
}
