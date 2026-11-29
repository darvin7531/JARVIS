use jarvis::storage::SqliteStore;
use rusqlite::Connection;
use std::fs;

#[test]
fn audit_failure_rolls_back_and_restore_marker_cannot_be_settled() {
    let root =
        std::env::temp_dir().join(format!("jarvis-reconcile-rollback-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let mut store = SqliteStore::create(&root).unwrap();
    let id = store.reserve_tokens(100, 30).unwrap().unwrap();
    let db = Connection::open(root.join("jarvis.sqlite3")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_reconcile_audit BEFORE INSERT ON budget_audit BEGIN SELECT RAISE(ABORT, 'fail'); END;").unwrap();
    assert!(store.reconcile_inference(id, 30, 40, "record").is_err());
    let row: (i64, i64) = db
        .query_row(
            "SELECT tokens,pending FROM inference_budget WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(row, (30, 1));
    db.execute_batch("DROP TRIGGER fail_reconcile_audit; INSERT INTO inference_budget (id,tokens,pending) VALUES (-1,0,1);").unwrap();
    assert!(store.reconcile_inference(-1, 0, 10, "record").is_err());
    drop(store);
    drop(db);
    let mut reopened = SqliteStore::open(&root).unwrap();
    assert!(reopened.reserve_tokens(100, 1).unwrap().is_none());
    drop(reopened);
    fs::remove_dir_all(root).unwrap();
}
