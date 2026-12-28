use super::*;
use std::fs;
use std::os::unix::fs::OpenOptionsExt;

pub(super) fn create_private(path: &Path) -> Result<()> {
    fs::File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)
        .map_err(|_| DENIED)?;
    Ok(())
}

// A trusted, rolling recovery copy. Both databases use SQLite rollback journals.
fn connect(db: &Connection, root: &Path) -> Result<()> {
    let path = root.join("memory.recovery");
    if !path.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err(DENIED);
    }
    db.execute("ATTACH ? AS rescue", [path.to_str().ok_or(DENIED)?])?;
    for query in ["PRAGMA main.journal_mode", "PRAGMA rescue.journal_mode"] {
        if db.query_row(query, [], |row| row.get::<_, String>(0))? != "delete" {
            return Err(DENIED);
        }
    }
    db.execute_batch("PRAGMA rescue.secure_delete=ON; PRAGMA rescue.synchronous=FULL;")?;
    Ok(())
}

pub(super) fn attach(db: &Connection, root: &Path, create: bool) -> Result<()> {
    let enabled: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='recovery_id')",
        [],
        |row| row.get(0),
    )?;
    if create {
        if !enabled {
            create_private(&root.join("memory.recovery"))?;
            connect(db, root)?;
        }
        return Ok(());
    }
    if !enabled {
        return Ok(());
    }
    connect(db, root)?;
    let valid: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM recovery_id JOIN rescue.anchor USING(token))",
        [],
        |row| row.get(0),
    )?;
    if !valid {
        return Err(DENIED);
    }
    db.execute_batch(
        "CREATE TEMP TRIGGER save_new AFTER INSERT ON main.entries BEGIN
           INSERT INTO saved SELECT * FROM entries WHERE id=new.id; END;
         CREATE TEMP TRIGGER save_edit AFTER UPDATE ON main.entries BEGIN
           DELETE FROM saved WHERE id=new.id;
           INSERT INTO saved SELECT * FROM entries WHERE id=new.id; END;
         CREATE TEMP TRIGGER save_alias AFTER INSERT ON main.hosts BEGIN
           INSERT INTO aliases VALUES(new.alias,new.host); END;
         CREATE TEMP TRIGGER drop_alias AFTER DELETE ON main.hosts BEGIN
           DELETE FROM aliases WHERE alias=old.alias; END;",
    )?;
    Ok(())
}

pub(super) fn backup(db: &Connection) -> Result<Value> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS recovery_id(token TEXT PRIMARY KEY);
         DELETE FROM recovery_id;
         INSERT INTO recovery_id VALUES(lower(hex(randomblob(32))));
         DROP TABLE IF EXISTS rescue.anchor;
         DROP TABLE IF EXISTS rescue.saved;
         DROP TABLE IF EXISTS rescue.aliases;
         CREATE TABLE rescue.anchor AS SELECT * FROM main.recovery_id;
         CREATE TABLE rescue.saved AS SELECT * FROM main.entries;
         CREATE UNIQUE INDEX rescue.saved_id ON saved(id);
         CREATE TABLE rescue.aliases AS SELECT * FROM main.hosts;",
    )?;
    let token: String = db.query_row("SELECT token FROM recovery_id", [], |row| row.get(0))?;
    Ok(json!({"digest":token}))
}

pub(super) fn restore(root: &Path, token: &str) -> Result<()> {
    let target = root.join("memory.sqlite3");
    let staging = root.join("memory.restoring");
    let meta = root.symlink_metadata().map_err(|_| DENIED)?;
    if !meta.is_dir()
        || meta.mode() & 0o077 != 0
        || meta.uid() != unsafe { libc::geteuid() }
        || token.len() != 64
        || target.try_exists().map_err(|_| DENIED)?
    {
        return Err(DENIED);
    }
    jarvis::storage::SqliteStore::open(root).map_err(|_| DENIED)?;
    create_private(&staging)?;
    let result = (|| {
        let mut db = Connection::open_with_flags(
            &staging,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.execute_batch("PRAGMA trusted_schema=OFF;")?;
        schema(&mut db, true)?;
        connect(&db, root)?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let saved: String = tx.query_row("SELECT token FROM rescue.anchor", [], |r| r.get(0))?;
        if token != saved {
            return Err(DENIED);
        }
        tx.execute_batch(
            "INSERT INTO hosts SELECT * FROM rescue.aliases;
             INSERT INTO entries SELECT * FROM rescue.saved;
             CREATE TABLE recovery_id(token TEXT PRIMARY KEY);
             INSERT INTO recovery_id SELECT * FROM rescue.anchor;",
        )?;
        tx.commit()?;
        drop(db);
        fs::hard_link(&staging, target).map_err(|_| DENIED)?;
        Ok(())
    })();
    fs::remove_file(staging).map_err(|_| DENIED)?;
    result
}
