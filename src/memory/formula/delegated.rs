//! External authors supply only a program. Core owns the manifest and verification.
use super::*;
use std::os::unix::fs::OpenOptionsExt;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    code: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Owner {
    host: String,
    name: String,
    version: u32,
    #[serde(deserialize_with = "Option::deserialize")]
    base: Option<String>,
    operation: String,
    amount: u32,
    checks: Vec<(i64, i64)>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Binding {
    base: Option<String>,
    revision: i64,
    pub(super) checks_sha256: String,
}

pub(in crate::memory) fn read(path: &Path) -> Result<String> {
    let file = std::fs::File::options()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| DENIED)?;
    let meta = file.metadata().map_err(|_| DENIED)?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o022 != 0
    {
        return Err(DENIED);
    }
    let mut text = String::new();
    file.take(MAX_CONFIG_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|_| DENIED)?;
    if text.len() as u64 > MAX_CONFIG_BYTES {
        return Err(DENIED);
    }
    Ok(text)
}

fn object<T: serde::de::DeserializeOwned>(text: &str) -> Result<T> {
    // Serde also accepts positional arrays for structs; only named fields are valid here.
    if text.len() as u64 > MAX_CONFIG_BYTES || !text.trim_start().starts_with('{') {
        return Err(DENIED);
    }
    serde_json::from_str(text).map_err(|_| DENIED)
}

// The active digest alone cannot distinguish a swap followed by rollback.
fn revision(db: &Connection, host: &str, name: &str) -> Result<i64> {
    Ok(db.query_row(
        "SELECT coalesce(max(a.rowid),0) FROM bundles b JOIN extension_audit a
         ON a.host=b.host AND a.event='activated:' || b.digest WHERE b.host=? AND b.name=?",
        [host, name],
        |r| r.get(0),
    )?)
}

fn check_base(
    db: &Connection,
    host: &str,
    name: &str,
    base: Option<&str>,
) -> Result<Option<skills::Bundle>> {
    let current: Option<String> = db
        .query_row(
            "SELECT digest FROM bundles WHERE host=? AND name=? AND state='active'",
            [host, name],
            |r| r.get(0),
        )
        .optional()?;
    if current.as_deref() != base {
        return Err(Error::Chat("factory_stale"));
    }
    base.map(|pin| skills::active(db, host, pin)).transpose()
}

impl Binding {
    pub(super) fn check_publication(
        &self,
        db: &Connection,
        host: &str,
        name: &str,
        hash: &str,
    ) -> Result<()> {
        let current = revision(db, host, name)?;
        if current == self.revision {
            return check_base(db, host, name, self.base.as_deref()).map(|_| ());
        }
        // Only a previously published version with a fresh owner grant can roll back.
        let rollback: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM extension_audit WHERE host=?1 AND event='activated:' || ?2)
             AND EXISTS(SELECT 1 FROM extension_audit WHERE host=?1 AND event='granted:' || ?2
                        AND rowid>?3)",
            params![host, hash, current],
            |r| r.get(0),
        )?;
        if !rollback {
            return Err(Error::Chat("factory_stale"));
        }
        Ok(())
    }
}

pub(crate) fn stage_delegated(
    root: &Path,
    host: &str,
    proposal: &str,
    owner_spec: &str,
) -> std::result::Result<Value, &'static str> {
    stage(root, host, proposal, owner_spec).map_err(|e| e.code())
}

fn stage(root: &Path, alias: &str, proposal: &str, owner_spec: &str) -> Result<Value> {
    let Proposal { code } = object(proposal)?;
    let spec: Owner = object(owner_spec)?;
    let (purpose, opcode) = manifest::operation(&spec.operation)?;
    if !skills::valid_name(&spec.name) || code != format!("x {} {opcode}", spec.amount) {
        return Err(Error::Chat("factory_spec_mismatch"));
    }
    let mut db = open(root, false)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let host = canonical(&tx, alias)?;
    if host != spec.host || spec.version != manifest::next_version(&tx, &host, &spec.name)? {
        return Err(Error::Chat("factory_stale"));
    }
    if let Some(base) = check_base(&tx, &host, &spec.name, spec.base.as_deref())? {
        if base.manifest.is_none() || base.source()? == code {
            return Err(DENIED);
        }
    }
    let binding = Binding {
        base: spec.base.clone(),
        revision: revision(&tx, &host, &spec.name)?,
        checks_sha256: digest(serde_json::to_vec(&spec.checks).map_err(|_| DENIED)?),
    };
    let bundle = manifest::generated_bundle(
        &host,
        &spec.name,
        spec.version,
        &format!("{purpose} {}", spec.amount),
        &code,
        Some(binding),
    )?;
    let draft = skills::stage(&tx, &host, bundle, None)?;
    let hash = draft["digest"].as_str().ok_or(DENIED)?;
    let (snapshot, _) = skills::load(&tx, &host, hash)?;
    let mut result = verify(&tx, hash, &snapshot, &spec.checks)?;
    tx.commit()?;
    result["name"] = json!(spec.name);
    result["version"] = json!(spec.version);
    result["base"] = json!(spec.base);
    Ok(result)
}
