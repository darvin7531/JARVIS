use super::*;

pub(super) const VERSION: i64 = 3;

pub(super) fn migrate(db: &mut Connection) -> Result<()> {
    let version = |c: &Connection| c.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0));
    if version(db)? == VERSION {
        return Ok(());
    }
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    match version(&tx)? {
        0 => tx.execute_batch(
            "ALTER TABLE entries ADD COLUMN revision INTEGER NOT NULL DEFAULT 1;
             ALTER TABLE entries ADD COLUMN corrected INTEGER NOT NULL DEFAULT 0;
             PRAGMA user_version=1;",
        )?,
        1 | 2 => (),
        3 => return Ok(()),
        _ => return Err(DENIED),
    }
    if tx.prepare("SELECT kind FROM entries").is_err() {
        tx.execute_batch(
            "ALTER TABLE entries ADD COLUMN kind TEXT NOT NULL DEFAULT 'note';
             UPDATE entries SET kind='episode' WHERE episode=1;",
        )?;
    }
    tx.execute_batch(
        "DELETE FROM bundles WHERE EXISTS (
            SELECT 1 FROM json_each(bundles.content,'$.learning.episodes') AS pin
            JOIN entries ON entries.id=pin.value
            WHERE entries.host=bundles.host AND entries.body IS NULL);
         PRAGMA user_version=3;",
    )?;
    tx.commit()?;
    Ok(())
}

pub(super) fn valid(class: &str, body: &str, confidence: Option<u8>) -> bool {
    Classification::parse(class) == Some(Classification::Public)
        && !body.trim().is_empty()
        && body.len() <= 2048
        && !body.contains('\0')
        && confidence.is_none_or(|c| c <= 100)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Correction {
    pub(super) classification: String,
    pub(super) text: String,
    pub(super) confidence: Option<u8>,
}

pub(super) fn correct(
    db: &Connection,
    host: &str,
    id: &str,
    revision: &str,
    edit: Correction,
) -> Result<Value> {
    let id: i64 = id.parse().map_err(|_| DENIED)?;
    let revision: i64 = revision.parse().map_err(|_| DENIED)?;
    if !valid(&edit.classification, &edit.text, edit.confidence) {
        return Err(DENIED);
    }
    let next = revision.checked_add(1).ok_or(DENIED)?;
    if db.execute(
        "UPDATE entries SET body=?,confidence=?,corrected=1,revision=?
         WHERE host=? AND id=? AND revision=? AND episode=0 AND body IS NOT NULL
         AND observed<=unixepoch() AND expires>unixepoch()",
        params![
            edit.text,
            edit.confidence.unwrap_or(0),
            next,
            host,
            id,
            revision
        ],
    )? != 1
    {
        return Err(DENIED);
    }
    let mut result = json!({"id":id,"revision":next});
    let procedure: bool = db.query_row(
        "SELECT kind='procedure' FROM entries WHERE id=? AND host=?",
        params![id, host],
        |r| r.get(0),
    )?;
    if procedure {
        match skills::learn(db, host, Some(([id, next], &edit.text))) {
            Ok(proposal) => result["proposal"] = proposal,
            Err(Error::Chat("memory_denied")) => {
                result["reason"] = json!("insufficient_or_conflicting")
            }
            Err(error) => return Err(error),
        }
    }
    Ok(result)
}

pub(super) fn record(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(json!({
        "id":row.get::<_,i64>("id")?, "host":row.get::<_,String>("host")?,
        "source":row.get::<_,String>("source")?, "classification":"public",
        "observed_at":row.get::<_,i64>("observed")?, "expires_at":row.get::<_,i64>("expires")?,
        "text":row.get::<_,String>("body")?, "episode":row.get::<_,bool>("episode")?,
        "evidence_sha256":row.get::<_,Option<String>>("evidence")?,
        "confidence":row.get::<_,u8>("confidence")?, "untrusted":true,
        "revision":row.get::<_,i64>("revision")?, "corrected":row.get::<_,bool>("corrected")?,
        "kind":row.get::<_,String>("kind")?, "stale":row.get::<_,bool>("stale")?
    }))
}

pub(super) fn export(db: &Connection, host: &str, after: &str) -> Result<Value> {
    let after: i64 = after.parse().map_err(|_| DENIED)?;
    if after < 0 {
        return Err(DENIED);
    }
    let mut stmt = db.prepare(
        "SELECT *, observed>unixepoch() OR expires<=unixepoch() AS stale FROM entries
         WHERE host=? AND body IS NOT NULL AND id>? ORDER BY id LIMIT 32",
    )?;
    let rows = stmt.query_map(params![host, after], record)?;
    Ok(Value::Array(rows.collect::<rusqlite::Result<_>>()?))
}
