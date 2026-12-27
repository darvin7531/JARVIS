use jarvis::storage::{SqliteStore, Task};
use serde_json::{json, Value};
use std::{fs, process::Command};

#[test]
fn private_diagnostic_keeps_links_not_identifiers_across_restart() {
    let root = std::env::temp_dir().join(format!("jarvis-privacy-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    for id in ["case-a", "case-b"] {
        let task = Task {
            id: id.into(),
            version: 1,
            title: "diagnosis".into(),
        };
        store.create_task(&task, "created", &[]).unwrap();
    }
    let path = root.join("request");
    let run = |op: &str, body: &Value| {
        fs::write(&path, body.to_string()).unwrap();
        Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["privacy", op])
            .arg(&root)
            .arg(&path)
            .output()
            .unwrap()
    };
    let mut request = json!({
        "task":"case-a","revision":1,"session":"session","child":"analysis",
        "observations":[
            {"host":"alpha.internal","port":5432,"error":"refused","class":"internal",
             "evidence":"obs-3","password":"DO_NOT_COPY_843"},
            {"host":"alpha.internal","port":80,"error":"timeout","class":"internal",
             "evidence":"obs-4","authorization":"DO_NOT_COPY_843"}
        ]
    });
    let preview = |req: &Value| {
        let out = run("preview", req);
        assert!(out.status.success(), "{:?}", out.stderr);
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(!text.contains("alpha") && !text.contains("DO_NOT_COPY"));
        serde_json::from_str::<Value>(&text).unwrap()
    };
    let first = preview(&request);
    let rows = &first["observations"];
    assert_eq!(rows[0]["host"], rows[1]["host"]);
    assert_eq!(rows[0]["port"], 5432);
    assert_eq!(rows[0]["error"], "refused");
    assert_eq!(preview(&request)["observations"], *rows);
    let reply = json!({"task":"case-a","revision":1,"session":"session","child":"analysis",
        "request":first["request"],"host":rows[0]["host"],"action":"check_listener"});
    let resolved = run("resolve", &reply);
    assert!(resolved.status.success());
    let result: Value = serde_json::from_slice(&resolved.stdout).unwrap();
    assert_eq!(result["evidence"], "obs-3");
    assert_eq!(result["executed"], false);
    for (field, bad) in [
        ("session", json!("second")),
        ("child", json!("other")),
        ("action", json!("check_listener; write")),
        ("revision", json!(2)),
        ("host", json!("HOST_UNKNOWN")),
    ] {
        let mut invalid = reply.clone();
        invalid[field] = bad;
        assert!(!run("resolve", &invalid).status.success());
    }
    assert!(!run("send", &request).status.success());
    request["task"] = "case-b".into();
    assert_ne!(preview(&request)["observations"][0]["host"], rows[0]["host"]);
    request["observations"][0]["class"] = "sensitive".into();
    assert!(!run("preview", &request).status.success());
    request["observations"][0]["class"] = "internal".into();
    request["observations"][0]["attachment"] = "image".into();
    assert!(!run("preview", &request).status.success());
    assert!(run("revoke", &reply).status.success());
    assert!(!run("resolve", &reply).status.success());
    let state = fs::read(root.join("privacy.sqlite3")).unwrap();
    assert!(!state.windows(11).any(|s| s == b"DO_NOT_COPY"));
    fs::remove_dir_all(root).unwrap();
}
