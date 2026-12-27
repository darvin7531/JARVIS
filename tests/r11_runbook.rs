use jarvis::storage::SqliteStore;
use rusqlite::Connection;
use serde_json::{json, Value};
use std::fs::{self, File};
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn private(path: &Path, value: &Value) {
    fs::write(path, value.to_string()).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
}

fn jarvis() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_jarvis"));
    cmd.env_remove("JARVIS_EXECUTOR_SOCKET")
        .env_remove("JARVIS_EXECUTOR_UID")
        .env_remove("JARVIS_VERIFIER_FILE");
    cmd
}

#[test]
fn scheduled_runbook_uses_only_the_approved_snapshot_and_never_replays() {
    for case in [
        "fresh",
        "finished",
        "changed",
        "limit",
        "unapproved",
        "busy",
        "symlink",
        "permissions",
        "alias",
    ] {
        let root = std::env::temp_dir().join(format!("runbook-{case}-{}", std::process::id()));
        let mut store = SqliteStore::create(&root).unwrap();
        store.initialize_tool_budget(8).unwrap();
        let db = Connection::open(root.join("jarvis.sqlite3")).unwrap();
        db.execute(
            "INSERT INTO mock_state VALUES ('mock/api','ready','public')",
            [],
        )
        .unwrap();
        let expires = SystemTime::now() + Duration::from_secs(300);
        let mut owner = json!({
            "store":root,"id":"diag","expires_unix":expires.duration_since(UNIX_EPOCH).unwrap().as_secs(),
            "max_calls":2,"max_bytes":64,
            "children":[{"id":"api","resource":"mock/api","expected":"ready"}]
        });
        if case == "limit" {
            owner["max_calls"] = json!(3);
        }
        let request = json!({"tool":"read","action":"read","resource":"mock/api",
            "data_class":"public","arguments":{"text":""}});
        let owner_path = root.join("diag.owner.json");
        let plan_path = root.join("diag.plan.json");
        private(&owner_path, &owner);
        let plan = json!({"waves":[[{"id":"api","request":request}]]});
        private(&plan_path, &plan);
        let workflow = |action: &str| {
            let out = jarvis()
                .args(["workflow", action, "--owner"])
                .arg(&owner_path)
                .arg("--plan")
                .arg(&plan_path)
                .output()
                .unwrap();
            assert!(out.status.success(), "{out:?}");
        };
        workflow("prepare");
        let request = serde_json::from_value(request).unwrap();
        for phase in ["read", "verify"] {
            if case == "unapproved" && phase == "verify" {
                continue;
            }
            store
                .issue_tool_approval(
                    &format!("wf:diag:api:1:{phase}"),
                    "wf:diag:api",
                    1,
                    &request,
                    expires,
                )
                .unwrap();
        }
        let parent = store.task("wf:diag").unwrap().unwrap();
        let lock = File::open(&root).unwrap();
        match case {
            "changed" => {
                owner["children"][0]["expected"] = json!("changed");
                private(&owner_path, &owner);
            }
            "finished" => workflow("run"),
            "busy" => lock.try_lock().unwrap(),
            "symlink" => {
                fs::rename(&plan_path, root.join("plan")).unwrap();
                symlink("plan", &plan_path).unwrap();
            }
            "permissions" => {
                fs::set_permissions(&owner_path, fs::Permissions::from_mode(0o644)).unwrap();
            }
            "alias" => {
                fs::rename(&owner_path, root.join("other.owner.json")).unwrap();
                fs::rename(&plan_path, root.join("other.plan.json")).unwrap();
            }
            _ => {}
        }
        let id = if case == "alias" { "other" } else { "diag" };
        private(
            &root.join("proactive.json"),
            &json!({"rules":[{"id":"check","trigger":{"kind":"schedule","at_ms":1},
                "action":{"kind":"runbook","id":id,"max_calls":2},"budget":1}]}),
        );
        let proactive = |action: &str| -> Value {
            let out = jarvis()
                .args(["proactive", action])
                .arg(&root)
                .output()
                .unwrap();
            assert!(out.status.success(), "{case}: {out:?}");
            serde_json::from_slice(&out.stdout).unwrap()
        };
        proactive("tick");
        proactive("tick");
        let inbox = proactive("inbox");
        let notifications = inbox["notifications"].as_array().unwrap();
        assert_eq!(notifications.len(), 1, "{case}: {inbox}");
        assert_eq!(notifications[0]["rule"], "check");
        let outcome = notifications[0]["outcome"].as_str().unwrap();
        let success = matches!(case, "fresh" | "finished");
        assert_eq!(outcome == "verified", success, "{case}: {inbox}");
        let counts: (i64, i64, i64) = db
            .query_row(
                "SELECT (SELECT used FROM tool_budget), (SELECT sum(consumed) FROM tool_approvals),
                 (SELECT count(*) FROM tool_executions)",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        if success {
            assert_eq!(counts, (2, 2, 2));
            assert_eq!(store.task("wf:diag").unwrap().unwrap().version, 2);
        } else {
            assert_eq!(counts, (0, 0, 0), "{case}");
            assert_eq!(store.task("wf:diag").unwrap().unwrap(), parent);
            assert_eq!(
                store.queue_inspect("wf:diag:api").unwrap().unwrap(),
                ("waiting_event".into(), Some(1))
            );
        }
        drop(lock);
        drop(db);
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }
}
