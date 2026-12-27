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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) delegated: Option<delegated::Binding>,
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
    pub(in crate::memory) fn generated(&self) -> bool {
        self.provenance != "owner-local" || self.delegated.is_some()
    }

    pub(in crate::memory) fn check_publication(&self, db: &Connection, hash: &str) -> Result<()> {
        if let Some(binding) = &self.delegated {
            binding.check_publication(db, &self.host, &self.id, hash)?;
        }
        Ok(())
    }

    pub(in crate::memory) fn validate(&self, host: &str, name: &str, code: &str) -> Result<()> {
        if self.id != name
            || self.version == 0
            || self.host != host
            || self.abi != "formula-v1"
            || self.artifact_sha256 != digest(code)
            || self.source != "SKILL.md"
            || !matches!(
                (self.provenance.as_str(), self.delegated.is_some()),
                ("owner-local" | "local-model-v1", false) | ("delegated-v1", true)
            )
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

pub(super) fn operation(name: &str) -> Result<(&'static str, &'static str)> {
    match name {
        "remove-bias" => Ok(("Subtract", "sub")),
        "add-offset" => Ok(("Add", "add")),
        "scale" => Ok(("Multiply by", "mul")),
        _ => Err(DENIED),
    }
}

pub(super) fn next_version(db: &Connection, host: &str, name: &str) -> Result<u32> {
    let last: u32 = db.query_row(
        "SELECT coalesce(max(json_extract(content,'$.manifest.version')),0)
         FROM bundles WHERE host=? AND name=?",
        [host, name],
        |r| r.get(0),
    )?;
    last.checked_add(1).ok_or(DENIED)
}

pub(super) fn generated_bundle(
    host: &str,
    name: &str,
    version: u32,
    purpose: &str,
    code: &str,
    binding: Option<delegated::Binding>,
) -> Result<skills::Bundle> {
    let document = format!(
        "---\nname: {name}\ndescription: {purpose} (public sensor calibration).\n---\n{code}"
    );
    let provenance = if binding.is_some() {
        "delegated-v1"
    } else {
        "local-model-v1"
    };
    serde_json::from_value(json!({"plugin":"formula-v1","SKILL.md":document,
        "manifest":{"id":name,"version":version,"host":host,"abi":"formula-v1",
        "artifact_sha256":digest(code),"source":"SKILL.md","provenance":provenance,
        "dependencies":[],"tool_id":format!("skill.{name}"),"entrypoint":"eval(i64)->i64",
        "requested":["run-public"],"data_class":"public","limits":{"bytes":MAX_BYTES,
        "instructions":MAX_INSTRUCTIONS,"stack":STACK,"timeout_ms":2000},
        "state":"stateless","tests":"owner-v1","delegated":binding}}))
    .map_err(|_| DENIED)
}

// Only a typed public transformation reaches inference, never the live value or owner tests.
#[allow(clippy::too_many_arguments)]
pub(in crate::memory) fn factory(
    db: &mut Connection,
    root: &Path,
    alias: &str,
    name: &str,
    requested: &str,
    amount: &str,
    model: &str,
    prior: &[&str],
) -> Result<Value> {
    if !skills::valid_name(name)
        || name == "verify-host"
        || jarvis::tool_policy::tool_schema(name).is_some()
        || prior.len() > 1
    {
        return Err(DENIED);
    }
    let n: u32 = amount.parse().map_err(|_| DENIED)?;
    let (purpose, opcode) = operation(requested)?;
    let host = canonical(db, alias)?;
    let version = |db: &Connection| -> Result<u32> {
        let hits = catalog::browse(db, &host, &["search", name])?;
        let current = &hits["items"][0];
        if let Some(pin) = prior.first() {
            if current["name"] != name || current["version"] != *pin {
                return Err(DENIED);
            }
            let active = skills::active(db, &host, pin)?;
            if active.manifest.is_none() || active.source()? == format!("x {n} {opcode}") {
                return Err(DENIED);
            }
        } else if current["name"] == name {
            return Err(DENIED);
        }
        next_version(db, &host, name)
    };
    let next = version(db)?;
    let config = crate::chat::agent_config(model.as_ref()).map_err(Error::Chat)?;
    if !config.budget_is_in(root) {
        return Err(DENIED);
    }
    let expression = match opcode {
        "add" => "+",
        "sub" => "-",
        _ => "*",
    };
    let prompt = format!(
        "Convert the expression into postfix code. Return kind claim and the program as value.\n\
         x + 7 => x 7 add\nx - 4 => x 4 sub\nx * 9 => x 9 mul\nx {expression} {n} =>"
    );
    let choices = ["add", "sub", "mul"]
        .map(|op| format!("x {n} {op}"))
        .to_vec();
    let code = crate::chat::local_choice(config, &prompt, choices, false).map_err(Error::Chat)?;
    if code != format!("x {n} {opcode}") {
        return Err(Error::Chat("factory_spec_mismatch"));
    }
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    if canonical(&tx, alias)? != host || version(&tx)? != next {
        return Err(Error::Chat("factory_stale"));
    }
    let description = format!("{purpose} {n}");
    let bundle = generated_bundle(&host, name, next, &description, &code, None)?;
    let draft = skills::stage(&tx, &host, bundle, None)?;
    tx.commit()?;
    Ok(draft)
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
         CREATE TRIGGER IF NOT EXISTS formula_authority AFTER UPDATE OF granted ON formula_review
         WHEN NEW.granted IS NOT OLD.granted BEGIN
           INSERT INTO extension_audit(host,event)
             SELECT host,(CASE WHEN NEW.granted IS NULL THEN 'ungranted:' ELSE 'granted:' END) || digest
             FROM bundles WHERE digest=NEW.digest;
         END;
         CREATE TRIGGER IF NOT EXISTS retire_formula AFTER UPDATE OF state ON bundles
         WHEN (OLD.state='active' AND NEW.state!='active') OR NEW.state='revoked' BEGIN
           UPDATE formula_review SET granted=NULL WHERE digest=OLD.digest;
         END;",
    )?;
    Ok(())
}

// Keep the identity reserved for check_id and the factory's next version. The owner
// transaction also records the transition; revocation already fenced paid jobs.
pub(in crate::memory) fn remove(db: &Connection, host: &str, hash: &str) -> Result<Value> {
    let (bundle, state) = skills::load(db, host, hash)?;
    if state != "revoked" {
        return Err(DENIED);
    }
    let version = bundle.manifest.ok_or(DENIED)?.version;
    if db.execute(
        "UPDATE bundles SET state='removed',content=json_object('manifest',json_object('version',?))
         WHERE host=? AND digest=? AND state='revoked'",
        params![version, host, hash],
    )? != 1
    {
        return Err(DENIED);
    }
    db.execute("DELETE FROM formula_review WHERE digest=?", [hash])?;
    db.execute("DELETE FROM formula_checks WHERE digest=?", [hash])?;
    Ok(json!({"state":"removed","digest":hash}))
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
             JOIN formula_checks USING(digest) JOIN bundles USING(digest) WHERE digest=?
             AND (json_extract(content,'$.manifest.delegated') IS NULL OR
                  json_extract(content,'$.manifest.delegated.checks_sha256')=evidence)",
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
