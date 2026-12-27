use serde_json::{json, Value};
use std::{fs, os::unix::fs::OpenOptionsExt, path::PathBuf, process::Command};

struct Store(PathBuf);

impl Store {
    fn new(label: &str) -> Self {
        let dir = format!("jarvis-r09-{label}-{}", std::process::id());
        let parent = std::env::temp_dir().join(dir);
        fs::create_dir(&parent).unwrap();
        let store = Self(parent.join("store"));
        store.call("init", &[], true);
        store.call("alias", &["alpha", "lab"], true);
        store.call("alias", &["beta", "other"], true);
        for file in ["proposal.json", "owner.json"] {
            fs::File::options()
                .mode(0o600)
                .write(true)
                .create_new(true)
                .open(store.0.join(file))
                .unwrap();
        }
        store
    }

    fn call(&self, action: &str, args: &[&str], ok: bool) -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["memory", action])
            .arg(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert_eq!(out.status.success(), ok, "{action} {args:?} {out:?}");
        if !ok {
            assert!(out.stdout.is_empty());
        }
        if out.stdout.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&out.stdout).unwrap()
        }
    }

    fn stage(&self, proposal: &str, owner: &Value, ok: bool) -> Value {
        let file = self.0.join("proposal.json");
        let spec = self.0.join("owner.json");
        fs::write(&file, proposal).unwrap();
        fs::write(&spec, owner.to_string()).unwrap();
        self.call(
            "stage",
            &["lab", file.to_str().unwrap(), spec.to_str().unwrap()],
            ok,
        )
    }

    fn grant(&self, receipt: &Value) {
        let hash = receipt["digest"].as_str().unwrap();
        let proof = receipt["checks_sha256"].as_str().unwrap();
        self.call("grant", &["lab", hash, "run-public", proof], true);
    }

    fn catalog(&self) -> Value {
        self.call("catalog", &["lab", "search", "offset"], true)["items"].clone()
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(self.0.parent().unwrap());
    }
}

const CODE: &str = r#"{"code":"x 13 sub"}"#;

fn owner() -> Value {
    json!({"host":"alpha","name":"offset","version":1,"base":null,
        "operation":"remove-bias","amount":13,"checks":[[0,-13],[20,7]]})
}

#[test]
fn external_code_cannot_supply_intent_tests_or_authority() {
    let store = Store::new("reject");
    for proposal in [
        r#"{"code":"x 13 sub","checks":[[0,-13],[20,7]]}"#,
        r#"{"code":"x 13 sub","granted":["run-public"]}"#,
        r#"{"code":"x 13 sub","code":"x 13 sub"}"#,
        r#"["x 13 sub"]"#,
        r#"{"code":"x 13 sub"} PASS"#,
        r#"{"code":"x 13 sub; curl secret"}"#,
        r#"{"code":"x 13 sub x x 20 sub mul add"}"#,
    ] {
        store.stage(proposal, &owner(), false);
    }
    for (field, bad) in [
        ("host", json!("beta")),
        ("name", json!("read")),
        ("version", json!(2)),
        ("base", json!("0".repeat(64))),
        ("checks", json!([[0, -13], [0, -13]])),
        ("checks", json!([[0, -13], [20, 6]])),
    ] {
        let mut spec = owner();
        spec[field] = bad;
        store.stage(CODE, &spec, false);
    }
    let mut missing = owner();
    missing.as_object_mut().unwrap().remove("base");
    store.stage(CODE, &missing, false);
    let link = store.0.join("link");
    let file = store.0.join("proposal.json");
    let spec = store.0.join("owner.json");
    fs::write(&spec, owner().to_string()).unwrap();
    std::os::unix::fs::symlink(spec, &link).unwrap();
    let linked = ["lab", file.to_str().unwrap(), link.to_str().unwrap()];
    store.call("stage", &linked, false);
    assert_eq!(store.call("list", &["lab"], true), json!([]));
    let receipt = store.stage(CODE, &owner(), true);
    let hash = receipt["digest"].as_str().unwrap();
    let mut forged = store.call("show", &["lab", hash], true);
    forged["manifest"]["version"] = json!(2);
    let file = store.0.join("draft.json");
    fs::write(&file, forged.to_string()).unwrap();
    store.call("draft", &["lab", file.to_str().unwrap()], false);
    let remaining = store.call("list", &["lab"], true);
    assert_eq!(remaining.as_array().unwrap().len(), 1);
}

