//! One stateless tool per bundle. The owner, not the package, supplies checks and grants.
use super::*;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(in crate::memory) struct Manifest {
    id: String,
    version: u32,
    host: String,
    abi: String,
    artifact_sha256: String,
    source: String,
    provenance: String,
    dependencies: Vec<String>,
    tool_id: String,
    entrypoint: String,
    requested: Vec<String>,
    data_class: String,
    limits: Limits,
    state: String,
    tests: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Limits {
    bytes: usize,
    instructions: usize,
    stack: usize,
    timeout_ms: u32,
}

// Only an absent field selects the legacy format; explicit null is not a manifest.
pub(in crate::memory) fn present<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> std::result::Result<Option<Manifest>, D::Error> {
    Manifest::deserialize(deserializer).map(Some)
}

impl Manifest {
    pub(in crate::memory) fn validate(&self, host: &str, name: &str, code: &str) -> Result<()> {
        if self.id != name
            || self.version == 0
            || self.host != host
            || self.abi != "formula-v1"
            || self.artifact_sha256 != digest(code)
            || self.source != "SKILL.md"
            || self.provenance != "owner-local"
            || !self.dependencies.is_empty()
            || self.tool_id != format!("skill.{name}")
            || self.entrypoint != "eval(i64)->i64"
            || self.requested != ["run-public"]
            || self.data_class != "public"
            || self.limits.bytes != MAX_BYTES
            || self.limits.instructions != MAX_INSTRUCTIONS
            || self.limits.stack != STACK
            || self.limits.timeout_ms != 2000
            || self.state != "stateless"
            || self.tests != "owner-v1"
            || name == "verify-host"
            || jarvis::tool_policy::tool_schema(name).is_some()
        {
            return Err(DENIED);
        }
        Ok(())
    }
}

pub(in crate::memory) fn check_id(
    db: &Connection,
    host: &str,
    name: &str,
    manifest: Option<&Manifest>,
) -> Result<()> {
    // Never let an unversioned package take over a manifest ID, or vice versa.
    let conflict: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM bundles WHERE host=?1 AND name=?2 AND (
         (json_extract(content,'$.manifest.version') IS NULL) != (?3 IS NULL)
         OR json_extract(content,'$.manifest.version')=?3))",
        params![host, name, manifest.map(|m| m.version)],
        |r| r.get(0),
    )?;
    if conflict {
        return Err(DENIED);
    }
    Ok(())
}

pub(in crate::memory) fn init(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS formula_checks(digest TEXT PRIMARY KEY, evidence TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS formula_review(
            digest TEXT PRIMARY KEY, vectors TEXT NOT NULL, approved TEXT, granted TEXT);
         CREATE TRIGGER IF NOT EXISTS retire_formula AFTER UPDATE OF state ON bundles
         WHEN (OLD.state='active' AND NEW.state!='active') OR NEW.state='revoked' BEGIN
           UPDATE formula_review SET granted=NULL WHERE digest=OLD.digest;
         END;",
    )?;
    Ok(())
}

pub(super) fn record(db: &Connection, hash: &str, vectors: &str) -> Result<()> {
    db.execute(
        "INSERT INTO formula_review(digest,vectors) VALUES(?,?) ON CONFLICT(digest)
         DO UPDATE SET vectors=excluded.vectors,approved=NULL,granted=NULL",
        params![hash, vectors],
    )?;
    Ok(())
}

struct Review {
    vectors: String,
    proof: String,
    approved: Option<String>,
    granted: Option<String>,
}

fn review(db: &Connection, hash: &str) -> Result<Review> {
    let review = db
        .query_row(
            "SELECT vectors,evidence,approved,granted FROM formula_review
             JOIN formula_checks USING(digest) WHERE digest=?",
            [hash],
            |r| {
                Ok(Review {
                    vectors: r.get(0)?,
                    proof: r.get(1)?,
                    approved: r.get(2)?,
                    granted: r.get(3)?,
                })
            },
        )
        .optional()?
        .ok_or(DENIED)?;
    if digest(&review.vectors) != review.proof {
        return Err(DENIED);
    }
    Ok(review)
}

pub(in crate::memory) fn authorize(db: &Connection, hash: &str) -> Result<()> {
    let checked = review(db, hash)?;
    if checked.approved.as_ref() != Some(&checked.proof)
        || checked.granted.as_ref() != Some(&checked.proof)
    {
        return Err(DENIED);
    }
    Ok(())
}

pub(in crate::memory) fn approve(db: &Connection, hash: &str) -> Result<()> {
    let checked = review(db, hash)?;
    if db.execute(
        "UPDATE formula_review SET approved=? WHERE digest=? AND approved IS NULL",
        params![checked.proof, hash],
    )? != 1
    {
        return Err(DENIED);
    }
    Ok(())
}

pub(in crate::memory) fn grant(db: &Connection, hash: &str, proof: &str) -> Result<Value> {
    let checked = review(db, hash)?;
    if checked.proof != proof
        || db.execute(
            "UPDATE formula_review SET granted=?1 WHERE digest=?2 AND approved=?1 AND granted IS NULL",
            [proof, hash],
        )? != 1
    {
        return Err(DENIED);
    }
    Ok(json!({"digest":hash,"checks_sha256":proof,"granted":"run-public"}))
}

pub(in crate::memory) fn ungrant(db: &Connection, host: &str, hash: &str) -> Result<Value> {
    if db.execute(
        "UPDATE formula_review SET granted=NULL WHERE digest=?1 AND granted IS NOT NULL
         AND EXISTS(SELECT 1 FROM bundles WHERE host=?2 AND digest=?1)",
        [hash, host],
    )? != 1
    {
        return Err(DENIED);
    }
    db.execute(
        "UPDATE bundles SET state='approved' WHERE host=? AND digest=? AND state='active'",
        [host, hash],
    )?;
    Ok(json!({"digest":hash,"removed":"run-public"}))
}

pub(in crate::memory) fn inspect(
    db: &Connection,
    hash: &str,
    state: &str,
    manifest: &Manifest,
) -> Result<Value> {
    let mut view = json!({"manifest":manifest,"digest":hash,"state":state,
        "granted":[],"untrusted":true});
    if matches!(state, "tested" | "approved" | "active" | "quarantined") {
        let checked = review(db, hash)?;
        view["checks"] = serde_json::from_str(&checked.vectors).map_err(|_| DENIED)?;
        view["checks_sha256"] = json!(checked.proof);
        if checked.granted.is_some() {
            authorize(db, hash)?;
            view["granted"] = json!(["run-public"]);
        }
    }
    Ok(view)
}
