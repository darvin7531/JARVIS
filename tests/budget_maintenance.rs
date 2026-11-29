use jarvis::storage::SqliteStore;
use rusqlite::Connection;
use std::{fs, process::Command};

#[test]
fn offline_budget_change_is_audited_and_conflicts_fail_closed() {
    let root = std::env::temp_dir().join(format!("jarvis-maintenance-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let mut store = SqliteStore::create(&root).unwrap();
    store.initialize_tool_budget(5).unwrap();
    let id = store.reserve_tokens(100, 30).unwrap().unwrap();
    drop(store);
    let run = |kind: &str, old: &str, new: &str, confirm: &str| {
        Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["budget", "update", "--workspace"])
            .arg(&root)
            .args(["--kind", kind, "--expected", old, "--new", new, confirm])
            .status()
            .unwrap()
            .success()
    };
    assert!(!run("inference", "100", "29", "--workers-stopped"));
    assert!(!run("inference", "100", "150", "--not-confirmed"));
    assert!(run("inference", "100", "150", "--workers-stopped"));
    assert!(!run("inference", "100", "160", "--workers-stopped"));
    assert!(run("tool", "5", "7", "--workers-stopped"));
    assert!(!run(
        "tool",
        "7",
        "18446744073709551615",
        "--workers-stopped"
    ));
    let db = Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let state: (i64, i64, i64, i64) = db.query_row("SELECT (SELECT tokens FROM inference_budget_limit), (SELECT call_limit FROM tool_budget), (SELECT count(*) FROM budget_audit), (SELECT pending FROM inference_budget WHERE id=?1)", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
    assert_eq!(state, (150, 7, 2, 1));
    let audit: (String, i64, i64, i64) = db
        .query_row(
            "SELECT kind, old_limit, new_limit, accounted FROM budget_audit ORDER BY id LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(audit, ("inference".into(), 100, 150, 30));
    drop(db);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn audit_failure_rolls_back_the_limit() {
    let root = std::env::temp_dir().join(format!(
        "jarvis-maintenance-rollback-{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&root);
    let mut store = SqliteStore::create(&root).unwrap();
    store.initialize_tool_budget(5).unwrap();
    let db = Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_audit BEFORE INSERT ON budget_audit BEGIN SELECT RAISE(ABORT, 'failed'); END;").unwrap();
    assert!(store.update_budget("tool", 5, 7).is_err());
    let value: i64 = db
        .query_row("SELECT call_limit FROM tool_budget", [], |r| r.get(0))
        .unwrap();
    assert_eq!(value, 5);
    drop(db);
    drop(store);
    fs::remove_dir_all(root).unwrap();
}
