//! One writer for a whole tick, short transactions for admission and publication.
use super::*;
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use std::fs::File;
use std::os::unix::fs::OpenOptionsExt;

pub(super) struct Ledger {
    db: Connection,
    lock: File,
}

fn private_file(path: &Path) -> Result<File> {
    match File::options()
        .create_new(true)
        .read(true)
        .write(true)
        .mode(0o600)
        .open(path)
    {
        Ok(file) => Ok(file),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => crate::world::owner_file(path),
        Err(_) => Err(STORAGE),
    }
}

impl Ledger {
    pub(super) fn open(root: &Path) -> Result<Self> {
        let meta = root.symlink_metadata().map_err(|_| INVALID)?;
        if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
            return Err(INVALID);
        }
        let lock = private_file(&root.join("proactive.lock"))?;
        let path = root.join("proactive.sqlite3");
        let initialized = lock.metadata().map_err(|_| STORAGE)?.len() != 0;
        if initialized {
            // Fail closed on loss of the dedup ledger, even if an old policy remains.
            if crate::world::owner_file(&path)?
                .metadata()
                .map_err(|_| STORAGE)?
                .len()
                == 0
            {
                return Err(STORAGE);
            }
        } else {
            drop(private_file(&path)?);
        }
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .map_err(|_| STORAGE)?;
        // Match SqliteStore::inspect while another process commits a notice or initializes the ledger.
        db.busy_timeout(std::time::Duration::from_secs(1))
            .map_err(|_| STORAGE)?;
        db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA secure_delete=ON;")
            .map_err(|_| STORAGE)?;
        // A published marker means initialization committed. Inbox readers must not
        // compete with the scheduler for a write reservation on every open.
        if initialized {
            return Ok(Self { db, lock });
        }
        db.execute_batch(
            "BEGIN IMMEDIATE;
             CREATE TABLE IF NOT EXISTS control (
                id INTEGER PRIMARY KEY CHECK(id=1), paused INTEGER NOT NULL, cursor TEXT);
             INSERT OR IGNORE INTO control VALUES(1,0,NULL);
             CREATE TABLE IF NOT EXISTS rules (
                id TEXT PRIMARY KEY, binding TEXT NOT NULL, last_ms INTEGER NOT NULL, used INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS notices (
                id INTEGER PRIMARY KEY, rule TEXT NOT NULL, occurrence TEXT NOT NULL,
                created_ms INTEGER NOT NULL, outcome TEXT, report TEXT,
                suggest INTEGER NOT NULL, acknowledged INTEGER NOT NULL DEFAULT 0,
                UNIQUE(rule,occurrence)); COMMIT;",
        )
        .map_err(|_| STORAGE)?;
        if lock.metadata().map_err(|_| STORAGE)?.len() == 0 {
            let mut marker = File::options()
                .write(true)
                .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
                .open(root.join("proactive.lock"))
                .map_err(|_| STORAGE)?;
            marker.write_all(b"1").map_err(|_| STORAGE)?;
            marker.sync_all().map_err(|_| STORAGE)?;
        }
        Ok(Self { db, lock })
    }

    pub(super) fn lock(&self) -> Result<bool> {
        match self.lock.try_lock() {
            Ok(()) => Ok(true),
            Err(std::fs::TryLockError::WouldBlock) => Ok(false),
            Err(_) => Err(STORAGE),
        }
    }

    pub(super) fn paused(&self) -> Result<bool> {
        self.db
            .query_row("SELECT paused FROM control", [], |r| r.get(0))
            .map_err(|_| STORAGE)
    }

    pub(super) fn set_paused(&self, value: bool) -> Result<()> {
        self.db
            .execute("UPDATE control SET paused=?", [value])
            .map_err(|_| STORAGE)?;
        Ok(())
    }

    pub(super) fn interrupted(&self) -> Result<bool> {
        let count = self
            .db
            .execute(
                "UPDATE notices SET outcome='reconciliation_required' WHERE outcome IS NULL",
                [],
            )
            .map_err(|_| STORAGE)?;
        Ok(count != 0)
    }

