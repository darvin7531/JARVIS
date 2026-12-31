//! One bounded owner request per process. Secrets and chat content never enter argv.
mod controls;
mod provider;

use jarvis::storage::SqliteStore;
use serde::Deserialize;
use serde_json::{json, Value};
use std::ffi::OsString;
use std::io::{self, Read, Write};
use std::path::Path;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request<T> {
    op: String,
    data: T,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NodeRead {
    id: String,
    capability: String,
}

const BAD: &str = "invalid_request";
const MAX: u64 = 2_100_000;

fn ready(root: &Path) -> Result<(), &'static str> {
    if SqliteStore::inspect(root)
        .and_then(|db| db.restore_pending())
        .map_err(|_| "storage_failed")?
    {
        return Err("restore_pending");
    }
    Ok(())
}

pub(crate) fn node_allowed(root: &Path) -> Result<(), &'static str> {
    ready(root)?;
    if provider::local_only(root) {
        return Err("local_only");
    }
    Ok(())
}

fn dispatch(args: &[OsString]) -> Result<Value, &'static str> {
    let [root, secrets] = args else {
        return Err(BAD);
    };
    let root = crate::deployment::workspace(Path::new(root))?;
    let secrets = Path::new(secrets);
    if !secrets.is_absolute() || root == secrets {
        return Err(BAD);
    }
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| BAD)?;
    if bytes.len() as u64 > MAX {
        return Err(BAD);
    }
    let Request { op, data }: Request<Value> = serde_json::from_slice(&bytes).map_err(|_| BAD)?;
    if !data.is_object() {
        return Err(BAD);
    }
    if op == "panel.node" {
        // Decode from the original bytes so duplicate fields cannot change the target.
        let request: Request<NodeRead> = serde_json::from_slice(&bytes).map_err(|_| BAD)?;
        node_allowed(&root)?;
        return crate::nodes::panel_read(&root, &request.data.id, &request.data.capability);
    }
    if op != "ctl.summary" {
        ready(&root)?;
    }
    match op.as_str() {
        "provider" | "save_provider" | "provider_models" | "chat" | "panel.batch" => {
            provider::handle(&root, secrets, &op, &data)
        }
        "panel.online" => Ok(Value::Bool(!provider::local_only(&root))),
        "panel.charge" if data == json!({}) => SqliteStore::open(&root)
            .and_then(|mut db| db.charge_panel_call())
            .map(Value::Bool)
            .map_err(|_| "storage_failed"),
        name if name.starts_with("ctl.") => controls::handle(&root, name, &data),
        name if name.starts_with("voice.") => crate::voice::panel(&root, name, &data),
        _ => Err(BAD),
    }
}

pub(super) fn run(args: Vec<OsString>) -> i32 {
    unsafe { libc::umask(0o077) };
    let (result, code) = match dispatch(&args) {
        Ok(value) => (json!({"ok": value}), 0),
        Err(error) => (json!({"error": error}), 1),
    };
    if writeln!(io::stdout().lock(), "{result}").is_err() {
        return 1;
    }
    code
}
