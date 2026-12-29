use jarvis::storage::{SqliteStore, Task};
use jarvis::tool_policy::{DataClass, Scope, TaskContract, ToolRequest};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn contract() -> TaskContract {
    TaskContract {
        scopes: vec![Scope::Write],
        tool: "write".into(),
        action: "write".into(),
        resource: "mock/item".into(),
        denied_resources: vec![],
        data_class: DataClass::Public,
        permitted_text: "hello".into(),
        expires_at: SystemTime::now() + Duration::from_secs(300),
    }
}

fn request() -> ToolRequest {
    ToolRequest {
        tool: "write".into(),
        action: "write".into(),
        resource: "mock/item".into(),
        data_class: DataClass::Public,
        arguments: serde_json::json!({"text":"hello"}),
    }
}

#[test]
fn v24_approved_parked_proposal_does_not_reuse_legacy_approval() {
    use jarvis::tool_policy::Broker;
    use std::sync::atomic::AtomicBool;

    let dir = std::env::temp_dir().join(format!("jarvis-v24-parked-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut store = SqliteStore::create(&dir).unwrap();
    store
        .create_task(
            &Task {
                id: "task".into(),
                version: 1,
                title: "x".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    store.initialize_tool_budget(1).unwrap();
    store.enqueue_task("task", "mock/item").unwrap();
    let claim = store.claim_task_identity("task").unwrap().unwrap();
    assert!(store
        .agent_step_with_claim("task", 1, 2, 2, Some(&claim))
        .unwrap());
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
            &request(),
            &contract(),
            &[0; 32],
            expires,
            &claim,
            &AtomicBool::new(false),
        )
        .unwrap();
    let proposal = store.tool_proposal("proposal").unwrap().unwrap();
    store.decide_tool_proposal(&proposal, true).unwrap();
    drop(store);

    // v24 used the proposal ID as the matching approval ID and had no approval_id column.
    let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
    db.execute_batch("CREATE TEMP TABLE saved_tool_budget AS SELECT * FROM tool_budget; DROP TABLE tool_budget; CREATE TABLE tool_budget (id INTEGER PRIMARY KEY CHECK(id = 1), call_limit INTEGER NOT NULL CHECK(call_limit >= 0), used INTEGER NOT NULL DEFAULT 0 CHECK(used >= 0 AND used <= call_limit)); INSERT INTO tool_budget SELECT * FROM saved_tool_budget; DROP TABLE saved_tool_budget; DROP TABLE mock_observation_checkpoint; DROP TABLE diagnostic_grants; DROP TABLE agent_admission_guard; DROP TABLE task_restore_quarantine; UPDATE tool_approvals SET id='proposal' WHERE id=(SELECT approval_id FROM tool_proposals WHERE id='proposal'); ALTER TABLE tool_proposals DROP COLUMN approval_id; PRAGMA user_version=24;").unwrap();
    let legacy: (String, String, i64, String, i64, i64) = db.query_row("SELECT id, task_id, revision, request, expires, consumed FROM tool_approvals WHERE id='proposal'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))).unwrap();
    assert_eq!(
        legacy,
        (
            "proposal".into(),
            "task".into(),
            1,
            proposal.request,
            expires,
            0
        )
    );
    drop(db);

    for _ in 0..2 {
        let mut store = SqliteStore::open(&dir).unwrap();
        assert!(store.claim_task_identity("task").unwrap().is_none());
        assert!(store.claim_inference_task("task").unwrap().is_none());
        let saved = store.tool_proposal("proposal").unwrap().unwrap();
        assert_eq!(saved.status, "approved");
        assert!(store.decide_tool_proposal(&saved, true).is_err());
        let mut broker =
            Broker::with_approval(contract(), store, "proposal".into(), "task".into(), 1);
        assert!(broker.call(&request()).is_err());
        drop(broker);
        let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
        let state: (i64, String, Option<String>, i64, i64, i64, i64, i64) = db.query_row("SELECT (SELECT user_version FROM pragma_user_version), q.state, p.approval_id, (SELECT consumed FROM tool_approvals WHERE id='proposal'), (SELECT used FROM tool_budget), (SELECT count(*) FROM tool_executions), (SELECT count(*) FROM mock_state), (SELECT count(*) FROM task_resource_locks) FROM task_queue q JOIN tool_proposals p ON p.id=q.wait_key WHERE q.task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?))).unwrap();
        assert_eq!(state, (35, "queued".into(), None, 0, 0, 0, 0, 0));
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn proposal_survives_restart_and_decision_is_bound_and_single_use() {
    let dir = std::env::temp_dir().join(format!("jarvis-proposal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let expires = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 120;
    let mut store = SqliteStore::create(&dir).unwrap();
    let task = Task {
        id: "task".into(),
        version: 1,
        title: "title".into(),
    };
    store.create_task(&task, "created", &[]).unwrap();
    store
        .create_tool_proposal("one", "task", 1, &request(), &contract(), expires)
        .unwrap();
    drop(store);
    let mut store = SqliteStore::open(&dir).unwrap();
    let mut saved = store.tool_proposal("one").unwrap().unwrap();
    assert_eq!(saved.status, "pending");
    assert_eq!(saved.request, serde_json::to_string(&request()).unwrap());
    saved.contract.push('x');
    assert!(store.decide_tool_proposal(&saved, true).is_err());
    saved = store.tool_proposal("one").unwrap().unwrap();
    store.decide_tool_proposal(&saved, true).unwrap();
    assert!(store.decide_tool_proposal(&saved, true).is_err());
    store
        .create_tool_proposal("deny", "task", 1, &request(), &contract(), expires)
        .unwrap();
    let denied = store.tool_proposal("deny").unwrap().unwrap();
    store.decide_tool_proposal(&denied, false).unwrap();
    assert!(store.decide_tool_proposal(&denied, true).is_err());
    store
        .create_tool_proposal("stale", "task", 1, &request(), &contract(), expires)
        .unwrap();
    let stale = store.tool_proposal("stale").unwrap().unwrap();
    assert!(store
        .create_tool_proposal("one", "task", 1, &request(), &contract(), expires)
        .is_err());
    store
        .update_task(
            &Task {
                id: "task".into(),
                version: 2,
                title: "new".into(),
            },
            "revised",
        )
        .unwrap();
    assert!(store.decide_tool_proposal(&stale, true).is_err());
    assert!(store
        .create_tool_proposal("bad", "task", 1, &request(), &contract(), expires)
        .is_err());
    assert!(store
        .create_tool_proposal("expired", "task", 2, &request(), &contract(), 1)
        .is_err());
    let soon = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 2;
    store
        .create_tool_proposal("soon", "task", 2, &request(), &contract(), soon)
        .unwrap();
    let expiring = store.tool_proposal("soon").unwrap().unwrap();
    while SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs()
        < soon as u64
    {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(store.decide_tool_proposal(&expiring, true).is_err());
    store
        .create_tool_proposal(
            "pending-current",
            "task",
            2,
            &request(),
            &contract(),
            expires,
        )
        .unwrap();
    let backup = dir.join("backup");
    let _ = std::fs::remove_dir_all(&backup);
    store.backup(&backup).unwrap();
    let mut restored = SqliteStore::open(&backup).unwrap();
    // A restore quarantines authority; it must not invent an owner denial.
    // The historical approval and pending decision remain factual but unusable.
    assert_eq!(
        restored.tool_proposal("one").unwrap().unwrap().status,
        "approved"
    );
    assert_eq!(
        restored.tool_proposal("deny").unwrap().unwrap().status,
        "denied"
    );
    assert_eq!(
        restored.tool_proposal("stale").unwrap().unwrap().status,
        "pending"
    );
    let pending = restored.tool_proposal("pending-current").unwrap().unwrap();
    assert_eq!(pending.status, "pending");
    assert!(restored.decide_tool_proposal(&pending, true).is_err());
    assert!(restored.decide_tool_proposal(&pending, false).is_err());
    assert!(restored
        .create_tool_proposal("new", "task", 2, &request(), &contract(), expires)
        .is_err());
    restored
        .reconcile_restore_marker(0, 0, 0, "verified")
        .unwrap();
    assert!(restored.decide_tool_proposal(&pending, true).is_err());
    assert!(restored.decide_tool_proposal(&pending, false).is_err());
    assert!(restored.decide_tool_proposal(&stale, true).is_err());
    assert!(restored
        .create_tool_proposal("new", "task", 2, &request(), &contract(), expires)
        .is_err());
    drop(restored);
    let mut restored = SqliteStore::open(&backup).unwrap();
    assert_eq!(
        restored.tool_proposal("one").unwrap().unwrap().status,
        "approved"
    );
    assert_eq!(
        restored.tool_proposal("stale").unwrap().unwrap().status,
        "pending"
    );
    assert_eq!(
        restored.tool_proposal("deny").unwrap().unwrap().status,
        "denied"
    );
    assert!(restored.decide_tool_proposal(&pending, true).is_err());
    assert!(restored.decide_tool_proposal(&pending, false).is_err());
    restored
        .create_task(
            &Task {
                id: "fresh".into(),
                version: 1,
                title: "fresh".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    restored
        .create_tool_proposal(
            "fresh-proposal",
            "fresh",
            1,
            &request(),
            &contract(),
            expires,
        )
        .unwrap();
    let fresh = restored.tool_proposal("fresh-proposal").unwrap().unwrap();
    restored.decide_tool_proposal(&fresh, true).unwrap();
    drop(restored);
    std::fs::remove_dir_all(backup).unwrap();
    drop(store);
    let store = SqliteStore::open(&dir).unwrap();
    assert_eq!(
        store.tool_proposal("one").unwrap().unwrap().status,
        "approved"
    );
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn approved_parked_claim_rejects_unsafe_or_mismatched_state() {
    use std::sync::atomic::AtomicBool;
    let cases = [
        "UPDATE tool_proposals SET status='denied'",
        "UPDATE tool_proposals SET request='{}'",
        "UPDATE tool_proposals SET expires=1",
        "UPDATE tool_approvals SET expires=1",
        "UPDATE tool_approvals SET consumed=1",
        "UPDATE tool_approvals SET request='{}'",
        "UPDATE task_queue SET wait_request='{}'",
        "UPDATE task_queue SET deadline=1",
        "UPDATE tasks SET version=2",
        "UPDATE agent_runtime SET revision=2",
        "UPDATE agent_runtime SET pending=1",
        "UPDATE agent_runtime SET terminal=1",
        "UPDATE agent_runtime SET closed=1",
        "INSERT INTO tool_executions SELECT approval_id, 1 FROM tool_proposals WHERE id='proposal'",
        "INSERT INTO tool_executions SELECT approval_id, 0 FROM tool_proposals WHERE id='proposal'",
        "INSERT INTO inference_budget (tokens,pending) VALUES (1,1)",
        "INSERT INTO inference_budget (tokens,pending) VALUES (1,0)",
        "INSERT INTO agent_runtime SELECT task_id, 2, max_steps, max_failures, steps, failures, 0, 0, 0 FROM agent_runtime WHERE task_id='task'",
        "INSERT INTO tasks VALUES ('other',1,'x'); INSERT INTO agent_runtime VALUES ('other',1,2,2,1,0,0,0,0)",
    ];
    for (index, mutation) in cases.iter().enumerate() {
        let dir = std::env::temp_dir().join(format!(
            "jarvis-park-negative-{}-{index}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = SqliteStore::create(&dir).unwrap();
        store
            .create_task(
                &Task {
                    id: "task".into(),
                    version: 1,
                    title: "x".into(),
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
                &request(),
                &contract(),
                &[0; 32],
                expires,
                &claim,
                &AtomicBool::new(false),
            )
            .unwrap();
        let proposal = store.tool_proposal("proposal").unwrap().unwrap();
        store.decide_tool_proposal(&proposal, true).unwrap();
        drop(store);
        let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
        db.execute_batch(mutation).unwrap();
        drop(db);
        let mut store = SqliteStore::open(&dir).unwrap();
        assert!(
            !store.claim_task("task").unwrap(),
            "unsafe claim admitted: {mutation}"
        );
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn parked_claim_isolated_from_unsettled_inference() {
    use jarvis::tool_policy::Broker;
    use std::sync::atomic::AtomicBool;

    for case in [
        "different",
        "same",
        "legacy",
        "backup",
        "overbudget",
        "settled",
        "after_approval",
        "expired_approval",
    ] {
        let dir =
            std::env::temp_dir().join(format!("jarvis-park-cross-{}-{case}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = SqliteStore::create(&dir).unwrap();
        for id in ["parked", "uncertain"] {
            store
                .create_task(
                    &Task {
                        id: id.into(),
                        version: 1,
                        title: id.into(),
                    },
                    "created",
                    &[],
                )
                .unwrap();
        }
        store.set_task_capacity(2).unwrap();
        store.initialize_tool_budget(1).unwrap();
        store.enqueue_task("parked", "mock/item").unwrap();
        let claim = store.claim_task_identity("parked").unwrap().unwrap();
        assert!(store
            .agent_step_with_claim("parked", 1, 2, 2, Some(&claim))
            .unwrap());
        let expires = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64
            + 120;
        store
            .park_claimed_proposal(
                "proposal",
                "parked",
                1,
                &request(),
                &contract(),
                &[0; 32],
                expires,
                &claim,
                &AtomicBool::new(false),
            )
            .unwrap();
        if case == "different" {
            for paused in [false, true] {
                if paused {
                    store.queue_pause("parked", 1, "review").unwrap();
                }
                assert!(store.side_busy().unwrap());
                assert!(store
                    .reserve_side_tokens(100, 1, ("side:review", 1))
                    .unwrap()
                    .is_none());
            }
            store.queue_resume("parked", 1).unwrap();
        }
        let other_resource = if case == "same" {
            "mock/item"
        } else {
            "mock/other"
        };
        store.enqueue_task("uncertain", other_resource).unwrap();
        if matches!(case, "after_approval" | "expired_approval") {
            let proposal = store.tool_proposal("proposal").unwrap().unwrap();
            store.decide_tool_proposal(&proposal, true).unwrap();
            assert!(store.claim_inference_task("uncertain").unwrap().is_none());
            if case == "after_approval" {
                let id = store.reserve_tokens(100, 10).unwrap().unwrap();
                store.settle_tokens(id, 4).unwrap();
            } else {
                let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
                db.execute_batch(
                    "UPDATE tool_proposals SET expires=1; UPDATE tool_approvals SET expires=1;",
                )
                .unwrap();
            }
            drop(store);
            let mut store = SqliteStore::open(&dir).unwrap();
            assert!(store.claim_inference_task("parked").unwrap().is_none());
            let next = store.claim_inference_task("uncertain").unwrap();
            assert!(
                next.is_some(),
                "{case}: stale approval blocked another task"
            );
            assert!(store.recover_exited_worker(&next.unwrap()).unwrap());
            assert!(store.claim_inference_task("parked").unwrap().is_none());
            drop(store);
            std::fs::remove_dir_all(dir).unwrap();
            continue;
        }
        if case == "settled" {
            let id = store.reserve_tokens(100, 10).unwrap().unwrap();
            store.settle_tokens(id, 4).unwrap();
            let proposal = store.tool_proposal("proposal").unwrap().unwrap();
            assert!(store.decide_tool_proposal(&proposal, true).is_err());
            assert_eq!(store.tool_proposal("proposal").unwrap().unwrap(), proposal);
            store.decide_tool_proposal(&proposal, false).unwrap();
            assert!(!store.side_busy().unwrap());
            assert!(store.claim_inference_task("uncertain").unwrap().is_some());
            drop(store);
            std::fs::remove_dir_all(dir).unwrap();
            continue;
        }
        let uncertain_claim = store.claim_task_identity("uncertain").unwrap().unwrap();
        if case == "legacy" {
            store.reserve_tokens(100, 10).unwrap().unwrap();
        } else if case == "backup" {
            let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
            db.execute(
                "INSERT INTO inference_budget (id,tokens,pending) VALUES (-1,0,1)",
                [],
            )
            .unwrap();
        } else {
            store
                .reserve_tokens_with_claim(100, 10, Some(("uncertain", 1)), Some(&uncertain_claim))
                .unwrap()
                .unwrap();
        }
        let proposal = store.tool_proposal("proposal").unwrap().unwrap();
        store.decide_tool_proposal(&proposal, true).unwrap();
        if case == "different" {
            store
                .create_task(
                    &Task {
                        id: "foreground".into(),
                        version: 1,
                        title: "foreground".into(),
                    },
                    "created",
                    &[],
                )
                .unwrap();
            store.enqueue_task("foreground", "mock/foreground").unwrap();
            store.set_task_policy("foreground", None, true, 3).unwrap();
            assert!(store.claim_inference_task("foreground").unwrap().is_none());
        }
        drop(store);
        if case == "overbudget" {
            let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
            db.execute("UPDATE inference_budget SET tokens=101 WHERE pending=1", [])
                .unwrap();
        }
        let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
        let approval_id: String = db
            .query_row(
                "SELECT approval_id FROM tool_proposals WHERE id='proposal'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        drop(db);
        let mut store = SqliteStore::open(&dir).unwrap();
        assert!(
            store
                .reserve_tokens_for_task(100, 1, Some(("parked", 1)))
                .is_err(),
            "{case}: no fresh reservation"
        );
        let claim = store.claim_inference_task("parked").unwrap();
        if case == "different" {
            let mut broker =
                Broker::with_approval(contract(), store, approval_id, "parked".into(), 1)
                    .with_claim(claim.expect("independent parked claim"));
            assert_eq!(broker.call(&request()).unwrap(), "hello");
            assert!(broker.call(&request()).is_err());
            drop(broker);
        } else {
            assert!(claim.is_none(), "{case} must fail closed");
            drop(store);
        }
        let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
        let (value, consumed, used, executions, pending): (Option<String>, i64, i64, i64, i64) = db.query_row("SELECT (SELECT value FROM mock_state WHERE resource='mock/item'), (SELECT consumed FROM tool_approvals WHERE id=(SELECT approval_id FROM tool_proposals WHERE id='proposal')), (SELECT used FROM tool_budget), (SELECT count(*) FROM tool_executions), (SELECT count(*) FROM inference_budget WHERE pending=1)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap();
        if case == "different" {
            assert_eq!(
                (value, consumed, used, executions, pending),
                (Some("hello".into()), 1, 1, 1, 1)
            );
        } else {
            assert_eq!(
                (value, consumed, used, executions, pending),
                (None, 0, 0, 0, 1)
            );
        }
        drop(db);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn claimed_proposal_waits_without_lock_and_rejects_invalid_or_cancelled() {
    use std::sync::atomic::AtomicBool;
    let dir = std::env::temp_dir().join(format!("jarvis-claim-proposal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut store = SqliteStore::create(&dir).unwrap();
    store
        .create_task(
            &Task {
                id: "task".into(),
                version: 1,
                title: "x".into(),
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
    let expires = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
        + 120;
    let mut bad = request();
    bad.arguments = serde_json::json!({"text":"wrong"});
    let cancelled = AtomicBool::new(false);
    assert!(store
        .park_claimed_proposal(
            "bad",
            "task",
            1,
            &bad,
            &contract(),
            &[0; 32],
            expires,
            &claim,
            &cancelled
        )
        .is_err());
    let cancelled = AtomicBool::new(true);
    assert!(store
        .park_claimed_proposal(
            "cancelled",
            "task",
            1,
            &request(),
            &contract(),
            &[0; 32],
            expires,
            &claim,
            &cancelled
        )
        .is_err());
    assert!(store.tool_proposal("bad").unwrap().is_none());
    let cancelled = AtomicBool::new(false);
    store
        .park_claimed_proposal(
            "proposal",
            "task",
            1,
            &request(),
            &contract(),
            &[0; 32],
            expires,
            &claim,
            &cancelled,
        )
        .unwrap();
    drop(store);
    let mut store = SqliteStore::open(&dir).unwrap();
    store
        .create_task(
            &Task {
                id: "other".into(),
                version: 1,
                title: "x".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    store.enqueue_task("other", "mock/item").unwrap();
    assert!(store.claim_task("other").unwrap());
    assert!(store.recover_task("other").unwrap());
    let proposal = store.tool_proposal("proposal").unwrap().unwrap();
    assert_eq!(proposal.status, "pending");
    assert!(!store
        .worker_claim_matches("task", 1, "mock/item", &claim)
        .unwrap());
    assert!(store
        .park_claimed_proposal(
            "again",
            "task",
            1,
            &request(),
            &contract(),
            &[0; 32],
            expires,
            &claim,
            &cancelled
        )
        .is_err());
    drop(store);
    let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
    let state: (String, i64, i64) = db.query_row("SELECT state, (SELECT count(*) FROM task_resource_locks), (SELECT pending FROM agent_runtime WHERE task_id='task') FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(state, ("waiting_approval".into(), 0, 0));
    drop(db);
    let mut store = SqliteStore::open(&dir).unwrap();
    let proposal = store.tool_proposal("proposal").unwrap().unwrap();
    store
        .issue_tool_approval(
            "proposal",
            "task",
            1,
            &request(),
            UNIX_EPOCH + Duration::from_secs(expires as u64),
        )
        .unwrap();
    store.decide_tool_proposal(&proposal, true).unwrap();
    assert!(store.decide_tool_proposal(&proposal, true).is_err());
    drop(store);
    let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
    let state: (String, String, String, i64) = db.query_row("SELECT q.state, a.request, a.task_id, a.expires FROM task_queue q JOIN tool_proposals p ON p.id=q.wait_key JOIN tool_approvals a ON a.id=p.approval_id WHERE q.task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
    assert_eq!(
        state,
        (
            "queued".into(),
            proposal.request.clone(),
            "task".into(),
            expires
        )
    );
    drop(db);
    let mut store = SqliteStore::open(&dir).unwrap();
    let resumed_claim = store
        .claim_task_identity("task")
        .unwrap()
        .expect("approved parked proposal must be reclaimable after restart");
    assert!(store
        .resume_claimed_proposal("task", 1, "proposal", &contract(), &[1; 32], &resumed_claim)
        .is_err());
    drop(store);
    let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
    db.execute("UPDATE tool_proposals SET contract=json_remove(contract, '$.owner_binding_v1') WHERE id='proposal'", []).unwrap();
    drop(db);
    let mut store = SqliteStore::open(&dir).unwrap();
    assert!(store
        .resume_claimed_proposal("task", 1, "proposal", &contract(), &[0; 32], &resumed_claim)
        .is_err());
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}