    pub(super) fn ordered<'a>(&self, policy: &'a Policy) -> Result<Vec<&'a Rule>> {
        let cursor: Option<String> = self
            .db
            .query_row("SELECT cursor FROM control", [], |r| r.get(0))
            .map_err(|_| STORAGE)?;
        let mut rules: Vec<_> = policy.rules.iter().collect();
        if let Some(i) = rules.iter().position(|r| Some(&r.id) == cursor.as_ref()) {
            rules.rotate_left(i + 1);
        }
        Ok(rules)
    }

    pub(super) fn reserve(
        &mut self,
        rule: &Rule,
        key: &str,
        at: u64,
        initiative: &Initiative,
    ) -> Result<Option<i64>> {
        let binding = serde_json::to_string(rule).map_err(|_| INVALID)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| STORAGE)?;
        let previous: Option<(String, i64, u32)> = tx
            .query_row(
                "SELECT binding,last_ms,used FROM rules WHERE id=?",
                [&rule.id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|_| STORAGE)?;
        let used = match previous {
            Some((prior, last, used)) => {
                if prior != binding {
                    return Err(Error::Chat("proactive_rule_changed"));
                }
                if used >= rule.budget || at < (last as u64).saturating_add(rule.cooldown_ms) {
                    return Ok(None);
                }
                used
            }
            None => 0,
        };
        let blocked: bool = tx
            .query_row(
                "SELECT paused OR EXISTS(SELECT 1 FROM notices WHERE rule=? AND occurrence=?)
             OR (SELECT count(*) FROM notices WHERE acknowledged=0)>=128
             OR (?=0 AND (SELECT count(*) FROM rules)>=256) FROM control",
                params![rule.id, key, used],
                |r| r.get(0),
            )
            .map_err(|_| STORAGE)?;
        if blocked {
            return Ok(None);
        }
        let suggest = used == 1
            && matches!(rule.trigger, Trigger::Incident { .. })
            && *initiative == Initiative::Suggestions;
        let outcome = matches!(rule.action, Action::Notify {}).then_some("notified");
        tx.execute(
            "INSERT INTO notices(rule,occurrence,created_ms,outcome,suggest) VALUES(?,?,?,?,?)",
            params![rule.id, key, at as i64, outcome, suggest],
        )
        .map_err(|_| STORAGE)?;
        let id = tx.last_insert_rowid();
        tx.execute(
            "INSERT INTO rules VALUES(?,?,?,1) ON CONFLICT(id) DO UPDATE SET
             last_ms=excluded.last_ms,used=rules.used+1",
            params![rule.id, binding, at as i64],
        )
        .map_err(|_| STORAGE)?;
        tx.execute("UPDATE control SET cursor=?", [&rule.id])
            .map_err(|_| STORAGE)?;
        tx.commit().map_err(|_| STORAGE)?;
        Ok(Some(id))
    }

    pub(super) fn finish(&self, id: i64, outcome: &str, report: Value) -> Result<()> {
        if outcome == "notified" {
            return Ok(());
        }
        let payload = report.to_string();
        if payload.len() > 16384 {
            return Err(STORAGE);
        }
        let changed = self
            .db
            .execute(
                "UPDATE notices SET outcome=?,report=? WHERE id=? AND outcome IS NULL",
                params![outcome, payload, id],
            )
            .map_err(|_| STORAGE)?;
        (changed == 1).then_some(()).ok_or(STORAGE)
    }

    pub(super) fn inbox(&self) -> Result<Value> {
        let mut stmt = self
            .db
            .prepare(
                "SELECT id,rule,occurrence,created_ms,outcome,suggest,report FROM notices
             WHERE acknowledged=0 AND outcome IS NOT NULL ORDER BY id LIMIT 128",
            )
            .map_err(|_| STORAGE)?;
        let mut rows = stmt.query([]).map_err(|_| STORAGE)?;
        let mut notices = Vec::new();
        while let Some(row) = rows.next().map_err(|_| STORAGE)? {
            let raw: Option<String> = row.get(6).map_err(|_| STORAGE)?;
            let report: Value =
                serde_json::from_str(raw.as_deref().unwrap_or("null")).map_err(|_| STORAGE)?;
            notices.push(json!({
                "id":row.get::<_,i64>(0).map_err(|_| STORAGE)?,
                "rule":row.get::<_,String>(1).map_err(|_| STORAGE)?,
                "occurrence":row.get::<_,String>(2).map_err(|_| STORAGE)?,
                "created_ms":row.get::<_,i64>(3).map_err(|_| STORAGE)?,
                "outcome":row.get::<_,String>(4).map_err(|_| STORAGE)?,
                "suggest_plugin":row.get::<_,bool>(5).map_err(|_| STORAGE)?,
                "report":report
            }));
        }
        Ok(json!({"notifications":notices,"paused":self.paused()?}))
    }

    pub(super) fn ack(&self, id: i64) -> Result<()> {
        let changed = self
            .db
            .execute(
                "UPDATE notices SET acknowledged=1,report=NULL WHERE id=? AND outcome IS NOT NULL",
                [id],
            )
            .map_err(|_| STORAGE)?;
        (changed == 1).then_some(()).ok_or(INVALID)
    }
}
