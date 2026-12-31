//! Owner operations only. The browser never supplies a command, file or executor.
mod library;
mod tasks;

use jarvis::storage::SqliteStore;
use serde_json::{json, Value};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "invalid_arguments";
const STALE: &str = "center_stale";
const IO: &str = "center_unavailable";

fn text<'a>(data: &'a Value, key: &str) -> Result<&'a str> {
    data[key]
        .as_str()
        .filter(|s| !s.trim().is_empty() && !s.contains('\0'))
        .ok_or(INVALID)
}

fn number(data: &Value, key: &str) -> Result<u64> {
    data[key]
        .as_u64()
        .filter(|&n| n <= 9_007_199_254_740_991)
        .ok_or(INVALID)
}

// Like center::show, bound the result before parsing and never forward stderr.
fn core(args: &[&str]) -> Result<Value> {
    let mut child = Command::new(std::env::current_exe().map_err(|_| IO)?)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| IO)?;
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .ok_or(IO)?
        .take(1_048_577)
        .read_to_end(&mut bytes);
    if read.is_err() || bytes.len() > 1_048_576 {
        let _ = child.kill();
        let _ = child.wait();
        return Err("center_output_limit");
    }
    if !child.wait().map_err(|_| IO)?.success() {
        return Err(IO);
    }
    serde_json::from_slice(&bytes).map_err(|_| IO)
}

fn offline(root: &Path, data: &Value) -> Result<()> {
    // Custom socket paths and external clients still require owner confirmation.
    let db = SqliteStore::inspect(root).map_err(|_| IO)?;
    let socket = root.join("daemon.sock").symlink_metadata();
    let queue = db.queue_status().map_err(|_| IO)?;
    if data["offline"] != true
        || !matches!(socket, Err(e) if e.kind() == std::io::ErrorKind::NotFound)
        || db.foreground_pending().map_err(|_| IO)?
        || queue.iter().any(|(state, _)| state == "running")
    {
        return Err("offline_required");
    }
    Ok(())
}

pub(super) fn handle(root: &Path, op: &str, data: &Value) -> Result<Value> {
    let dir = root.to_str().ok_or(INVALID)?;
    let fields = data.as_object().ok_or(INVALID)?;
    match op {
        "ctl.summary" => {
            let db = SqliteStore::inspect(root).map_err(|_| IO)?;
            Ok(json!({
                "tasks":db.center_tasks(0).map_err(|_| IO)?,
                "usage":db.center_usage().map_err(|_| IO)?,
                "queue":db.queue_status().map_err(|_| IO)?
            }))
        }
        "ctl.budget" => {
            offline(root, data)?;
            let kind = text(data, "kind")?;
            let expected = number(data, "expected")?;
            let limit = number(data, "limit")?;
            let mut db = SqliteStore::open(root).map_err(|_| IO)?;
            db.update_budget(kind, expected, limit).map_err(|_| STALE)?;
            db.center_usage().map_err(|_| IO)
        }
        "ctl.backup" if fields.len() == 1 => {
            offline(root, data)?;
            let dest = root.join("panel-backup");
            core(&["backup", dir, dest.to_str().ok_or(INVALID)?]).map_err(|_| "backup_failed")
        }
        "ctl.system" => {
            let db = SqliteStore::inspect(root).map_err(|_| IO)?;
            let local = match root.join("local-only").symlink_metadata() {
                Ok(_) => true,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                Err(_) => return Err(IO),
            };
            Ok(json!({
                "local_only":local,"doctor":core(&["doctor",dir]).ok(),
                "usage":db.center_usage().map_err(|_| IO)?,
                "estimated":db.panel_estimates().map_err(|_| IO)?,
                "pending":db.pending_inference().map_err(|_| IO)?.len(),
                "tools":jarvis::tool_policy::tool_catalog()
            }))
        }
        "ctl.context" => match root.join("model.sqlite3").symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({"samples":[]})),
            _ => core(&["context", "inspect", dir]),
        },
        "ctl.world" => match root.join("world.json").symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Value::Null),
            _ => core(&["world", "show", dir]),
        },
        "ctl.node" => core(&["nodes", "status", dir, text(data, "id")?]),
        "ctl.inbox" => core(&["proactive", "inbox", dir]),
        "ctl.ack" => {
            let id = number(data, "id")?.to_string();
            core(&["proactive", "ack", dir, &id])
        }
        "ctl.rules.pause" => core(&["proactive", "pause", dir]),
        "ctl.rules.resume" => core(&["proactive", "resume", dir]),
        "ctl.tasks" | "ctl.detail" | "ctl.plan" | "ctl.create" | "ctl.start" | "ctl.pause"
        | "ctl.resume" | "ctl.cancel" | "ctl.review" | "ctl.decide" | "ctl.question" => {
            tasks::handle(root, op, data)
        }
        "ctl.host" | "ctl.register" | "ctl.notes" | "ctl.skills" | "ctl.audit" => {
            library::handle(root, op, data)
        }
        _ if op.starts_with("ctl.note.")
            || op.starts_with("ctl.profile.")
            || op.starts_with("ctl.skill.") =>
        {
            library::handle(root, op, data)
        }
        _ => Err(INVALID),
    }
}
