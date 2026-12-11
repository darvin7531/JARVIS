use serde_json::{json, Value};
use std::process::Command;

#[test]
fn host_search_only_indexes_current_public_notes_with_provenance() {
    let root = std::env::temp_dir().join(format!("jarvis-notes-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let path = root.join("notes.json");
    let note = json!({"host":"alpha","classification":"public","source":"run-1","observed_at":1,"expires_at":4102444800_i64,"text":"Caddy proxy"});
    let mut notes = vec![note.clone()];
    for (field, value) in [
        ("host", json!("beta")),
        ("classification", json!("secret")),
        ("observed_at", json!(4102444800_i64)),
        ("expires_at", json!(2)),
        ("source", json!("")),
    ] {
        let mut hidden = note.clone();
        hidden[field] = value;
        hidden["text"] = json!("Caddy hidden");
        notes.push(hidden);
    }
    std::fs::write(&path, serde_json::to_vec(&notes).unwrap()).unwrap();
    let search = |query: &str| {
        let out = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["memory", "search"])
            .arg(&path)
            .args(["alpha", query])
            .output()
            .unwrap();
        assert!(out.status.success(), "{:?}", out.stderr);
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    assert_eq!(search("caddy"), json!([note]));
    assert_eq!(search("hidden"), json!([]));
    assert_eq!(search("absent OR proxy"), json!([]));
    std::fs::remove_dir_all(root).unwrap();
}
