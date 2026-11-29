use jarvis::storage::{SqliteStore, Task};
use rusqlite::Connection;

#[test]
fn claim_rejects_conflicting_and_legacy_open_runtimes_for_both_callers() {
    for (index, owner_resource, candidate_resource, legacy) in [
        (0, "mock/a", "mock/a", false),
        (1, "mock/a/child", "mock/a", false),
        (2, "filesystem/a", "filesystem/b", false),
        (3, "mock/a", "mock/b", true),
    ] {
        let dir =
            std::env::temp_dir().join(format!("jarvis-claim-scope-{}-{index}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = SqliteStore::create(&dir).unwrap();
        for id in ["owner", "candidate"] {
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
        let owner = if legacy {
            None
        } else {
            store.enqueue_task("owner", owner_resource).unwrap();
            Some(store.claim_task_identity("owner").unwrap().unwrap())
        };
        store.enqueue_task("candidate", candidate_resource).unwrap();
        assert!(store
            .agent_step_with_claim("owner", 1, 2, 2, owner.as_ref())
            .unwrap());
        assert!(
            store.claim_task_identity("candidate").unwrap().is_none(),
            "case {index}"
        );
        assert!(
            store.claim_inference_task("candidate").unwrap().is_none(),
            "case {index}"
        );
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn recovery_fails_closed_for_unproven_runtime_attribution() {
    for (index, owner_resource, other_resource, legacy, mutation) in [
        (0, "mock/a", "mock/a/child", false, ""),
        (1, "mock/a/child", "mock/a", false, ""),
        (2, "filesystem/a", "filesystem/b", false, ""),
        (3, "mock/a", "mock/b", true, ""),
        (4, "mock/a", "mock/b", false, "UPDATE tasks SET version=2 WHERE id='owner'"),
        (5, "mock/a", "mock/b", false, "UPDATE agent_runtime SET resource='mock/c' WHERE task_id='owner'"),
        (6, "mock/a", "mock/b", false, "UPDATE task_queue SET resource='mock/c' WHERE task_id='owner'; UPDATE task_resource_locks SET resource='mock/c' WHERE task_id='owner'"),
        (7, "mock/a", "mock/b", false, "ALTER TABLE agent_runtime DROP COLUMN resource; PRAGMA user_version=25"),
    ] {
        let dir = std::env::temp_dir().join(format!("jarvis-recovery-scope-{}-{index}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = SqliteStore::create(&dir).unwrap();
        for id in ["owner", "other"] {
            store.create_task(&Task { id: id.into(), version: 1, title: id.into() }, "created", &[]).unwrap();
        }
        if !legacy {
            store.enqueue_task("owner", owner_resource).unwrap();
        }
        store.enqueue_task("other", other_resource).unwrap();
        store.set_task_capacity(2).unwrap();
        let owner = if legacy { None } else { Some(store.claim_task_identity("owner").unwrap().unwrap()) };
        let other = store.claim_task_identity("other").unwrap().unwrap();
        assert!(store.agent_step_with_claim("owner", 1, 2, 2, owner.as_ref()).unwrap());
        drop(store);
        if !mutation.is_empty() {
            let db = Connection::open(dir.join("jarvis.sqlite3")).unwrap();
            db.execute_batch(mutation).unwrap();
        }
        let mut store = SqliteStore::open(&dir).unwrap();
        assert!(!store.recover_task("other").unwrap(), "case {index}");
        assert!(store.worker_claim_matches("other", 1, other_resource, &other).unwrap());
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn same_resource_remains_locked_by_open_runtime() {
    let dir = std::env::temp_dir().join(format!("jarvis-recovery-same-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut store = SqliteStore::create(&dir).unwrap();
    for id in ["owner", "other"] {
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
        store.enqueue_task(id, "mock/a").unwrap();
    }
    store.set_task_capacity(2).unwrap();
    let owner = store.claim_task_identity("owner").unwrap().unwrap();
    assert!(store
        .agent_step_with_claim("owner", 1, 2, 2, Some(&owner))
        .unwrap());
    drop(store);
    let mut store = SqliteStore::open(&dir).unwrap();
    assert!(!store.recover_task("owner").unwrap());
    assert!(store.claim_task_identity("other").unwrap().is_none());
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn independent_recovery_fences_old_and_expired_claims() {
    for expired in [false, true] {
        let dir = std::env::temp_dir().join(format!(
            "jarvis-recovery-fence-{}-{expired}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = SqliteStore::create(&dir).unwrap();
        for (id, resource) in [("owner", "mock/a"), ("other", "mock/b")] {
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
            store.enqueue_task(id, resource).unwrap();
        }
        store.set_task_capacity(2).unwrap();
        let owner = store.claim_task_identity("owner").unwrap().unwrap();
        let old = store.claim_task_identity("other").unwrap().unwrap();
        assert!(store
            .agent_step_with_claim("owner", 1, 2, 2, Some(&owner))
            .unwrap());
        drop(store);
        if expired {
            let db = Connection::open(dir.join("jarvis.sqlite3")).unwrap();
            db.execute("UPDATE task_queue SET deadline=1 WHERE task_id='other'", [])
                .unwrap();
        }
        let mut store = SqliteStore::open(&dir).unwrap();
        assert_eq!(store.recover_task("other").unwrap(), !expired);
        assert!(!store
            .agent_step_with_claim("other", 1, 2, 2, Some(&old))
            .unwrap());
        if !expired {
            let current = store.claim_task_identity("other").unwrap().unwrap();
            assert!(!store.recover_exited_worker(&old).unwrap());
            assert!(store
                .worker_claim_matches("other", 1, "mock/b", &current)
                .unwrap());
        }
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
