use jarvis::storage::SqliteStore;

#[test]
fn proposal_schema_is_durable() {
    let dir = tempfile::tempdir().unwrap();
    drop(SqliteStore::create(dir.path()).unwrap());
    let db = rusqlite::Connection::open(dir.path().join("jarvis.sqlite3")).unwrap();
    let exists: bool = db.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='tool_proposals')", [], |r| r.get(0)).unwrap();
    assert!(exists, "durable proposal table missing");
}
