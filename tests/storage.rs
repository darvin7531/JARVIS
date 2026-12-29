use jarvis::storage::{SqliteStore, Task};

#[test]
fn populated_checkpoint_versions_migrate_without_reviving_authority() {
    for version in 31..=34 {
        let root = std::env::temp_dir().join(format!(
            "checkpoint-migrate-{}-{version}",
            std::process::id()
        ));
        let mut store = SqliteStore::create(&root).unwrap();
        for id in ["open", "consumed"] {
            store
                .create_task(
                    &Task {
                        id: id.into(),
                        version: 1,
                        title: "test".into(),
                    },
                    "created",
                    &[],
                )
                .unwrap();
        }
        drop(store);
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        db.execute_batch("DROP TABLE mock_observation_checkpoint; CREATE TABLE mock_observation_checkpoint (task_id TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id), revision INTEGER NOT NULL, binding BLOB NOT NULL, value TEXT NOT NULL);").unwrap();
        if version >= 32 {
            db.execute_batch("ALTER TABLE mock_observation_checkpoint ADD COLUMN live_token BLOB; ALTER TABLE mock_observation_checkpoint ADD COLUMN authorized INTEGER NOT NULL DEFAULT 0 CHECK(authorized IN (0,1)); ALTER TABLE mock_observation_checkpoint ADD COLUMN budget_used INTEGER; ALTER TABLE mock_observation_checkpoint ADD COLUMN budget_limit INTEGER;").unwrap();
        }
        if version >= 33 {
            db.execute_batch(
                "ALTER TABLE mock_observation_checkpoint ADD COLUMN budget_event INTEGER;",
            )
            .unwrap();
        }
        if version >= 34 {
            db.execute_batch("ALTER TABLE mock_observation_checkpoint ADD COLUMN consumed INTEGER NOT NULL DEFAULT 0 CHECK(consumed IN (0,1));").unwrap();
        }
        db.execute("INSERT INTO mock_observation_checkpoint(task_id,revision,binding,value) VALUES ('open',1,X'0102','retained')", []).unwrap();
        db.execute("INSERT INTO mock_observation_checkpoint(task_id,revision,binding,value) VALUES ('consumed',1,X'0304','historical')", []).unwrap();
        if version >= 32 {
            db.execute("UPDATE mock_observation_checkpoint SET live_token=X'1234',authorized=1,budget_used=1,budget_limit=3", []).unwrap();
        }
        if version >= 33 {
            db.execute("UPDATE mock_observation_checkpoint SET budget_event=7", [])
                .unwrap();
        }
        if version >= 34 {
            db.execute(
                "UPDATE mock_observation_checkpoint SET consumed=1 WHERE task_id='consumed'",
                [],
            )
            .unwrap();
        }
        db.pragma_update(None, "user_version", version).unwrap();
        drop(db);
        for _ in 0..2 {
            drop(SqliteStore::open(&root).unwrap());
            let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
            let migrated: i64 = db
                .pragma_query_value(None, "user_version", |r| r.get(0))
                .unwrap();
            assert_eq!(migrated, 35);
            for (id, value, binding, consumed) in [
                ("open", "retained", vec![1u8, 2], 0),
                (
                    "consumed",
                    "historical",
                    vec![3u8, 4],
                    i64::from(version >= 34),
                ),
            ] {
                let row: (i64, Vec<u8>, String, Option<Vec<u8>>, i64, i64) = db.query_row("SELECT revision,binding,value,live_token,authorized,consumed FROM mock_observation_checkpoint WHERE task_id=?1", [id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).unwrap();
                assert_eq!(
                    row,
                    (1, binding, value.into(), None, 0, consumed),
                    "version {version}: {id}"
                );
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn checkpoint_words_in_audit_do_not_control_agent_admission() {
    let root = std::env::temp_dir().join(format!(
        "jarvis-checkpoint-authority-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let mut store = SqliteStore::create(&root).unwrap();
    store
        .create_task(
            &Task {
                id: "task".into(),
                version: 1,
                title: "test".into(),
            },
            "checkpoint injected into untrusted content",
            &[],
        )
        .unwrap();
    drop(store);
    let mut store = SqliteStore::open(&root).unwrap();
    assert!(store.agent_step("task", 1, 2, 2).unwrap());
    drop(store);
    let mut store = SqliteStore::open(&root).unwrap();
    assert!(!store.agent_step("task", 1, 2, 2).unwrap());
    drop(store);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute("DELETE FROM agent_runtime WHERE task_id='task'", [])
        .unwrap();
    drop(db);
    let mut store = SqliteStore::open(&root).unwrap();
    assert!(!store.agent_step("task", 1, 2, 2).unwrap());
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn legacy_runtime_uncertainty_stays_blocked_after_migration_and_reopen() {
    let root = std::env::temp_dir().join(format!("jarvis-legacy-agent-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut store = SqliteStore::create(&root).unwrap();
    for id in ["legacy", "ambiguous", "started"] {
        store
            .create_task(
                &Task {
                    id: id.into(),
                    version: 1,
                    title: "test".into(),
                },
                if id == "ambiguous" {
                    "checkpoint"
                } else {
                    "created"
                },
                &[],
            )
            .unwrap();
    }
    assert!(store.agent_step("started", 1, 2, 2).unwrap());
    drop(store);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute_batch(
        "DROP TABLE mock_observation_checkpoint; DROP TABLE diagnostic_grants; DROP TABLE agent_admission_guard; PRAGMA user_version=27;",
    )
    .unwrap();
    drop(db);
    for _ in 0..2 {
        let mut store = SqliteStore::open(&root).unwrap();
        for id in ["legacy", "ambiguous", "started"] {
            assert!(!store.agent_step(id, 1, 2, 2).unwrap());
        }
    }
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let progress: (i64, i64, i64) = db.query_row("SELECT steps, failures, pending FROM agent_runtime WHERE task_id='started' AND revision=1", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!(progress, (1, 0, 1));
    drop(db);
    let mut store = SqliteStore::open(&root).unwrap();
    store
        .create_task(
            &Task {
                id: "new".into(),
                version: 1,
                title: "test".into(),
            },
            "checkpoint",
            &[],
        )
        .unwrap();
    assert!(store.agent_step("new", 1, 2, 2).unwrap());
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn missing_runtime_cannot_escape_guard_by_revision() {
    use jarvis::storage::ReconciliationOutcome;
    for legacy in [true, false] {
        let root = std::env::temp_dir().join(format!(
            "jarvis-guard-revision-{}-{legacy}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        let mut store = SqliteStore::create(&root).unwrap();
        let task = Task {
            id: "task".into(),
            version: 1,
            title: "original".into(),
        };
        store.create_task(&task, "created", &[]).unwrap();
        if !legacy {
            assert!(store.agent_step("task", 1, 3, 2).unwrap());
        }
        drop(store);
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        if legacy {
            db.execute_batch("DROP TABLE mock_observation_checkpoint; DROP TABLE diagnostic_grants; DROP TABLE agent_admission_guard; PRAGMA user_version=27;")
                .unwrap();
        } else {
            db.execute("DELETE FROM agent_runtime WHERE task_id='task'", [])
                .unwrap();
        }
        drop(db);
        let mut store = SqliteStore::open(&root).unwrap();
        let revised = Task { version: 2, ..task };
        assert!(store.update_task(&revised, "revised").is_err());
        assert!(!store.agent_step("task", 2, 3, 2).unwrap());
        assert!(store
            .reconcile_agent_runtime("task", 1, ReconciliationOutcome::Unknown, "evidence")
            .is_err());
        store
            .reconcile_agent_runtime("task", 1, ReconciliationOutcome::Failed, "owner evidence")
            .unwrap();
        drop(store);
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let count: i64 = db
            .query_row(
                "SELECT count(*) FROM agent_runtime WHERE task_id='task'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(count, 0);
        drop(db);
        let mut store = SqliteStore::open(&root).unwrap();
        assert!(!store.agent_step("task", 1, 3, 2).unwrap());
        store.update_task(&revised, "revised").unwrap();
        assert!(store.agent_step("task", 2, 3, 2).unwrap());
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
}

#[test]
fn claim_reads_survive_writer_and_recheck_cancel_and_expiry() {
    let root = std::env::temp_dir().join(format!("jarvis-claim-writer-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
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
    store.enqueue_task("task", "mock/item").unwrap();
    let claim = store.claim_task_identity("task").unwrap().unwrap();
    let writer = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    writer
        .execute_batch(
            "BEGIN EXCLUSIVE; UPDATE task_queue SET state='cancelled' WHERE task_id='task';",
        )
        .unwrap();
    assert!(store
        .worker_claim_matches("task", 1, "mock/item", &claim)
        .unwrap());
    writer.execute_batch("ROLLBACK").unwrap();
    assert!(store
        .worker_claim_matches("task", 1, "mock/item", &claim)
        .unwrap());
    writer
        .execute_batch("UPDATE task_queue SET deadline=CAST(strftime('%s','now') AS INTEGER)+2 WHERE task_id='task'; BEGIN EXCLUSIVE;")
        .unwrap();
    std::thread::sleep(std::time::Duration::from_secs(3));
    assert!(!store
        .worker_claim_matches("task", 1, "mock/item", &claim)
        .unwrap());
    writer
        .execute_batch("ROLLBACK; UPDATE task_queue SET deadline=NULL WHERE task_id='task';")
        .unwrap();
    writer
        .execute_batch("BEGIN EXCLUSIVE; UPDATE task_queue SET state='cancelled' WHERE task_id='task'; COMMIT;")
        .unwrap();
    assert!(!store
        .worker_claim_matches("task", 1, "mock/item", &claim)
        .unwrap());
    drop(writer);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

fn private_dir(path: &std::path::Path) {
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new().mode(0o700).create(path).unwrap();
}

#[test]
fn task_survives_reopen() {
    let dir = std::env::temp_dir().join(format!("jarvis-r02-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let task = Task {
        id: "task-1".into(),
        version: 1,
        title: "first".into(),
    };
    {
        let mut store = SqliteStore::create(&dir).unwrap();
        store.create_task(&task, "created", &[]).unwrap();
    }
    let store = SqliteStore::open(&dir).unwrap();
    assert_eq!(store.task("task-1").unwrap(), Some(task));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn evidence_is_persisted_with_task_and_event() {
    let dir = std::env::temp_dir().join(format!("jarvis-evidence-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let task = Task {
        id: "t".into(),
        version: 1,
        title: "test".into(),
    };
    {
        let mut store = SqliteStore::create(&dir).unwrap();
        store
            .create_task(&task, "created", &["evidence-1".into()])
            .unwrap();
    }
    let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
    let event: String = db
        .query_row("SELECT event FROM events WHERE task_id = 't'", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(event, "created");
    let evidence: String = db
        .query_row(
            "SELECT reference FROM evidence WHERE task_id = 't'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(evidence, "evidence-1");
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rejects_unknown_future_schema_without_changing_it() {
    let dir = std::env::temp_dir().join(format!("jarvis-version-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    private_dir(&dir);
    let path = dir.join("jarvis.sqlite3");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.pragma_update(None, "user_version", 999).unwrap();
    drop(db);
    assert!(SqliteStore::open(&dir).is_err());
    let db = rusqlite::Connection::open(path).unwrap();
    let version: i64 = db
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 999);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn settled_legacy_snapshot_marker_quarantines_existing_tasks_on_upgrade() {
    let root = std::env::temp_dir().join(format!("jarvis-settled-snapshot-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut store = SqliteStore::create(&root).unwrap();
    store
        .create_task(
            &Task {
                id: "old".into(),
                version: 1,
                title: "old".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    drop(store);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute_batch("CREATE TEMP TABLE saved_tool_budget AS SELECT * FROM tool_budget; DROP TABLE tool_budget; CREATE TABLE tool_budget (id INTEGER PRIMARY KEY CHECK(id = 1), call_limit INTEGER NOT NULL CHECK(call_limit >= 0), used INTEGER NOT NULL DEFAULT 0 CHECK(used >= 0 AND used <= call_limit)); INSERT INTO tool_budget SELECT * FROM saved_tool_budget; DROP TABLE saved_tool_budget; DROP TABLE mock_observation_checkpoint; DROP TABLE diagnostic_grants; DROP TABLE agent_admission_guard; DROP TABLE task_restore_quarantine; INSERT INTO inference_budget (id, tokens, pending) VALUES (-1, 0, 0); PRAGMA user_version=25;").unwrap();
    drop(db);
    let mut store = SqliteStore::open(&root).unwrap();
    assert!(store.enqueue_task("old", "resource").is_err());
    assert_eq!(store.events("old").unwrap(), ["created"]);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn legacy_snapshot_marker_quarantines_existing_tasks_on_upgrade() {
    let root = std::env::temp_dir().join(format!("jarvis-legacy-snapshot-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut store = SqliteStore::create(&root).unwrap();
    store
        .create_task(
            &Task {
                id: "old".into(),
                version: 1,
                title: "old".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    drop(store);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute_batch("CREATE TEMP TABLE saved_tool_budget AS SELECT * FROM tool_budget; DROP TABLE tool_budget; CREATE TABLE tool_budget (id INTEGER PRIMARY KEY CHECK(id = 1), call_limit INTEGER NOT NULL CHECK(call_limit >= 0), used INTEGER NOT NULL DEFAULT 0 CHECK(used >= 0 AND used <= call_limit)); INSERT INTO tool_budget SELECT * FROM saved_tool_budget; DROP TABLE saved_tool_budget; DROP TABLE mock_observation_checkpoint; DROP TABLE diagnostic_grants; DROP TABLE agent_admission_guard; DROP TABLE task_restore_quarantine; INSERT INTO inference_budget (id, tokens, pending) VALUES (-1, 0, 1); PRAGMA user_version=25;").unwrap();
    drop(db);
    let mut store = SqliteStore::open(&root).unwrap();
    assert!(store.enqueue_task("old", "resource").is_err());
    drop(store);
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM task_restore_quarantine WHERE task_id='old'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(count, 1);
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn backup_restores_a_consistent_workspace() {
    let root = std::env::temp_dir().join(format!("jarvis-backup-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let source = root.join("source");
    let restored = root.join("restored");
    let task = Task {
        id: "backup-task".into(),
        version: 1,
        title: "snapshot".into(),
    };
    let mut store = SqliteStore::create(&source).unwrap();
    store
        .create_task(&task, "created", &["backup-ref".into()])
        .unwrap();
    store.backup(&restored).unwrap();
    assert!(store.backup(&restored).is_err());
    store.append_event("backup-task", "after-snapshot").unwrap();
    drop(store);
    let restored_store = SqliteStore::open(&restored).unwrap();
    assert_eq!(restored_store.task("backup-task").unwrap(), Some(task));
    assert_eq!(restored_store.events("backup-task").unwrap(), ["created"]);
    let port: &dyn jarvis::storage::TaskStore = &restored_store;
    assert_eq!(port.read_evidence("backup-task").unwrap(), ["backup-ref"]);
    drop(restored_store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn audit_events_are_append_only_and_survive_reopen() {
    let dir = std::env::temp_dir().join(format!("jarvis-audit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let task = Task {
        id: "audit".into(),
        version: 1,
        title: "audit test".into(),
    };
    let mut store = SqliteStore::create(&dir).unwrap();
    store.create_task(&task, "created", &[]).unwrap();
    store.append_event("audit", "checked").unwrap();
    drop(store);
    let store = SqliteStore::open(&dir).unwrap();
    assert_eq!(store.events("audit").unwrap(), ["created", "checked"]);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn failed_event_write_rolls_back_task_creation() {
    let dir = std::env::temp_dir().join(format!("jarvis-rollback-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut store = SqliteStore::create(&dir).unwrap();
    let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_event BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT, 'fail'); END;",
    )
    .unwrap();
    let task = Task {
        id: "rolled-back".into(),
        version: 1,
        title: "test".into(),
    };
    assert!(store.create_task(&task, "created", &[]).is_err());
    assert_eq!(store.task("rolled-back").unwrap(), None);
    drop(db);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn opens_existing_schema_idempotently() {
    let dir = std::env::temp_dir().join(format!("jarvis-migration-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    drop(SqliteStore::create(&dir).unwrap());
    drop(SqliteStore::open(&dir).unwrap());
    let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
    let version: i64 = db
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 35);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn corrupt_database_fails_without_exposing_path() {
    let root = std::env::temp_dir().join(format!("jarvis-secret-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    private_dir(&root);
    std::fs::write(root.join("jarvis.sqlite3"), b"not a sqlite database").unwrap();
    let result = SqliteStore::open(&root);
    let err = match result {
        Err(err) => err,
        Ok(_) => panic!("corrupt database unexpectedly opened"),
    };
    assert_eq!(err.to_string(), "storage operation failed");
    assert!(!format!("{err:?}").contains("secret"));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn task_can_be_read_through_storage_port() {
    fn read(store: &dyn jarvis::storage::TaskStore, id: &str) -> Option<Task> {
        store.read_task(id).unwrap()
    }
    let dir = std::env::temp_dir().join(format!("jarvis-port-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut store = SqliteStore::create(&dir).unwrap();
    let task = Task {
        id: "port".into(),
        version: 1,
        title: "test".into(),
    };
    store.create_task(&task, "created", &[]).unwrap();
    assert_eq!(read(&store, "port"), Some(task));
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rejects_unversioned_database_with_existing_tables_without_modification() {
    let dir = std::env::temp_dir().join(format!("jarvis-foreign-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    private_dir(&dir);
    let path = dir.join("jarvis.sqlite3");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE tasks (unexpected TEXT);")
        .unwrap();
    drop(db);
    assert!(SqliteStore::open(&dir).is_err());
    let db = rusqlite::Connection::open(path).unwrap();
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE type='table' AND name='events'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(count, 0);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn task_and_audit_writes_work_through_storage_port() {
    let dir = std::env::temp_dir().join(format!("jarvis-port-write-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut store = SqliteStore::create(&dir).unwrap();
    let port: &mut dyn jarvis::storage::TaskStore = &mut store;
    let task = Task {
        id: "written".into(),
        version: 1,
        title: "port".into(),
    };
    port.write_task(&task, "created", &[]).unwrap();
    port.write_event("written", "reviewed").unwrap();
    assert_eq!(port.read_task("written").unwrap(), Some(task));
    assert_eq!(
        port.read_events("written").unwrap(),
        ["created", "reviewed"]
    );
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn task_revision_cannot_bypass_unreconciled_agent_step() {
    let dir = std::env::temp_dir().join(format!("jarvis-agent-revision-{}", std::process::id()));
    let mut store = SqliteStore::create(&dir).unwrap();
    let task = Task {
        id: "guarded".into(),
        version: 1,
        title: "first".into(),
    };
    store.create_task(&task, "created", &[]).unwrap();
    assert!(store.agent_step("guarded", 1, 1, 1).unwrap());
    let revised = Task { version: 2, ..task };
    assert!(store.update_task(&revised, "updated").is_err());
    store.finish_agent_step("guarded", 1, false, true).unwrap();
    assert!(store.update_task(&revised, "updated").is_err());
}

#[test]
fn agent_runtime_has_durable_closure_separate_from_terminal() {
    let dir = std::env::temp_dir().join(format!("jarvis-agent-closure-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = SqliteStore::create(&dir).unwrap();
    let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
    let count: i64 = db
        .query_row(
            "SELECT count(*) FROM pragma_table_info('agent_runtime') WHERE name = 'closed'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        count, 1,
        "runtime closure must be durable and independent of terminal"
    );
    drop(db);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn closed_agent_runtime_cannot_resume() {
    let dir = std::env::temp_dir().join(format!("jarvis-closed-runtime-{}", std::process::id()));
    let mut store = SqliteStore::create(&dir).unwrap();
    let task = Task {
        id: "closed".into(),
        version: 1,
        title: "closed".into(),
    };
    store.create_task(&task, "created", &[]).unwrap();
    assert!(store.agent_step("closed", 1, 2, 2).unwrap());
    store.finish_agent_step("closed", 1, false, false).unwrap();
    let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
    db.execute("UPDATE agent_runtime SET closed = 1", [])
        .unwrap();
    assert!(!store.agent_step("closed", 1, 2, 2).unwrap());
    drop(db);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn explicit_closure_permits_next_revision_only() {
    let dir = std::env::temp_dir().join(format!("jarvis-closed-revision-{}", std::process::id()));
    let mut store = SqliteStore::create(&dir).unwrap();
    let task = Task {
        id: "closed".into(),
        version: 1,
        title: "closed".into(),
    };
    store.create_task(&task, "created", &[]).unwrap();
    assert!(store.agent_step("closed", 1, 2, 2).unwrap());
    let revised = Task { version: 2, ..task };
    assert!(store.update_task(&revised, "update").is_err());
    let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
    db.execute("UPDATE agent_runtime SET closed = 1", [])
        .unwrap();
    store.update_task(&revised, "update").unwrap();
    assert!(!store.agent_step("closed", 1, 2, 2).unwrap());
    assert!(store.agent_step("closed", 2, 2, 2).unwrap());
    drop(db);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn updating_task_checks_version_and_records_audit_atomically() {
    let dir = std::env::temp_dir().join(format!("jarvis-revision-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut store = SqliteStore::create(&dir).unwrap();
    let initial = Task {
        id: "versioned".into(),
        version: 1,
        title: "first".into(),
    };
    let revised = Task {
        id: "versioned".into(),
        version: 2,
        title: "second".into(),
    };
    store.create_task(&initial, "created", &[]).unwrap();
    store.update_task(&revised, "updated").unwrap();
    assert!(store.update_task(&revised, "duplicate").is_err());
    drop(store);
    let store = SqliteStore::open(&dir).unwrap();
    assert_eq!(store.task("versioned").unwrap(), Some(revised));
    assert_eq!(store.events("versioned").unwrap(), ["created", "updated"]);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn evidence_references_are_readable_through_port_after_reopen() {
    let dir = std::env::temp_dir().join(format!("jarvis-refs-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut store = SqliteStore::create(&dir).unwrap();
    let task = Task {
        id: "evidence".into(),
        version: 1,
        title: "test".into(),
    };
    store
        .create_task(&task, "created", &["artifact:1".into()])
        .unwrap();
    drop(store);
    let store = SqliteStore::open(&dir).unwrap();
    let port: &dyn jarvis::storage::TaskStore = &store;
    assert_eq!(port.read_evidence("evidence").unwrap(), ["artifact:1"]);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn migrates_v1_database_forward_without_losing_records() {
    let dir = std::env::temp_dir().join(format!("jarvis-v1-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    private_dir(&dir);
    let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
    db.execute_batch("CREATE TABLE tasks (id TEXT PRIMARY KEY, version INTEGER NOT NULL, title TEXT NOT NULL); CREATE TABLE events (id INTEGER PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(id), event TEXT NOT NULL); CREATE TABLE evidence (task_id TEXT NOT NULL REFERENCES tasks(id), reference TEXT NOT NULL); INSERT INTO tasks VALUES ('old', 1, 'preserved'); INSERT INTO events (task_id, event) VALUES ('old', 'created'); INSERT INTO evidence VALUES ('old', 'legacy'); PRAGMA user_version = 1;").unwrap();
    drop(db);
    let store = SqliteStore::open(&dir).unwrap();
    assert_eq!(store.task("old").unwrap().unwrap().title, "preserved");
    assert_eq!(store.events("old").unwrap(), ["created"]);
    let port: &dyn jarvis::storage::TaskStore = &store;
    let evidence = port.read_evidence_metadata("old").unwrap();
    assert_eq!(evidence[0].reference, "legacy");
    assert_eq!(evidence[0].provenance, None);
    assert_eq!(evidence[0].observed_at, None);
    assert_eq!(evidence[0].classification, None);
    let audit = port.read_audit_metadata("old").unwrap();
    assert_eq!(audit[0].event, "created");
    assert_eq!(audit[0].revision, None);
    assert_eq!(audit[0].occurred_at, None);
    drop(store);
    let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
    let version: i64 = db
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 35);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn failed_audit_write_rolls_back_task_update() {
    let dir = std::env::temp_dir().join(format!("jarvis-update-rollback-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut store = SqliteStore::create(&dir).unwrap();
    let original = Task {
        id: "task".into(),
        version: 1,
        title: "original".into(),
    };
    store.create_task(&original, "created", &[]).unwrap();
    let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
    db.execute_batch(
        "CREATE TRIGGER fail_update BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT, 'fail'); END;",
    )
    .unwrap();
    let changed = Task {
        id: "task".into(),
        version: 2,
        title: "changed".into(),
    };
    assert!(store.update_task(&changed, "updated").is_err());
    assert_eq!(store.task("task").unwrap(), Some(original));
    assert_eq!(store.events("task").unwrap(), ["created"]);
    drop(db);
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn versioned_update_is_available_through_storage_port() {
    let dir = std::env::temp_dir().join(format!("jarvis-port-update-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut store = SqliteStore::create(&dir).unwrap();
    let port: &mut dyn jarvis::storage::TaskStore = &mut store;
    let mut task = Task {
        id: "task".into(),
        version: 1,
        title: "first".into(),
    };
    port.write_task(&task, "created", &[]).unwrap();
    task.version = 2;
    task.title = "revised".into();
    port.revise_task(&task, "updated").unwrap();
    assert_eq!(port.read_task("task").unwrap(), Some(task));
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn unsupported_schema_has_a_distinct_redacted_error() {
    let dir = std::env::temp_dir().join(format!("jarvis-unsupported-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    private_dir(&dir);
    let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
    db.pragma_update(None, "user_version", 999).unwrap();
    drop(db);
    let error = match SqliteStore::open(&dir) {
        Err(error) => error,
        Ok(_) => panic!("unsupported version accepted"),
    };
    assert_eq!(format!("{error:?}"), "UnsupportedSchema");
    assert_eq!(error.to_string(), "unsupported schema version");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn failed_forward_migration_preserves_existing_version_and_data() {
    let dir = std::env::temp_dir().join(format!("jarvis-failed-migration-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    private_dir(&dir);
    let path = dir.join("jarvis.sqlite3");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE tasks (id TEXT PRIMARY KEY, version INTEGER NOT NULL, title TEXT NOT NULL); CREATE TABLE events (id INTEGER PRIMARY KEY, task_id TEXT NOT NULL, event TEXT NOT NULL); INSERT INTO tasks VALUES ('keep', 1, 'data'); PRAGMA user_version = 1;").unwrap();
    drop(db);
    assert!(SqliteStore::open(&dir).is_err());
    let db = rusqlite::Connection::open(path).unwrap();
    let version: i64 = db
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    let title: String = db
        .query_row("SELECT title FROM tasks WHERE id='keep'", [], |r| r.get(0))
        .unwrap();
    let indexes: i64 = db
        .query_row(
            "SELECT count(*) FROM sqlite_schema WHERE name='events_task_id'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!((version, title.as_str(), indexes), (1, "data", 0));
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn sqlite_failures_redact_task_values() {
    let dir = std::env::temp_dir().join(format!("jarvis-redact-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut store = SqliteStore::create(&dir).unwrap();
    let task = Task {
        id: "secret-token-value".into(),
        version: 1,
        title: "secret-token-value".into(),
    };
    store.create_task(&task, "created", &[]).unwrap();
    let error = store
        .create_task(&task, "secret-token-value", &[])
        .unwrap_err();
    assert!(!format!("{error} {error:?}").contains("secret-token-value"));
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn bundled_sqlite_supports_fts5() {
    let db = rusqlite::Connection::open_in_memory().unwrap();
    db.execute_batch("CREATE VIRTUAL TABLE probe USING fts5(content);")
        .unwrap();
}

#[test]
fn audit_records_revision_and_timestamp() {
    let dir = std::env::temp_dir().join(format!("jarvis-audit-metadata-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut store = SqliteStore::create(&dir).unwrap();
    let mut task = Task {
        id: "t".into(),
        version: 1,
        title: "first".into(),
    };
    store.create_task(&task, "created", &[]).unwrap();
    task.version = 2;
    store.update_task(&task, "updated").unwrap();
    store.append_event("t", "checked").unwrap();
    drop(store);
    let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
    let mut query = db
        .prepare("SELECT revision, occurred_at FROM events ORDER BY id")
        .unwrap();
    let rows: Vec<(i64, String)> = query
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(rows.iter().map(|r| r.0).collect::<Vec<_>>(), [1, 2, 2]);
    assert!(rows.iter().all(|r| r.1.ends_with('Z')));
    drop(query);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn opening_a_workspace_with_missing_database_must_not_create_one() {
    let dir = std::env::temp_dir().join(format!("jarvis-missing-db-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    private_dir(&dir);
    assert!(SqliteStore::open(&dir).is_err());
    assert!(!dir.join("jarvis.sqlite3").exists());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn rejects_forged_known_schema_without_modification() {
    let dir = std::env::temp_dir().join(format!("jarvis-forged-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    private_dir(&dir);
    let path = dir.join("jarvis.sqlite3");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("CREATE TABLE tasks (id TEXT PRIMARY KEY, version INTEGER NOT NULL, title TEXT NOT NULL); CREATE TABLE events (id INTEGER PRIMARY KEY, task_id TEXT NOT NULL, event TEXT NOT NULL); CREATE TABLE evidence (task_id TEXT NOT NULL, reference TEXT NOT NULL); PRAGMA user_version = 1;").unwrap();
    drop(db);
    assert!(SqliteStore::open(&dir).is_err());
    let db = rusqlite::Connection::open(path).unwrap();
    let version: i64 = db
        .pragma_query_value(None, "user_version", |r| r.get(0))
        .unwrap();
    assert_eq!(version, 1);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn backup_times_out_under_exclusive_lock_without_publishing() {
    let root = std::env::temp_dir().join(format!("jarvis-backup-busy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let source = root.join("source");
    let dest = root.join("snapshot");
    let store = SqliteStore::create(&source).unwrap();
    let db = rusqlite::Connection::open(source.join("jarvis.sqlite3")).unwrap();
    db.execute_batch("BEGIN EXCLUSIVE").unwrap();
    let started = std::time::Instant::now();
    assert!(store.backup(&dest).is_err());
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    assert!(!dest.exists());
    db.execute_batch("ROLLBACK").unwrap();
    drop(db);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn workspace_creation_is_private_and_never_replaces_existing_data() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("jarvis-private-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let store = SqliteStore::create(&dir).unwrap();
    assert_eq!(
        std::fs::metadata(&dir).unwrap().permissions().mode() & 0o077,
        0
    );
    assert!(SqliteStore::create(&dir).is_err());
    drop(store);
    assert!(SqliteStore::open(&dir).is_ok());
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn evidence_metadata_columns_exist() {
    let dir = std::env::temp_dir().join(format!("jarvis-evidence-schema-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    drop(SqliteStore::create(&dir).unwrap());
    let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
    assert!(db
        .prepare("SELECT provenance, observed_at, classification FROM evidence")
        .is_ok());
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn typed_evidence_and_audit_survive_reopen_through_port() {
    use jarvis::storage::{Evidence, TaskStore};
    let dir = std::env::temp_dir().join(format!("jarvis-typed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut store = SqliteStore::create(&dir).unwrap();
    let task = Task {
        id: "typed".into(),
        version: 7,
        title: "test".into(),
    };
    let evidence = Evidence {
        reference: "ref".into(),
        provenance: Some("origin".into()),
        observed_at: Some("2026-11-26T12:00:00Z".into()),
        classification: Some("internal".into()),
    };
    store
        .write_task_with_evidence(&task, "created", &[evidence])
        .unwrap();
    drop(store);
    let store = SqliteStore::open(&dir).unwrap();
    let port: &dyn TaskStore = &store;
    let rows = port.read_evidence_metadata("typed").unwrap();
    assert_eq!(rows[0].reference, "ref");
    assert_eq!(rows[0].provenance.as_deref(), Some("origin"));
    assert_eq!(rows[0].observed_at.as_deref(), Some("2026-11-26T12:00:00Z"));
    assert_eq!(rows[0].classification.as_deref(), Some("internal"));
    let audit = port.read_audit_metadata("typed").unwrap();
    assert_eq!(audit[0].event, "created");
    assert_eq!(audit[0].revision, Some(7));
    assert!(audit[0].occurred_at.as_deref().unwrap().ends_with('Z'));
    drop(store);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn wal_backup_with_concurrent_writes_is_consistent_and_refuses_live_destination() {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Arc,
    };
    let root = std::env::temp_dir().join(format!("jarvis-wal-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let source = root.join("source");
    let snapshot = root.join("snapshot");
    let mut store = SqliteStore::create(&source).unwrap();
    let db = rusqlite::Connection::open(source.join("jarvis.sqlite3")).unwrap();
    let mode: String = db
        .query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))
        .unwrap();
    assert_eq!(mode, "wal");
    drop(db);
    let task = Task {
        id: "wal".into(),
        version: 1,
        title: "initial".into(),
    };
    store.create_task(&task, "created", &[]).unwrap();
    let running = Arc::new(AtomicBool::new(true));
    let flag = running.clone();
    let path = source.join("jarvis.sqlite3");
    let (ready_tx, ready_rx) = mpsc::channel();
    let writer = std::thread::spawn(move || {
        let mut db = rusqlite::Connection::open(path).unwrap();
        db.busy_timeout(std::time::Duration::from_secs(2)).unwrap();
        let mut revision = 1;
        while flag.load(Ordering::Relaxed) && revision < 500 {
            revision += 1;
            let tx = db.transaction().unwrap();
            tx.execute("UPDATE tasks SET version = ?1 WHERE id = 'wal'", [revision])
                .unwrap();
            tx.execute("INSERT INTO events (task_id, event, revision, occurred_at) VALUES ('wal', 'write', ?1, 'now')", [revision]).unwrap();
            tx.commit().unwrap();
            if revision == 2 {
                ready_tx.send(()).unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
    });
    ready_rx
        .recv_timeout(std::time::Duration::from_secs(5))
        .unwrap();
    let start = std::time::Instant::now();
    let result = store.backup(&snapshot);
    running.store(false, Ordering::Relaxed);
    writer.join().unwrap();
    result.unwrap();
    assert!(start.elapsed() < std::time::Duration::from_secs(10));
    let restored = SqliteStore::open(&snapshot).unwrap();
    let version = restored.task("wal").unwrap().unwrap().version;
    let audit = restored.audit_metadata("wal").unwrap();
    assert_eq!(audit.last().unwrap().revision, Some(version));
    assert!(version >= 2);
    assert!(store.backup(&source).is_err());
    assert!(SqliteStore::open(&source)
        .unwrap()
        .task("wal")
        .unwrap()
        .is_some());
    drop(restored);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn storage_error_output_does_not_leak_secrets() {
    const SECRET: &str = "sensitive-token-739284";
    if std::env::var_os("JARVIS_ERROR_CHILD").is_some() {
        let dir =
            std::env::temp_dir().join(format!("jarvis-error-{}-{}", SECRET, std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut store = SqliteStore::create(&dir).unwrap();
        let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
        db.execute_batch("CREATE TRIGGER fail_secret BEFORE INSERT ON events BEGIN SELECT RAISE(ABORT, 'sensitive-token-739284'); END;").unwrap();
        let task = Task {
            id: SECRET.into(),
            version: 1,
            title: SECRET.into(),
        };
        let error = store.create_task(&task, SECRET, &[]).unwrap_err();
        eprintln!("{error} {error:?}");
        drop(db);
        drop(store);
        std::fs::remove_dir_all(dir).unwrap();
        return;
    }
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "storage_error_output_does_not_leak_secrets",
            "--nocapture",
        ])
        .env("JARVIS_ERROR_CHILD", "1")
        .output()
        .unwrap();
    assert!(output.status.success());
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(output.contains("storage operation failed"));
    assert!(!output.contains(SECRET));
}

#[test]
fn reopen_rejects_extra_schema_objects_and_foreign_key_violations() {
    for (name, sql) in [
        ("trigger", "CREATE TRIGGER evil AFTER INSERT ON tasks BEGIN UPDATE tasks SET title='changed'; END;"),
        ("sqlite-prefix-trigger", "CREATE TRIGGER sqliteXevil AFTER INSERT ON tasks BEGIN UPDATE tasks SET title='changed'; END;"),
        ("view", "CREATE VIEW evil AS SELECT * FROM tasks;"),
        ("foreign-key", "PRAGMA foreign_keys=OFF; INSERT INTO events (task_id, event) VALUES ('missing', 'orphan');"),
    ] {
        let dir = std::env::temp_dir().join(format!("jarvis-invalid-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        drop(SqliteStore::create(&dir).unwrap());
        let db = rusqlite::Connection::open(dir.join("jarvis.sqlite3")).unwrap();
        db.execute_batch(sql).unwrap();
        drop(db);
        assert!(SqliteStore::open(&dir).is_err(), "accepted {name}");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

#[test]
fn reopen_rejects_public_workspace_without_changing_permissions() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("jarvis-public-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    drop(SqliteStore::create(&dir).unwrap());
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(SqliteStore::open(&dir).is_err());
    assert_eq!(
        std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777,
        0o755
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn invalid_evidence_metadata_is_rejected_atomically() {
    use jarvis::storage::Evidence;
    let dir = std::env::temp_dir().join(format!("jarvis-invalid-metadata-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut store = SqliteStore::create(&dir).unwrap();
    let task = Task {
        id: "metadata".into(),
        version: 1,
        title: "test".into(),
    };
    for (provenance, observed_at, classification) in [
        (Some(""), None, None),
        (None, Some("not-a-time"), None),
        (None, Some("2026-02-30T12:00:00Z"), None),
        (None, None, Some("")),
    ] {
        let evidence = Evidence {
            reference: "ref".into(),
            provenance: provenance.map(str::to_owned),
            observed_at: observed_at.map(str::to_owned),
            classification: classification.map(str::to_owned),
        };
        assert!(store
            .create_task_with_evidence(&task, "created", &[evidence])
            .is_err());
        assert_eq!(store.task("metadata").unwrap(), None);
    }
    drop(store);
    assert_eq!(
        SqliteStore::open(&dir).unwrap().task("metadata").unwrap(),
        None
    );
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn reopen_rejects_integrity_errors_without_repairing_data() {
    let dir = std::env::temp_dir().join(format!("jarvis-integrity-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    drop(SqliteStore::create(&dir).unwrap());
    let path = dir.join("jarvis.sqlite3");
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("PRAGMA writable_schema=ON; UPDATE sqlite_schema SET sql=replace(sql, 'title TEXT NOT NULL', 'title TEXT') WHERE name='tasks';").unwrap();
    drop(db);
    let db = rusqlite::Connection::open(&path).unwrap();
    db.execute_batch("INSERT INTO tasks VALUES ('broken', 1, NULL); PRAGMA writable_schema=ON; UPDATE sqlite_schema SET sql=replace(sql, 'title TEXT)', 'title TEXT NOT NULL)') WHERE name='tasks';").unwrap();
    drop(db);
    let db = rusqlite::Connection::open(&path).unwrap();
    let check: String = db
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_ne!(check, "ok");
    drop(db);
    assert!(SqliteStore::open(&dir).is_err());
    let db = rusqlite::Connection::open(&path).unwrap();
    let count: i64 = db
        .query_row("SELECT count(*) FROM tasks WHERE id='broken'", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(count, 1);
    drop(db);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn backup_accepts_bare_relative_destination() {
    const CHILD: &str = "JARVIS_RELATIVE_BACKUP_TEST";
    if std::env::var_os(CHILD).is_some() {
        let store = SqliteStore::create(std::path::Path::new("source")).unwrap();
        store.backup(std::path::Path::new("snapshot")).unwrap();
        assert!(store.backup(std::path::Path::new("snapshot")).is_err());
        drop(store);
        assert!(SqliteStore::open(std::path::Path::new("snapshot")).is_ok());
        return;
    }
    let root = std::env::temp_dir().join(format!("jarvis-relative-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    private_dir(&root);
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "backup_accepts_bare_relative_destination"])
        .env(CHILD, "1")
        .current_dir(&root)
        .status()
        .unwrap();
    std::fs::remove_dir_all(root).unwrap();
    assert!(status.success());
}

#[test]
fn backup_rejects_shared_writable_parent() {
    use std::os::unix::fs::PermissionsExt;
    let root = std::env::temp_dir().join(format!("jarvis-backup-parent-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir(&root).unwrap();
    let store = SqliteStore::create(&root.join("source")).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(store.backup(&root.join("snapshot")).is_err());
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn restored_empty_ledger_issues_positive_reservations() {
    let root = std::env::temp_dir().join(format!("jarvis-empty-ledger-{}", std::process::id()));
    let snapshot = root.join("snapshot");
    let source = SqliteStore::create(&root).unwrap();
    source.backup(&snapshot).unwrap();
    drop(source);
    let mut restored = SqliteStore::open(&snapshot).unwrap();
    assert!(restored
        .reconcile_inference(-1, 0, 7, "wrong path")
        .is_err());
    assert!(restored.settle_tokens(-1, 0).is_err());
    assert!(restored.reserve_tokens(100, 1).unwrap().is_none());
    restored
        .reconcile_restore_marker(0, 7, 0, "offline records")
        .unwrap();
    let id = restored.reserve_tokens(100, 20).unwrap().unwrap();
    assert!(id > 0, "first reservation after restore: {id}");
    drop(restored);

    let mut store = SqliteStore::open(&snapshot).unwrap();
    assert_eq!(store.pending_inference().unwrap()[0]["id"], id);
    assert!(store.reserve_tokens(100, 1).unwrap().is_none());
    store.reconcile_inference(id, 20, 23, "usage").unwrap();
    assert!(store.reserve_tokens(100, 71).unwrap().is_none());
    let next = store.reserve_tokens(100, 70).unwrap().unwrap();
    assert!(next > id);
    store.settle_tokens(next, 70).unwrap();
    assert!(store.pending_inference().unwrap().is_empty());
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn legacy_zero_reservation_blocks_dispatch_and_agent_completion() {
    use jarvis::storage::StorageError;
    use jarvis::tool_policy::{Broker, BrokerError, DataClass, Scope, TaskContract, ToolRequest};
    use std::time::{Duration, SystemTime};

    let root = std::env::temp_dir().join(format!("jarvis-zero-fence-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    let task = Task {
        id: "task".into(),
        version: 1,
        title: "test".into(),
    };
    store.create_task(&task, "created", &[]).unwrap();
    store.initialize_tool_budget(1).unwrap();
    let request = ToolRequest {
        tool: "read".into(),
        action: "read".into(),
        resource: "mock/item".into(),
        data_class: DataClass::Public,
        arguments: serde_json::json!({"text":""}),
    };
    let contract = TaskContract {
        scopes: vec![Scope::Read],
        tool: request.tool.clone(),
        action: request.action.clone(),
        resource: request.resource.clone(),
        denied_resources: vec![],
        data_class: request.data_class,
        permitted_text: String::new(),
        expires_at: SystemTime::now() + Duration::from_secs(300),
    };
    store
        .issue_tool_approval("read", "task", 1, &request, contract.expires_at)
        .unwrap();
    assert!(store.agent_step("task", 1, 2, 1).unwrap());
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute_batch(
        "INSERT INTO inference_budget_limit VALUES (1,100);
         INSERT INTO inference_budget(id,tokens,pending) VALUES (-1,0,0),(0,20,1);",
    )
    .unwrap();
    let other = SqliteStore::open(&root).unwrap();
    let mut broker = Broker::with_approval(contract, other, "read".into(), "task".into(), 1);
    assert_eq!(
        broker.call(&request),
        Err(BrokerError::ReconciliationRequired)
    );
    assert!(matches!(
        store.finish_agent_step("task", 1, false, true),
        Err(StorageError::ReconciliationRequired)
    ));
    assert_eq!(store.center_usage().unwrap()["tool"]["used"], 0);
    store.reconcile_inference(0, 20, 20, "record").unwrap();
    assert!(broker.call(&request).is_ok());
    store.finish_agent_step("task", 1, false, true).unwrap();
    drop(broker);
    drop(db);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn reconciling_zero_cannot_make_an_old_claim_retryable() {
    let root = std::env::temp_dir().join(format!("jarvis-zero-claim-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute_batch("INSERT INTO inference_budget(id,tokens,pending) VALUES (-1,0,0);")
        .unwrap();
    for id in ["old", "fresh"] {
        let task = Task {
            id: id.into(),
            version: 1,
            title: id.into(),
        };
        store.create_task(&task, "created", &[]).unwrap();
        store.enqueue_task(id, id).unwrap();
    }
    assert!(store.claim_task("old").unwrap());
    // Legacy claims used zero both for an empty ledger and its first generation.
    db.execute_batch(
        "UPDATE task_queue SET claim_budget_id=0 WHERE task_id='old';
         INSERT INTO inference_budget(id,tokens,pending) VALUES (0,20,1);",
    )
    .unwrap();
    assert!(!store.recover_task("old").unwrap());
    store.reconcile_inference(0, 20, 20, "record").unwrap();
    assert!(!store.recover_task("old").unwrap());
    store
        .close_recovered_task("old", jarvis::storage::RecoveryOutcome::Succeeded, "record")
        .unwrap();
    assert!(store.claim_task("fresh").unwrap());
    assert!(store.recover_task("fresh").unwrap());
    drop(db);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn restored_backup_blocks_budget_even_without_pending_reservations() {
    let root = std::env::temp_dir().join(format!("jarvis-backup-budget-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir(&root).unwrap();
    let mut store = SqliteStore::create(&root.join("source")).unwrap();
    store.provision_tool_budget(5).unwrap();
    let id = store.reserve_tokens(100, 10).unwrap().unwrap();
    store.settle_tokens(id, 5).unwrap();
    store.backup(&root.join("snapshot")).unwrap();
    let mut restored = SqliteStore::open(&root.join("snapshot")).unwrap();
    assert!(restored.reserve_tokens(100, 1).unwrap().is_none());
    assert!(restored.settle_tokens(-1, 0).is_err());
    assert!(restored.reserve_tokens(100, 1).unwrap().is_none());
    // Reconcile through the audited owner API rather than bypassing it with SQL;
    // snapshot usage and omitted usage must both remain charged after reopen.
    assert!(restored
        .reconcile_restore_marker(1, 20, 6, "wrong expected marker")
        .is_err());
    assert!(restored.reserve_tokens(100, 1).unwrap().is_none());
    assert!(restored
        .reconcile_restore_marker(0, 20, 6, "offline usage records")
        .is_ok());
    assert!(restored
        .reconcile_restore_marker(0, 20, 0, "duplicate")
        .is_err());
    drop(restored);
    let db = rusqlite::Connection::open(root.join("snapshot/jarvis.sqlite3")).unwrap();
    let marker: (i64, i64) = db
        .query_row(
            "SELECT tokens, pending FROM inference_budget WHERE id=-1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(marker, (20, 0));
    let audits: i64 = db.query_row("SELECT count(*) FROM budget_audit WHERE json_valid(kind) AND json_extract(kind, '$.id')=-1 AND json_extract(kind, '$.omitted_tool_calls')=6 AND json_extract(kind, '$.evidence')='offline usage records' AND old_limit=0 AND new_limit=20", [], |r| r.get(0)).unwrap();
    assert_eq!(audits, 1);
    let used: i64 = db
        .query_row("SELECT used FROM tool_budget", [], |r| r.get(0))
        .unwrap();
    assert_eq!(used, 6);
    let limit: i64 = db
        .query_row("SELECT call_limit FROM tool_budget", [], |r| r.get(0))
        .unwrap();
    assert_eq!(limit, 5);
    drop(db);
    let mut restored = SqliteStore::open(&root.join("snapshot")).unwrap();
    assert!(restored.update_budget("tool", 5, 6).is_ok());
    assert!(restored.reserve_tokens(100, 76).unwrap().is_none());
    assert!(restored.reserve_tokens(100, 75).unwrap().is_some());
    drop(restored);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn restore_marker_audit_failure_rolls_back_all_charges() {
    let root = std::env::temp_dir().join(format!("jarvis-restore-audit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut source = SqliteStore::create(&root.join("source")).unwrap();
    source.provision_tool_budget(5).unwrap();
    source.backup(&root.join("snapshot")).unwrap();
    drop(source);
    let mut restored = SqliteStore::open(&root.join("snapshot")).unwrap();
    let db = rusqlite::Connection::open(root.join("snapshot/jarvis.sqlite3")).unwrap();
    let audits_before: i64 = db
        .query_row("SELECT count(*) FROM budget_audit", [], |r| r.get(0))
        .unwrap();
    db.execute_batch("CREATE TRIGGER reject_restore_audit BEFORE INSERT ON budget_audit BEGIN SELECT RAISE(ABORT, 'audit failed'); END;").unwrap();
    assert!(restored
        .reconcile_restore_marker(0, 20, 3, "offline records")
        .is_err());
    db.execute_batch("DROP TRIGGER reject_restore_audit;")
        .unwrap();
    drop(db);
    drop(restored);
    let mut restored = SqliteStore::open(&root.join("snapshot")).unwrap();
    let db = rusqlite::Connection::open(root.join("snapshot/jarvis.sqlite3")).unwrap();
    let marker: (i64, i64) = db
        .query_row(
            "SELECT tokens, pending FROM inference_budget WHERE id=-1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let used: i64 = db
        .query_row("SELECT used FROM tool_budget WHERE id=1", [], |r| r.get(0))
        .unwrap();
    let audits: i64 = db
        .query_row("SELECT count(*) FROM budget_audit", [], |r| r.get(0))
        .unwrap();
    assert_eq!(marker, (0, 1));
    assert_eq!(used, 0);
    assert_eq!(audits, audits_before);
    assert!(restored.reserve_tokens(100, 1).unwrap().is_none());
    drop(db);
    drop(restored);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn owner_closes_unqueued_restored_task_without_replay() {
    use jarvis::storage::RecoveryOutcome;
    let root = std::env::temp_dir().join(format!("jarvis-unqueued-close-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let mut source = SqliteStore::create(&root.join("source")).unwrap();
    source
        .create_task(
            &Task {
                id: "task".into(),
                version: 1,
                title: "task".into(),
            },
            r#"{"type":"task_recovery_closed"}"#,
            &[],
        )
        .unwrap();
    source.backup(&root.join("snapshot")).unwrap();
    source.enqueue_task("task", "resource").unwrap();
    assert!(source.claim_task("task").unwrap());
    let mut restored = SqliteStore::open(&root.join("snapshot")).unwrap();
    assert!(restored
        .close_recovered_task("task", RecoveryOutcome::Succeeded, "evidence")
        .is_err());
    restored
        .reconcile_restore_marker(0, 7, 0, "omitted usage")
        .unwrap();
    restored
        .close_recovered_task("task", RecoveryOutcome::Succeeded, "evidence")
        .unwrap();
    assert!(restored
        .close_recovered_task("task", RecoveryOutcome::Succeeded, "again")
        .is_err());
    assert!(restored.enqueue_task("task", "resource").is_err());
    drop(restored);
    let mut restored = SqliteStore::open(&root.join("snapshot")).unwrap();
    assert!(restored.enqueue_task("task", "resource").is_err());
    let db = rusqlite::Connection::open(root.join("snapshot/jarvis.sqlite3")).unwrap();
    let events: i64 = db.query_row("SELECT count(*) FROM events WHERE task_id='task' AND json_valid(event) AND json_extract(event, '$.type')='task_recovery_closed'", [], |r| r.get(0)).unwrap();
    assert_eq!(events, 2);
    drop(db);
    drop(restored);
    drop(source);
    std::fs::remove_dir_all(root).unwrap();
}
