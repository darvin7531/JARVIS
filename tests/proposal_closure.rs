use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{DataClass, Scope, TaskContract, ToolRequest};
use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[test]
fn owner_closes_denied_or_expired_parked_proposal_after_restart() {
    for case in ["denied", "expired", "pending", "uncertain"] {
        let dir = std::env::temp_dir().join(format!(
            "jarvis-proposal-close-{}-{case}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let workspace = dir.join("store");
        let mut store = SqliteStore::create(&workspace).unwrap();
        store
            .create_task(
                &Task {
                    id: "task".into(),
                    version: 1,
                    title: "task".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        store.enqueue_task("task", "mock/item").unwrap();
        let claim = store.claim_task_identity("task").unwrap().unwrap();
        assert!(store
            .agent_step_with_claim("task", 1, 2, 2, Some(&claim))
            .unwrap());
        let contract = TaskContract {
            scopes: vec![Scope::Write],
            tool: "write".into(),
            action: "write".into(),
            resource: "mock/item".into(),
            denied_resources: vec![],
            data_class: DataClass::Public,
            permitted_text: "hello".into(),
            expires_at: SystemTime::now() + Duration::from_secs(300),
        };
        let request = ToolRequest {
            tool: "write".into(),
            action: "write".into(),
            resource: "mock/item".into(),
            data_class: DataClass::Public,
            arguments: serde_json::json!({"text":"hello"}),
        };
        let expires = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 120;
        store
            .park_claimed_proposal(
                "proposal",
                "task",
                1,
                &request,
                &contract,
                &[0; 32],
                expires,
                &claim,
                &AtomicBool::new(false),
            )
            .unwrap();
        if case == "denied" || case == "uncertain" {
            let proposal = store.tool_proposal("proposal").unwrap().unwrap();
            store.decide_tool_proposal(&proposal, false).unwrap();
        }
        drop(store);
        let db = rusqlite::Connection::open(workspace.join("jarvis.sqlite3")).unwrap();
        if case == "expired" {
            db.execute("UPDATE tool_proposals SET expires=1", [])
                .unwrap();
        }
        if case == "uncertain" {
            db.execute(
                "INSERT INTO inference_budget (tokens,pending) VALUES (1,1)",
                [],
            )
            .unwrap();
        }
        drop(db);
        let input = dir.join("input.json");
        std::fs::write(&input, serde_json::json!({"operation":"proposal_close", "store":workspace, "proposal":"proposal", "evidence":"owner inspected"}).to_string()).unwrap();
        for (answer, expected) in [
            ("no\n", false),
            ("reconcile\n", case == "denied" || case == "expired"),
            ("reconcile\n", false),
        ] {
            let mut child = Command::new(env!("CARGO_BIN_EXE_jarvis"))
                .args(["agent", "reconcile", "--input"])
                .arg(&input)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            child
                .stdin
                .take()
                .unwrap()
                .write_all(answer.as_bytes())
                .unwrap();
            assert_eq!(
                child.wait_with_output().unwrap().status.success(),
                expected,
                "{case}"
            );
        }
        let mut store = SqliteStore::open(&workspace).unwrap();
        assert!(!store.claim_task("task").unwrap());
        drop(store);
        let db = rusqlite::Connection::open(workspace.join("jarvis.sqlite3")).unwrap();
        let (state, closed, audits): (String, i64, i64) = db.query_row("SELECT q.state, r.closed, (SELECT count(*) FROM events WHERE task_id='task' AND json_valid(event) AND json_extract(event,'$.type')='proposal_closed' AND json_extract(event,'$.proposal')='proposal' AND json_extract(event,'$.evidence')='owner inspected') FROM task_queue q JOIN agent_runtime r ON r.task_id=q.task_id WHERE q.task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        if case == "denied" || case == "expired" {
            assert_eq!((state.as_str(), closed, audits), ("closed", 1, 1));
        } else {
            assert_eq!((state.as_str(), closed, audits), ("waiting_approval", 0, 0));
        }
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
