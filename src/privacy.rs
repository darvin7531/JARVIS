//! Owner-side gateway for typed diagnostic data. No arbitrary prompt, attachment or tool path.
mod egress;

use jarvis::{inference::DataClass, storage::SqliteStore};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    ffi::OsString,
    io::{Read, Write},
    os::unix::fs::MetadataExt,
    path::Path,
};

const BLOCK: &str = "privacy_blocked";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    task: String,
    revision: i64,
    session: String,
    child: String,
    #[serde(default)]
    observations: Vec<Observation>,
    formula: Option<Formula>,
    audit: Option<Action>,
    request: Option<String>,
    host: Option<String>,
    action: Option<Action>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Observation {
    host: String,
    class: DataClass,
    port: u16,
    error: Fault,
    evidence: String,
    // Never materialize credential values. Unknown fields fail closed.
    #[serde(default, rename = "password")]
    _password: Option<serde::de::IgnoredAny>,
    #[serde(default, rename = "authorization")]
    _authorization: Option<serde::de::IgnoredAny>,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Fault {
    Timeout,
    Refused,
    Unreachable,
    Tls,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Action {
    #[serde(rename = "check_listener")]
    Listener,
    #[serde(rename = "check_route")]
    Route,
    #[serde(rename = "check_certificate")]
    Certificate,
}

impl Fault {
    fn check(self) -> Action {
        match self {
            Self::Timeout | Self::Unreachable => Action::Route,
            Self::Refused => Action::Listener,
            Self::Tls => Action::Certificate,
        }
    }
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Row {
    host: String,
    port: u16,
    error: Fault,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Envelope {
    request: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    formula: Option<Formula>,
    #[serde(skip_serializing_if = "Option::is_none")]
    audit: Option<Action>,
    observations: Vec<Row>,
}

#[derive(Serialize, Deserialize, PartialEq, Clone, Copy)]
#[serde(deny_unknown_fields)]
struct Formula {
    operation: Operation,
    amount: u32,
}

#[derive(Serialize, Deserialize, PartialEq, Clone, Copy)]
#[serde(rename_all = "kebab-case")]
enum Operation {
    RemoveBias,
    AddOffset,
    Scale,
}

impl Request {
    fn admissible(&self) -> bool {
        self.request.is_none()
            && self.host.is_none()
            && self.action.is_none()
            && match self.formula {
                Some(_) => self.observations.is_empty() && self.audit.is_none(),
                None => (1..=16).contains(&self.observations.len()),
            }
    }
}

fn id(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 64
        && text.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
}

fn read<T: serde::de::DeserializeOwned>(file: std::fs::File) -> Result<T> {
    let mut buf = Vec::new();
    file.take(65537)
        .read_to_end(&mut buf)
        .map_err(|_| BLOCK)?;
    if buf.len() > 65536 || buf.iter().find(|c| !c.is_ascii_whitespace()) != Some(&b'{') {
        return Err(BLOCK);
    }
    serde_json::from_slice(&buf).map_err(|_| BLOCK)
}

fn authorized(store: &SqliteStore, r: &Request) -> Result<()> {
    if !id(&r.task)
        || !id(&r.session)
        || !id(&r.child)
        || store
            .task(&r.task)
            .map_err(|_| BLOCK)?
            .ok_or(BLOCK)?
            .version
            != r.revision
        || !store
            .inference_claim_authorized(&r.task, r.revision, None)
            .map_err(|_| BLOCK)?
    {
        return Err(BLOCK);
    }
    Ok(())
}

fn database(root: &Path) -> Result<Connection> {
    let path = root.join("privacy.sqlite3");
    if std::fs::symlink_metadata(&path).is_ok() {
        let meta = std::fs::symlink_metadata(&path).map_err(|_| BLOCK)?;
        if !meta.is_file() || meta.nlink() != 1 || meta.uid() != unsafe { libc::geteuid() } {
            return Err(BLOCK);
        }
    }
    let flags = rusqlite::OpenFlags::default() | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let db = Connection::open_with_flags(path, flags).map_err(|_| BLOCK)?;
    db.execute_batch(
        "PRAGMA secure_delete=ON;
         CREATE TABLE IF NOT EXISTS namespace(scope TEXT PRIMARY KEY, salt TEXT NOT NULL,
             expires INTEGER NOT NULL, revoked INTEGER NOT NULL DEFAULT 0);
         CREATE TABLE IF NOT EXISTS mapping(scope TEXT, request TEXT, alias TEXT, evidence TEXT,
             class TEXT, fault TEXT, created INTEGER, reason TEXT, PRIMARY KEY(request,evidence));
         CREATE TABLE IF NOT EXISTS projection(request TEXT PRIMARY KEY,scope TEXT NOT NULL,binding BLOB NOT NULL);
         CREATE TABLE IF NOT EXISTS dispatch(request TEXT PRIMARY KEY, scope TEXT NOT NULL,
             state TEXT, charged INTEGER NOT NULL, tokens INTEGER, created INTEGER NOT NULL);
         UPDATE namespace SET salt='', revoked=1 WHERE expires<=unixepoch() AND revoked=0;
         DELETE FROM projection WHERE scope IN
             (SELECT scope FROM namespace WHERE expires<=unixepoch() OR revoked=1);
         DELETE FROM mapping WHERE scope IN
             (SELECT scope FROM namespace WHERE expires<=unixepoch() OR revoked=1);",
    )
    .map_err(|_| BLOCK)?;
    Ok(db)
}

fn namespace(r: &Request) -> String {
    json!([1, r.task, r.revision, r.session, r.child]).to_string()
}

fn alias(salt: &str, host: &str) -> Result<String> {
    use std::net::IpAddr;
    let (kind, canonical) = match host.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) if ip.is_private() => ("LAN4", ip.to_string()),
        Ok(ip) if ip.is_loopback() => ("LOOPBACK", ip.to_string()),
        Ok(IpAddr::V4(ip)) => ("IP4", ip.to_string()),
        Ok(IpAddr::V6(ip)) if ip.is_unique_local() => ("LAN6", ip.to_string()),
        Ok(IpAddr::V6(ip)) => ("IP6", ip.to_string()),
        Err(_) if host.len() <= 253 && host.split('.').all(id) => ("HOST", host.to_lowercase()),
        _ => return Err(BLOCK),
    };
    let key = Sha256::digest(format!("{salt}:{canonical}"));
    Ok(format!("{kind}_{:.32}", format!("{key:x}")))
}

fn project(root: &Path, db: &mut Connection, r: &Request) -> Result<Envelope> {
    if !r.admissible() {
        return Err(BLOCK);
    }
    let tx = db.transaction().map_err(|_| BLOCK)?;
    let scope = namespace(r);
    tx.execute(
        "INSERT OR IGNORE INTO namespace(scope,salt,expires)
         VALUES(?1,hex(randomblob(32)),unixepoch()+86400)",
        [&scope],
    )
    .map_err(|_| BLOCK)?;
    let (salt, request): (String, String) = tx
        .query_row(
            "SELECT salt,hex(randomblob(16)) FROM namespace
             WHERE scope=?1 AND revoked=0 AND expires>unixepoch()",
            [&scope],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|_| BLOCK)?;
    let mut observations = Vec::new();
    for obs in &r.observations {
        if obs.class == DataClass::Sensitive || obs.port == 0 || !id(&obs.evidence) {
            return Err(BLOCK);
        }
        let host = alias(&salt, &obs.host)?;
        tx.execute(
            "INSERT INTO mapping VALUES(?1,?2,?3,?4,?5,?6,unixepoch(),'endpoint minimization')",
            params![
                scope,
                request,
                host,
                obs.evidence,
                json!(obs.class).to_string(),
                json!(obs.error).to_string()
            ],
        )
        .map_err(|_| BLOCK)?;
        observations.push(Row {
            host,
            port: obs.port,
            error: obs.error,
        });
    }
    let envelope = Envelope {
        request,
        observations,
        formula: r.formula,
        audit: r.audit,
    };
    let intent = r.formula.map(|f| owner_spec(root, f)).transpose()?;
    tx.execute(
        "INSERT INTO projection VALUES(?1,?2,?3)",
        params![
            envelope.request,
            scope,
            binding(r, &envelope, intent.as_deref())?
        ],
    )
    .map_err(|_| BLOCK)?;
    tx.commit().map_err(|_| BLOCK)?;
    Ok(envelope)
}

fn owner_spec(root: &Path, formula: Formula) -> Result<String> {
    let text = crate::memory::delegated_spec(&root.join("formula-owner.json"))?;
    let spec: Value = serde_json::from_str(&text).map_err(|_| BLOCK)?;
    if spec["operation"] != json!(formula.operation) || spec["amount"] != formula.amount {
        return Err(BLOCK);
    }
    Ok(text)
}

fn binding(r: &Request, envelope: &Envelope, intent: Option<&str>) -> Result<Vec<u8>> {
    let evidence: Vec<_> = r
        .observations
        .iter()
        .map(|o| (&o.evidence, o.class))
        .collect();
    let data = serde_json::to_vec(&(envelope, evidence)).map_err(|_| BLOCK)?;
    let mut hash = Sha256::new();
    hash.update(data);
    if let Some(spec) = intent {
        hash.update(spec.as_bytes());
    }
    Ok(hash.finalize().to_vec())
}

fn resolve(db: &Connection, r: &Request) -> Result<Value> {
    if !r.observations.is_empty() || r.formula.is_some() || r.audit.is_some() {
        return Err(BLOCK);
    }
    let mut stmt = db
        .prepare(
            "SELECT evidence,fault FROM mapping JOIN namespace USING(scope)
         WHERE scope=?1 AND request=?2 AND alias=?3 AND expires>unixepoch() AND revoked=0",
        )
        .map_err(|_| BLOCK)?;
    let mut rows = stmt
        .query(params![namespace(r), r.request, r.host])
        .map_err(|_| BLOCK)?;
    let mut found = None;
    while let Some(row) = rows.next().map_err(|_| BLOCK)? {
        let fault: String = row.get(1).map_err(|_| BLOCK)?;
        let expected = serde_json::from_str::<Fault>(&fault)
            .map_err(|_| BLOCK)?
            .check();
        if Some(expected) == r.action
            && found
                .replace(row.get::<_, String>(0).map_err(|_| BLOCK)?)
                .is_some()
        {
            return Err(BLOCK);
        }
    }
    Ok(json!({"evidence":found.ok_or(BLOCK)?,"action":r.action,"executed":false}))
}

fn revoke(db: &mut Connection, r: &Request) -> Result<Value> {
    let tx = db.transaction().map_err(|_| BLOCK)?;
    let scope = namespace(r);
    if tx
        .execute(
            "UPDATE namespace SET revoked=1,salt='' WHERE scope=?1",
            [&scope],
        )
        .map_err(|_| BLOCK)?
        != 1
    {
        return Err(BLOCK);
    }
    tx.execute("DELETE FROM projection WHERE scope=?1", [&scope])
        .map_err(|_| BLOCK)?;
    tx.execute("DELETE FROM mapping WHERE scope=?1", [&scope])
        .map_err(|_| BLOCK)?;
    tx.commit().map_err(|_| BLOCK)?;
    Ok(json!({"revoked":true}))
}

pub(crate) fn run(args: Vec<OsString>) -> Result<()> {
    let [op, root, path] = args.as_slice() else {
        return Err("invalid_arguments");
    };
    let root = Path::new(root);
    let r: Request = read(crate::open_config(path).map_err(|_| BLOCK)?)?;
    let mut store = SqliteStore::open(root).map_err(|_| BLOCK)?;
    if op != "revoke" {
        authorized(&store, &r)?;
    }
    let mut db = database(root)?;
    let result = match op.to_str() {
        Some("preview") => json!(project(root, &mut db, &r)?),
        Some("resolve") => resolve(&db, &r)?,
        Some("revoke") => revoke(&mut db, &r)?,
        Some("send") if r.formula.is_none() => egress::send(root, &mut store, &mut db, r)?,
        Some("stage") if r.formula.is_some() => egress::send(root, &mut store, &mut db, r)?,
        _ => return Err(BLOCK),
    };
    writeln!(std::io::stdout(), "{result}").map_err(|_| "output_failed")
}