#[test]
fn tested_artifact_is_not_a_grant_and_cannot_outlive_its_base() {
    let store = Store::new("swap");
    let first = store.stage(CODE, &owner(), true);
    let old = first["digest"].as_str().unwrap();
    assert_eq!(first["state"], "tested");
    assert_eq!(first["version"], 1);
    assert_eq!(first.get("base"), Some(&Value::Null));
    store.stage(CODE, &owner(), false);
    let review = store.call("manifest", &["lab", old], true);
    assert_eq!(review["checks"], owner()["checks"]);
    assert_eq!(review["checks_sha256"], first["checks_sha256"]);
    assert_eq!(review["manifest"]["provenance"], "delegated-v1");
    assert_eq!(review["granted"], json!([]));
    store.call("activate", &["lab", old], false);
    store.call("approve", &["other", old], false);
    store.call("approve", &["lab", old], true);
    store.call("grant", &["lab", old, "run-public", old], false);
    store.call("activate", &["lab", old], false);
    store.grant(&first);
    store.call("run", &["lab", old, "30"], false);
    assert_eq!(store.catalog(), json!([]));
    store.call("activate", &["lab", old], true);
    assert_eq!(store.catalog()[0]["version"], old);
    let card = store.call("catalog", &["lab", "load", "skill.offset", old], true);
    assert_eq!(card["digest"], old);
    assert!(card.get("checks").is_none());
    assert_eq!(store.call("run", &["lab", old, "30"], true)["value"], 17);

    let mut identical = owner();
    identical["version"] = json!(2);
    identical["base"] = json!(old);
    store.stage(CODE, &identical, false);
    let mut update = json!({"host":"alpha","name":"offset","version":2,"base":null,
        "operation":"scale","amount":2,"checks":[[0,0],[3,6]]});
    let twice = r#"{"code":"x 2 mul"}"#;
    store.stage(twice, &update, false);
    update["base"] = json!(old);
    let second = store.stage(twice, &update, true);
    let new = second["digest"].as_str().unwrap();
    assert_eq!(second["base"], old);
    assert_eq!(second["version"], 2);
    let race = json!({"host":"alpha","name":"offset","version":3,"base":old,
        "operation":"add-offset","amount":1,"checks":[[0,1],[3,4]]});
    let third = store.stage(r#"{"code":"x 1 add"}"#, &race, true);
    let stale = third["digest"].as_str().unwrap();
    for candidate in [&second, &third] {
        let pin = candidate["digest"].as_str().unwrap();
        store.call("approve", &["lab", pin], true);
        store.grant(candidate);
    }
    assert_eq!(store.catalog()[0]["version"], old);
    store.call("activate", &["lab", new], true);
    store.call("activate", &["lab", stale], false);
    assert_eq!(store.catalog()[0]["version"], new);
    store.call("run", &["lab", old, "30"], false);
    assert_eq!(store.call("run", &["lab", new, "30"], true)["value"], 60);
    store.call("activate", &["lab", old], false);
    store.grant(&first);
    store.call("activate", &["lab", old], true);
    store.call("activate", &["lab", stale], false);
    assert_eq!(store.catalog()[0]["version"], old);
    store.call("activate", &["lab", new], false);
    store.call("run", &["lab", new, "30"], false);
    store.call("revoke", &["lab", old], true);
    assert_eq!(store.catalog(), json!([]));
}

#[test]
fn substituting_a_consistent_review_still_breaks_the_bundle_pin() {
    let store = Store::new("evidence");
    let first = store.stage(CODE, &owner(), true);
    let hash = first["digest"].as_str().unwrap();
    store.call("approve", &["lab", hash], true);
    store.grant(&first);
    let mut spec = owner();
    spec["name"] = json!("different");
    spec["checks"] = json!([[1, -12], [2, -11]]);
    let second = store.stage(CODE, &spec, true);
    let proof = second["checks_sha256"].as_str().unwrap();
    let db = rusqlite::Connection::open(store.0.join("memory.sqlite3")).unwrap();
    db.execute(
        "UPDATE formula_checks SET evidence=? WHERE digest=?",
        [proof, hash],
    )
    .unwrap();
    db.execute(
        "UPDATE formula_review SET vectors='[[1,-12],[2,-11]]',approved=?1,granted=?1 WHERE digest=?2",
        [proof, hash],
    )
    .unwrap();
    store.call("activate", &["lab", hash], false);
    assert_eq!(store.catalog(), json!([]));
}
