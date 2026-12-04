use super::*;
use crate::tool_policy::{DataClass, ToolRequest};
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime};

// Synthetic checkpoint and pending rows isolate each SQL fence. The checkpoint
// binding is recomputed after injection so no snapshot mismatch masks the fence.
fn isolated_pending_fence(stage: &str, kind: &str) {
    let root = std::env::temp_dir().join(format!("resume-fence-{}-{stage}-{kind}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    store.create_task(&Task { id: "task".into(), version: 1, title: "test".into() }, "created", &[]).unwrap();
    store.initialize_tool_budget(3).unwrap();
    let expires = SystemTime::now() + Duration::from_secs(300);
    let cancelled = AtomicBool::new(false);
    let request = ToolRequest { tool: "read".into(), action: "read".into(), resource: "mock/item".into(), data_class: DataClass::Public, arguments: serde_json::json!({"text":""}) };
    store.issue_tool_approval("pending", "task", 1, &request, expires).unwrap();
    assert!(store.agent_step("task", 1, 2, 1).unwrap());
    let base = [42u8; 32];
    let bound = effective_mock_binding(&store.db, &base, true).unwrap();
    store.db.execute("INSERT INTO mock_observation_checkpoint(task_id,revision,binding,value) VALUES ('task',1,?1,'original')", params![bound.as_slice()]).unwrap();
    if stage == "take" {
        let snapshot = store.inspect_mock_resume("task", 1, &base, true).unwrap().unwrap();
        assert!(store.authorize_mock_resume("task", 1, &base, true, &snapshot, &cancelled, expires).unwrap());
    }
    if kind == "tool" {
        store.db.execute("INSERT INTO tool_executions(approval_id,pending) VALUES ('pending',1)", []).unwrap();
    } else {
        store.db.execute("INSERT INTO inference_budget(tokens,pending,task_id,revision) VALUES (10,1,'task',1)", []).unwrap();
    }
    let bound = effective_mock_binding(&store.db, &base, true).unwrap();
    store.db.execute("UPDATE mock_observation_checkpoint SET binding=?1 WHERE task_id='task'", params![bound.as_slice()]).unwrap();
    let snapshot = store.inspect_mock_resume("task", 1, &base, true).unwrap().unwrap();
    assert_eq!(snapshot["pending_tools"], i64::from(kind == "tool"));
    assert_eq!(snapshot["pending_inference"], i64::from(kind == "inference"));
    assert_eq!(snapshot["budget_used"], 0);
    assert_eq!(snapshot["budget_limit"], 3);
    assert_eq!(snapshot["authorized"], i64::from(stage == "take"));
    assert_eq!(snapshot["consumed"], 0);
    if stage == "authorize" {
        assert!(!store.authorize_mock_resume("task", 1, &base, true, &snapshot, &cancelled, expires).unwrap(), "pending {kind} must block authorization");
    } else {
        assert_eq!(store.take_mock_checkpoint("task", 1, &base, true, None, &cancelled, expires).unwrap(), None, "pending {kind} must block take");
    }
    assert_eq!(store.inspect_mock_resume("task", 1, &base, true).unwrap(), Some(snapshot));
    if kind == "tool" {
        store.db.execute("DELETE FROM tool_executions WHERE approval_id='pending'", []).unwrap();
    } else {
        store.db.execute("DELETE FROM inference_budget WHERE task_id='task' AND pending=1", []).unwrap();
    }
    let bound = effective_mock_binding(&store.db, &base, true).unwrap();
    store.db.execute("UPDATE mock_observation_checkpoint SET binding=?1 WHERE task_id='task'", params![bound.as_slice()]).unwrap();
    if stage == "authorize" {
        let snapshot = store.inspect_mock_resume("task", 1, &base, true).unwrap().unwrap();
        assert!(store.authorize_mock_resume("task", 1, &base, true, &snapshot, &cancelled, expires).unwrap(), "control must authorize without the pending intent");
    }
    assert_eq!(store.take_mock_checkpoint("task", 1, &base, true, None, &cancelled, expires).unwrap().as_deref(), Some("original"));
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn authorize_rejects_pending_tool_even_with_matching_snapshot() {
    isolated_pending_fence("authorize", "tool");
}

#[test]
fn authorize_rejects_pending_inference_even_with_matching_snapshot() {
    isolated_pending_fence("authorize", "inference");
}

#[test]
fn take_rejects_pending_tool_even_with_matching_snapshot() {
    isolated_pending_fence("take", "tool");
}

#[test]
fn take_rejects_pending_inference_even_with_matching_snapshot() {
    isolated_pending_fence("take", "inference");
}
