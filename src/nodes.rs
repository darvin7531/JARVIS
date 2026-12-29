//! Core initiates one bounded request. A node never gets a Core session or tool grant.
mod endpoint;
mod ipc;
mod registry;
mod ssh;

pub(crate) use registry::{observation, panel_read};

use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

type Result<T> = std::result::Result<T, &'static str>;
const DENIED: &str = "node_denied";
const STORAGE: &str = "node_storage";
const TIMEOUT: &str = "node_timeout";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Role {
    Desktop,
    Server,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Capability {
    Heartbeat,
    MemoryAvailableKib,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    version: u8,
    id: String,
    role: Role,
    capabilities: Vec<Capability>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    version: u8,
    id: String,
    role: Role,
    capability: Capability,
    sequence: i64,
    expires_ms: u64,
    nonce: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    request: Request,
    value: u64,
    observed_ms: u64,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ssh {
    address: std::net::IpAddr,
    port: u16,
    user: String,
    host_key: String,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Transport {
    Unix { path: PathBuf },
    Ssh(Ssh),
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Enrollment {
    version: u8,
    id: String,
    role: Role,
    capabilities: Vec<Capability>,
    transport: Transport,
}

fn now() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .map_err(|_| TIMEOUT)
}

fn private(root: &Path) -> Result<()> {
    let meta = root.symlink_metadata().map_err(|_| DENIED)?;
    if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
        return Err(DENIED);
    }
    Ok(())
}

fn file(path: &Path) -> Result<File> {
    let file = crate::world::owner_file(path).map_err(|_| DENIED)?;
    if file.metadata().map_err(|_| DENIED)?.mode() & 0o7777 != 0o600 {
        return Err(DENIED);
    }
    Ok(file)
}

fn create(path: &Path) -> Result<File> {
    match File::options()
        .create_new(true)
        .mode(0o600)
        .read(true)
        .write(true)
        .open(path)
    {
        Ok(f) => Ok(f),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => file(path),
        Err(_) => Err(STORAGE),
    }
}

fn database(root: &Path, name: &str) -> Result<Connection> {
    private(root)?;
    let path = root.join(name);
    drop(create(&path)?);
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| STORAGE)?;
    db.busy_timeout(Duration::from_millis(100))
        .map_err(|_| STORAGE)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA secure_delete=ON; PRAGMA foreign_keys=ON;")
        .map_err(|_| STORAGE)?;
    Ok(db)
}

fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let mut bytes = Vec::new();
    file(path)?
        .take(4097)
        .read_to_end(&mut bytes)
        .map_err(|_| DENIED)?;
    if bytes.len() > 4096 || !bytes.trim_ascii_start().starts_with(b"{") {
        return Err(DENIED);
    }
    serde_json::from_slice(&bytes).map_err(|_| DENIED)
}

fn valid_id(id: &str) -> bool {
    (1..=32).contains(&id.len())
        && id.as_bytes()[0].is_ascii_lowercase()
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b))
}

fn validate(version: u8, id: &str, caps: &[Capability]) -> Result<()> {
    if version != 1
        || !valid_id(id)
        || !(1..=2).contains(&caps.len())
        || (caps.len() == 2 && caps[0] == caps[1])
    {
        return Err(DENIED);
    }
    Ok(())
}

fn profile(root: &Path) -> Result<Profile> {
    private(root)?;
    let p: Profile = read(&root.join("node.json"))?;
    validate(p.version, &p.id, &p.capabilities)?;
    Ok(p)
}

fn enrollment(root: &Path, id: &str) -> Result<Enrollment> {
    let e: Enrollment = read(&root.join(format!("{id}.json")))?;
    validate(e.version, &e.id, &e.capabilities)?;
    if e.id != id {
        return Err(DENIED);
    }
    match &e.transport {
        Transport::Unix { path } => {
            if !path.is_absolute() || path.as_os_str().len() >= 108 {
                return Err(DENIED);
            }
        }
        Transport::Ssh(s) => {
            let pin = s.host_key.strip_prefix("ssh-ed25519 ").ok_or(DENIED)?;
            if s.address.is_unspecified()
                || s.address.is_multicast()
                || s.port == 0
                || !valid_id(&s.user)
                || pin.len() != 68
                || !pin
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"+/".contains(&b))
            {
                return Err(DENIED);
            }
        }
    }
    Ok(e)
}

fn exchange(
    root: &Path,
    target: &Enrollment,
    request: &Request,
    before_send: impl FnOnce() -> Result<()>,
) -> Result<Response> {
    let remaining = request.expires_ms.saturating_sub(now()?).min(4000);
    if remaining == 0 {
        return Err(TIMEOUT);
    }
    let deadline = Instant::now() + Duration::from_millis(remaining);
    let body = serde_json::to_vec(request).map_err(|_| DENIED)?;
    let answer = match &target.transport {
        Transport::Unix { path } => ipc::exchange(path, &body, deadline, before_send)?,
        Transport::Ssh(s) => ssh::exchange(root, &target.id, s, &body, deadline, before_send)?,
    };
    if Instant::now() >= deadline {
        return Err(TIMEOUT);
    }
    if answer.len() > 4096 || !answer.starts_with(b"{") {
        return Err(DENIED);
    }
    let reply: Response = serde_json::from_slice(&answer).map_err(|_| DENIED)?;
    if reply.request != *request
        || reply.observed_ms > now()?
        || reply.observed_ms >= request.expires_ms
        || reply.value > i64::MAX as u64
        || (request.capability == Capability::Heartbeat && reply.value != 1)
    {
        return Err(DENIED);
    }
    Ok(reply)
}

pub(crate) fn run(args: Vec<OsString>) -> Result<()> {
    let [op, root, tail @ ..] = args.as_slice() else {
        return Err("invalid_arguments");
    };
    let root = Path::new(root);
    private(root)?;
    let op = op.to_str().ok_or(DENIED)?;
    if tail.is_empty() {
        return match op {
            "serve-once" => ipc::serve(root),
            "stdio" => endpoint::stdio(root),
            _ => Err("invalid_arguments"),
        };
    }
    let args = tail
        .iter()
        .map(|s| s.to_str().ok_or(DENIED))
        .collect::<Result<Vec<_>>>()?;
    let (id, rest) = args.split_first().ok_or(DENIED)?;
    if !valid_id(id) {
        return Err(DENIED);
    }
    let reply = registry::command(root, op, id, rest)?;
    writeln!(std::io::stdout().lock(), "{reply}").map_err(|_| "output_failed")
}
