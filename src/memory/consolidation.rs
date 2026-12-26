//! Reduce only Core-verified episodes, never a summary or a model report.
use super::*;

pub(super) fn episodes(db: &Connection, host: &str) -> Result<Vec<(i64, i64)>> {
    let mut stmt = db.prepare(
        "SELECT id,expires FROM entries WHERE host=? AND episode=1 AND body IS NOT NULL
         AND observed<=unixepoch() AND expires>unixepoch() ORDER BY id DESC LIMIT 65",
    )?;
    let rows = stmt.query_map([host], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

pub(super) fn reflect(db: &Connection, host: &str, batch: &[(i64, i64)]) -> Result<Value> {
    let mut report = json!({"expires":batch.iter().map(|(_, expiry)| expiry).min(),
        "observations":batch.len(),"status":"insufficient_or_conflicting"});
    let pair = match skills::evidence(db, host, None) {
        Ok((ids, _)) => json!(ids),
        Err(Error::Chat("memory_denied")) => return Ok(report),
        Err(error) => return Err(error),
    };
    // Do not propose a replacement on every read or revive rejected evidence.
    let previous: Option<(String, String)> = db
        .query_row(
            "SELECT digest,state FROM bundles WHERE host=? AND name='verify-host'
             AND (state='active' OR json_extract(content,'$.learning.episodes')=?)
             ORDER BY (state='active') DESC,id DESC LIMIT 1",
            params![host, pair.to_string()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let hash = match previous {
        Some((_, state)) if state != "draft" => {
            report["status"] = json!("already_reviewed");
            return Ok(report);
        }
        Some((hash, _)) => {
            skills::load(db, host, &hash)?;
            json!(hash)
        }
        None => skills::manage(db, "learn", host, &[])?["digest"].take(),
    };
    report["episodes"] = pair;
    report["status"] = json!("owner_review_required");
    report["draft"] = hash;
    Ok(report)
}
