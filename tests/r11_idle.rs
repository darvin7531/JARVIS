use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::process::Command;

#[test]
fn scheduled_dream_saves_a_checkpoint_and_missing_stats_are_explicit() {
    let root = std::env::temp_dir().join(format!("jarvis-idle-{}", std::process::id()));
    let call = |command: &str, action: &str, args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args([command, action])
            .arg(&root)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{command} {action}: {out:?}");
        if out.stdout.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&out.stdout).unwrap()
        }
    };
    call("memory", "init", &[]);
    call("memory", "alias", &["alpha", "one"]);
    call("memory", "persona", &["one", "enable"]);
    for revision in ["1", "2"] {
        call(
            "memory",
            "persona",
            &["one", "feedback", revision, "detail", "brief", "positive"],
        );
    }
    let checkpoint = || call("memory", "persona", &["alpha", "checkpoint"]);
    assert!(checkpoint().is_null());
    let rules = json!({"rules":[
        {"id":"sleep","trigger":{"kind":"schedule","at_ms":1},
         "action":{"kind":"dream","host":"alpha"},"budget":1},
        {"id":"usage","trigger":{"kind":"schedule","at_ms":1},
         "action":{"kind":"stats","model":"small"},"budget":1}
    ]});
    let path = root.join("proactive.json");
    fs::write(&path, rules.to_string()).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    let tick = || call("proactive", "tick", &[]);
    assert_eq!(tick()["status"], "consolidated");
    let saved = checkpoint();
    assert_eq!(saved["revision"], 3);
    assert_eq!(saved["suggestions"]["detail"], "brief");
    assert!(saved.get("reflection").is_none());
    assert_eq!(tick()["status"], "unavailable");
    let inbox = call("proactive", "inbox", &[]);
    let notes = inbox["notifications"].as_array().unwrap();
    assert_eq!(notes.len(), 2);
    assert_eq!(notes[0]["rule"], "sleep");
    assert_eq!(notes[0]["outcome"], "consolidated");
    assert_eq!(notes[1]["rule"], "usage");
    assert_eq!(notes[1]["outcome"], "unavailable");
    assert!(notes[1]["report"].is_null());
    assert!(!inbox.to_string().contains("brief"));
    let calls: i64 = rusqlite::Connection::open(root.join("jarvis.sqlite3"))
        .unwrap()
        .query_row("SELECT count(*) FROM inference_budget", [], |r| r.get(0))
        .unwrap();
    assert_eq!(calls, 0);
    fs::remove_dir_all(root).unwrap();
}
