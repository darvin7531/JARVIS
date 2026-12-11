use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{DataClass, ToolRequest};
use serde_json::json;
use std::{
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

#[test]
fn observation_selects_a_second_broker_read_before_verified_claim() {
    let long = format!("{}hidden-tail", "x".repeat(2048));
    let exact = "x".repeat(2048);
    for (case, value, max_steps) in [
        ("match", "ready", 3),
        ("other", "other", 3),
        ("budget", "ready", 2),
        ("outside", "ready", 3),
        ("hidden", long.as_str(), 3),
        ("visible", long.as_str(), 3),
        ("exact", exact.as_str(), 3),
    ] {
        let root = std::env::temp_dir().join(format!("r07-multi-{}-{case}", std::process::id()));
        let mut store = SqliteStore::create(&root).unwrap();
        store
            .create_task(
                &Task {
                    id: "task".into(),
                    version: 1,
                    title: "test".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        store.initialize_tool_budget(3).unwrap();
        let expiry = SystemTime::now() + Duration::from_secs(300);
        let read = ToolRequest {
            tool: "read".into(),
            action: "read".into(),
            resource: "mock/item".into(),
            data_class: DataClass::Public,
            arguments: json!({"text":""}),
        };
        for id in ["first", "second", "verify"] {
            store
                .issue_tool_approval(id, "task", 1, &read, expiry)
                .unwrap();
        }
        drop(store);
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        db.execute(
            "INSERT INTO mock_state(resource,value,data_class) VALUES ('mock/item',?1,'public')",
            [value],
        )
        .unwrap();
        drop(db);
        let owner = json!({"store":root,"task":"task","revision":1,"approval":"first","additional_approvals":["second"],"read_approval":"verify","resource":"mock/item","data_class":"public","permitted_text":"","expected":"","expires_unix":expiry.duration_since(UNIX_EPOCH).unwrap().as_secs(),"mode":"observe","context":"Observe and verify.","max_steps":max_steps});
        let mut second = serde_json::to_value(&read).unwrap();
        if case == "outside" {
            second["resource"] = json!("mock/other");
        }
        let equals = match case {
            "hidden" => value,
            "visible" => &value[..2048],
            "exact" => value,
            _ => "ready",
        };
        let claim = if case == "exact" { value } else { "ready" };
        let script = json!([{"kind":"tool","request":read},{"kind":"if_observed","equals":equals,"then":{"kind":"tool","request":second},"else":{"kind":"claim","value":"other"}},{"kind":"claim","value":claim}]);
        let owner_path = root.join("owner.json");
        let script_path = root.join("script.json");
        std::fs::write(&owner_path, owner.to_string()).unwrap();
        std::fs::write(&script_path, script.to_string()).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["agent", "--owner"])
            .arg(&owner_path)
            .arg("--mock-response")
            .arg(&script_path)
            .output()
            .unwrap();
        assert_eq!(
            output.status.success(),
            matches!(case, "match" | "other" | "exact"),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let state: (i64, i64, i64) = db.query_row("SELECT steps,pending,(SELECT used FROM tool_budget) FROM agent_runtime WHERE task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(
            state,
            match case {
                "match" | "exact" => (3, 0, 3),
                "other" => (2, 0, 2),
                "outside" | "hidden" | "visible" => (2, 1, 1),
                _ => (2, 1, 2),
            }
        );
        let verified: i64 = db
            .query_row(
                "SELECT count(*) FROM tool_executions WHERE approval_id='verify' AND pending=0",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            verified,
            i64::from(matches!(case, "match" | "other" | "exact"))
        );
        if case == "match" {
            let third: i64 = db.query_row("SELECT count(*) FROM events WHERE event LIKE '%\"status\":\"mock_decision\"%' AND event LIKE '%\"step\":3%'", [], |r| r.get(0)).unwrap();
            assert_eq!(third, 1);
        }
        if case == "budget" {
            let retry = Command::new(env!("CARGO_BIN_EXE_jarvis"))
                .args(["agent", "--owner"])
                .arg(&owner_path)
                .arg("--mock-response")
                .arg(&script_path)
                .output()
                .unwrap();
            assert!(!retry.status.success());
            let used: i64 = db
                .query_row("SELECT used FROM tool_budget", [], |r| r.get(0))
                .unwrap();
            assert_eq!(used, 2);
        }
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }
}
