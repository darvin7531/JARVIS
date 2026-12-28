use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};

struct Store(PathBuf);

impl Store {
    fn new(label: &str) -> Self {
        let root = std::env::temp_dir().join(format!("r14-{label}-{}", std::process::id()));
        let store = Self(root);
        store.memory("init", &[]);
        store.memory("alias", &["alpha", "Дом"]);
        store
    }

    fn memory(&self, action: &str, args: &[&str]) -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["memory", action])
            .arg(&self.0)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        if out.stdout.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&out.stdout).unwrap()
        }
    }

    fn center(&self, input: &str) -> String {
        let mut child = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .arg("center")
            .arg(&self.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        writeln!(child.stdin.take().unwrap(), "n\n{input}\nq").unwrap();
        let out = child.wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn file(&self, name: &str, value: Value) {
        let file = fs::File::options()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(self.0.join(name))
            .unwrap();
        serde_json::to_writer(file, &value).unwrap();
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn notes_stay_scoped_and_edits_and_deletion_require_the_reviewed_revision() {
    let store = Store::new("notes");
    let notes = || store.memory("export", &["alpha", "0"]);
    store.center("дом\n+\nне сохранять\n");
    assert_eq!(notes(), json!([]));
    store.center("дом\n+\nПрокси \u{202e}Caddy\npublic");
    let first = notes();
    assert_eq!(first[0]["text"], "Прокси \u{202e}Caddy");
    assert_eq!(first[0]["classification"], "public");
    let found = store.center("alpha\n/\nПрокси");
    assert!(found.contains("Caddy") && !found.contains('\u{202e}'));
    let other = store.center("+beta\nl");
    assert!(other.contains("Нет записей") && !other.contains("Caddy"));
    assert_eq!(store.memory("export", &["beta", "0"]), json!([]));
    store.center("beta\ne\n1\n1\nчужая правка\npublic");
    assert_eq!(notes(), first);
    store.center("Дом\ne\n1\n1\nTraefik\npublic");
    let edited = notes();
    assert_eq!(edited[0]["text"], "Traefik");
    assert_eq!(edited[0]["revision"], 2);
    assert_eq!(edited[0]["corrected"], true);
    assert_eq!(edited[0]["source"], first[0]["source"]);
    assert_eq!(edited[0]["expires_at"], first[0]["expires_at"]);
    store.center("alpha\ne\n1\n1\nустарело\npublic");
    store.center("alpha\nd\n1\n1\ndelete");
    store.center("alpha\nd\n1\n2\n");
    assert_eq!(notes(), edited);
    store.center("alpha\nd\n1\n2\ndelete");
    assert_eq!(notes(), json!([]));
}

#[test]
fn profile_requires_consent_and_rejects_stale_preferences() {
    let store = Store::new("profile");
    let context = || store.memory("persona", &["alpha", "context"]);
    store.center("Дом\np\nset\n0\nlanguage\nru");
    assert!(context().is_null());
    store.center("Дом\np\non");
    store.center("Дом\np\nset\n1\nlanguage\nru");
    store.center("Дом\np\nset\n1\nlanguage\nen");
    assert_eq!(context()["preferences"], json!({"language":"ru"}));
    store.center("Дом\np\nforget\n2\nlanguage");
    assert_eq!(context()["preferences"], json!({}));
    store.center("Дом\np\noff\nclear");
    assert!(context().is_null());
}

#[test]
fn guide_review_is_separate_from_activation_and_revocation_is_final() {
    let store = Store::new("guide");
    store.file(
        "guide.json",
        json!({"plugin":"recall", "SKILL.md":"---\nname: lookup\ndescription: Find\n---\nReview notes"}),
    );
    std::os::unix::fs::symlink("guide.json", store.0.join("link.json")).unwrap();
    store.center("Дом\ns\ndraft\nlink.json");
    assert_eq!(store.memory("list", &["alpha"]), json!([]));
    store.center("Дом\ns\ndraft\nguide.json");
    let list = || store.memory("list", &["alpha"]);
    let draft = list();
    let pin = draft[0]["digest"].as_str().unwrap();
    let skill = |op: &str, answer: &str| store.center(&format!("Дом\ns\n{op}\n{pin}\n{answer}"));
    assert!(skill("show", "").contains("Review notes"));
    skill("activate", "activate");
    assert_eq!(list()[0]["state"], "draft");
    skill("test", "");
    skill("approve", "");
    assert_eq!(list()[0]["state"], "tested");
    skill("approve", "approve");
    skill("activate", "activate");
    assert_eq!(list()[0]["state"], "active");
    skill("disable", "disable");
    assert_eq!(list()[0]["state"], "approved");
    skill("revoke", "revoke");
    skill("activate", "activate");
    assert_eq!(list()[0]["state"], "revoked");
}

#[test]
fn formula_needs_an_explicit_grant_bound_to_the_owner_checks() {
    let store = Store::new("plugin");
    store.file(
        "offset.json",
        json!({"plugin":"formula-v1", "SKILL.md":"---\nname: offset\ndescription: Calibrate\n---\nx 5 sub",
            "manifest":{"id":"offset","version":1,"host":"alpha","abi":"formula-v1",
            "artifact_sha256":format!("{:x}", Sha256::digest(b"x 5 sub")),
            "source":"SKILL.md","provenance":"owner-local","dependencies":[],
            "tool_id":"skill.offset","entrypoint":"eval(i64)->i64","requested":["run-public"],
            "data_class":"public","limits":{"bytes":1024,"instructions":64,"stack":16,"timeout_ms":2000},
            "state":"stateless","tests":"owner-v1"}}),
    );
    store.file("checks.json", json!([[0, -5], [8, 3]]));
    let draft = store.center("alpha\ns\ndraft\noffset.json");
    assert!(draft.contains("Песочница formula-v1: доступна"));
    let list = store.memory("list", &["alpha"]);
    let pin = list[0]["digest"].as_str().unwrap();
    let view = || store.memory("manifest", &["alpha", pin]);
    let plugin = |op: &str, answer: &str| store.center(&format!("alpha\ns\n{op}\n{pin}\n{answer}"));
    plugin("check", "checks.json");
    let tested = view();
    let proof = tested["checks_sha256"].as_str().unwrap();
    assert!(plugin("manifest", "").contains(proof));
    plugin("approve", "approve");
    plugin("grant", &format!("{pin}\ngrant"));
    plugin("activate", "activate");
    assert!(!plugin("run", "8").contains("value: 3"));
    assert_eq!(view()["state"], "approved");
    assert_eq!(view()["granted"], json!([]));
    plugin("grant", &format!("{proof}\ngrant"));
    plugin("activate", "activate");
    assert!(plugin("run", "8").contains("value: 3"));
    assert_eq!(store.memory("run", &["alpha", pin, "8"])["value"], 3);
    plugin("ungrant", "ungrant");
    assert!(!plugin("run", "8").contains("value: 3"));
    assert_eq!(view()["state"], "approved");
    assert_eq!(view()["granted"], json!([]));
    plugin("revoke", "revoke");
    plugin("remove", "remove");
    assert_eq!(store.memory("list", &["alpha"]), json!([]));
}
