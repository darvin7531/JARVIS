use jarvis::storage::SqliteStore;
use jarvis::tool_policy::{DataClass, Scope, TaskContract, ToolRequest};
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const BIN: &str = env!("CARGO_BIN_EXE_jarvis");
struct Workspace(PathBuf);

impl Workspace {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("r16-{label}-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&dir).unwrap();
        let setup = Command::new(BIN)
            .arg("setup")
            .arg(dir.join("root"))
            .output()
            .unwrap();
        assert!(setup.status.success(), "{setup:?}");
        fs::DirBuilder::new()
            .mode(0o700)
            .create(dir.join("secrets"))
            .unwrap();
        Self(dir)
    }

    fn root(&self) -> PathBuf {
        self.0.join("root")
    }

    fn call(&self, op: &str, data: Value, success: bool) -> Value {
        let mut child = Command::new(BIN)
            .arg("panel-api")
            .arg(self.root())
            .arg(self.0.join("secrets"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let input = json!({"op":op,"data":data});
        writeln!(child.stdin.take().unwrap(), "{input}").unwrap();
        let out = child.wait_with_output().unwrap();
        assert_eq!(out.status.success(), success, "{op}: {out:?}");
        let reply: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert!(!reply.to_string().contains("PRIVATE"));
        if success {
            reply.get("ok").unwrap().clone()
        } else {
            assert!(reply["error"].is_string());
            reply["error"].clone()
        }
    }

    fn ok(&self, op: &str, data: Value) -> Value {
        self.call(op, data, true)
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn new_workspace_summary_and_offline_maintenance() {
    let ws = Workspace::new("summary");
    let summary = || ws.ok("ctl.summary", json!({}));
    assert_eq!(summary(), json!({"tasks":[],"queue":[],"usage":{
        "tool":{"used":0,"limit":0},"inference":{"used":0,"limit":null}
    }}));
    let mut budget = json!({"kind":"tool","expected":0,"limit":3});
    ws.call("ctl.budget", budget.clone(), false);
    budget["offline"] = json!(true);
    ws.ok("ctl.budget", budget.clone());
    ws.call("ctl.budget", json!({"limit":4,"kind":"tool","expected":0,"offline":true}), false);
    assert_eq!(summary()["usage"]["tool"]["limit"], 3);
    ws.call("ctl.backup", json!({"offline":true,"path":"../PRIVATE"}), false);
    assert!(!ws.0.join("PRIVATE").exists());
    ws.ok("ctl.backup", json!({"offline":true}));
    let snapshot = SqliteStore::inspect(&ws.root().join("panel-backup")).unwrap();
    assert!(snapshot.restore_pending().unwrap());
    assert_eq!(snapshot.center_usage().unwrap(), summary()["usage"]);
    ws.call("ctl.backup", json!({"offline":true}), false);
    ws.call("ctl.restore", json!({}), false);
}

#[test]
fn reviewed_plan_and_public_proposal_are_exact_and_one_shot() {
    let ws = Workspace::new("approval");
    let root = ws.root();
    let expires_at = SystemTime::now() + Duration::from_secs(300);
    let expires = expires_at.duration_since(UNIX_EPOCH).unwrap().as_secs();
    let mut owner = json!({"store":root,"task":"job","revision":1,"approval":"PRIVATE",
        "read_approval":"PRIVATE-read","resource":"mock/item","mode":"write",
        "data_class":"public","permitted_text":"ok","expected":"ok",
        "context":"Write ok","expires_unix":expires});
    let file = root.join("owner.json");
    let writer = fs::File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&file)
        .unwrap();
    serde_json::to_writer(writer, &owner).unwrap();
    let worker = json!({"store":root,"owners":[{"owner":file,"config":root.join("models.json")}]});
    fs::write(root.join("worker.json"), worker.to_string()).unwrap();
    let key = json!({"id":"job","revision":1});
    let plan = ws.ok("ctl.plan", key.clone());
    ws.ok("ctl.create", json!({"id":"job","title":"Job","plan":plan}));
    let start = json!({"id":"job","revision":1,"plan":plan});
    owner["expected"] = json!("changed");
    fs::write(&file, owner.to_string()).unwrap();
    ws.call("ctl.start", start.clone(), false);
    owner["expected"] = json!("ok");
    fs::write(&file, owner.to_string()).unwrap();
    ws.ok("ctl.start", start);
    ws.ok("ctl.pause", key.clone());
    ws.call("ctl.resume", json!({"id":"job","revision":2}), false);
    ws.ok("ctl.resume", key);
    let mut db = SqliteStore::open(&root).unwrap();
    let claim = db.claim_task_identity("job").unwrap().unwrap();
    assert!(db.agent_step_with_claim("job", 1, 3, 1, Some(&claim)).unwrap());
    let request = ToolRequest {
        tool: "write".into(),
        action: "write".into(),
        resource: "mock/item".into(),
        data_class: DataClass::Public,
        arguments: json!({"text":"ok"}),
    };
    let contract = TaskContract {
        scopes: vec![Scope::Write],
        tool: request.tool.clone(),
        action: request.action.clone(),
        resource: request.resource.clone(),
        denied_resources: vec![],
        data_class: DataClass::Public,
        permitted_text: "ok".into(),
        expires_at,
    };
    let binding = serde_json::from_value(plan["binding"].clone()).unwrap();
    db.park_claimed_proposal(
        "p",
        "job",
        1,
        &request,
        &contract,
        &binding,
        expires as i64,
        &claim,
        &AtomicBool::new(false),
    )
    .unwrap();
    let mut decision = json!({"id":"job","revision":1,"proposal":"p"});
    let review = ws.ok("ctl.review", decision.clone());
    decision["review"] = review;
    decision["approve"] = json!(true);
    let mut forged = decision.clone();
    forged["review"]["request"] = json!("altered");
    ws.call("ctl.decide", forged, false);
    assert_eq!(db.tool_proposal("p").unwrap().unwrap().status, "pending");
    ws.ok("ctl.decide", decision.clone());
    ws.call("ctl.decide", decision, false);
    assert_eq!(db.center_tasks(0).unwrap()[0]["state"], "queued");
}

#[test]
fn scoped_notes_notifications_and_fixed_operations() {
    let ws = Workspace::new("controls");
    let host = json!({"host":"alpha"});
    ws.ok("ctl.register", host.clone());
    ws.ok("ctl.note.add", json!({"host":"alpha","text":"Caddy","public":true}));
    let mut note = ws.ok("ctl.notes", host.clone())[0].clone();
    note["text"] = json!("Traefik");
    note["public"] = json!(true);
    ws.ok("ctl.note.edit", note.clone());
    ws.call("ctl.note.delete", note, false);
    assert_eq!(ws.ok("ctl.notes", host.clone())[0]["text"], "Traefik");
    assert_eq!(ws.ok("ctl.skills", host)["skills"], json!([]));
    ws.call("ctl.skill.run", json!({"host":"--project"}), false);
    ws.call("ctl.tick", json!({}), false);
    ws.ok("ctl.rules.pause", json!({}));
    assert_eq!(ws.ok("ctl.inbox", json!({}))["paused"], true);
    ws.ok("ctl.rules.resume", json!({}));
    assert_eq!(ws.ok("ctl.inbox", json!({}))["paused"], false);
}
