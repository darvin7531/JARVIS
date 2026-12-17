use serde_json::{json, Value};
use std::process::Command;

#[test]
fn preferences_require_consent_and_owner_resolution_across_restarts() {
    let root = std::env::temp_dir().join(format!("jarvis-persona-{}", std::process::id()));
    let call = |action: &str, args: &[&str], ok: bool| {
        let out = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["memory", action])
            .arg(&root)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.success(), ok, "{args:?}: {out:?}");
        if ok && !out.stdout.is_empty() {
            serde_json::from_slice::<Value>(&out.stdout).unwrap()
        } else {
            Value::Null
        }
    };
    call("init", &[], true);
    call("alias", &["alpha", "one"], true);
    call("alias", &["beta", "two"], true);
    let run = |args: &[&str]| call("persona", &[&["one"][..], args].concat(), true);
    assert_eq!(run(&["show"])["enabled"], false);
    call("persona", &["one", "set", "0", "detail", "brief"], false);
    run(&["enable"]);
    call("persona", &["one", "set", "1", "policy", "allow"], false);
    run(&["feedback", "1", "detail", "brief", "positive"]);
    assert_eq!(run(&["consolidate"])["suggestions"], json!({}));
    run(&["feedback", "2", "detail", "brief", "positive"]);
    let report = run(&["consolidate"]);
    assert_eq!(report["suggestions"]["detail"], "brief");
    assert_eq!(run(&["consolidate"]), report);
    assert_eq!(run(&["context"])["preferences"], json!({}));
    run(&["set", "3", "detail", "brief"]);
    let context = call("persona", &["alpha", "context"], true);
    assert_eq!(context["preferences"]["detail"], "brief");
    assert_eq!(call("persona", &["two", "context"], true), Value::Null);
    let current = run(&["context", "detail", "detailed"]);
    assert_eq!(current["preferences"]["detail"], "detailed");
    assert_eq!(run(&["context"]), context);
    run(&["feedback", "4", "detail", "brief", "negative"]);
    assert_eq!(run(&["context"])["preferences"], json!({}));
    assert_eq!(run(&["consolidate"])["conflicts"], json!(["detail"]));
    call("persona", &["one", "set", "4", "detail", "brief"], false);
    run(&["set", "5", "detail", "detailed"]);
    assert_eq!(run(&["consolidate"])["conflicts"], json!([]));
    assert_eq!(run(&["context"])["preferences"]["detail"], "detailed");
    run(&["disable"]);
    assert_eq!(run(&["context"]), Value::Null);
    run(&["enable"]);
    assert_eq!(run(&["context"])["preferences"], json!({}));
    call("persona", &["one", "set", "1", "detail", "brief"], false);
    std::fs::remove_dir_all(root).unwrap();
}
