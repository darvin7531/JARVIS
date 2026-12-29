use super::{json, number, text, Path, Result, SqliteStore, Value, INVALID, IO, STALE};
use crate::{agent, worker};
use jarvis::storage::{Task, ToolProposal};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};

fn review(
    root: &Path,
    db: &SqliteStore,
    id: &str,
    revision: i64,
    key: &str,
) -> Result<(ToolProposal, Value)> {
    let p = db.tool_proposal(key).map_err(|_| IO)?.ok_or(STALE)?;
    let queue = db.queue_inspect(id).map_err(|_| IO)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| IO)?;
    if p.task != id
        || p.revision != revision
        || p.status != "pending"
        || p.expires <= now.as_secs() as i64
        || queue != Some(("waiting_approval".into(), Some(revision)))
    {
        return Err(STALE);
    }
    let request: Value = serde_json::from_str(&p.request).map_err(|_| STALE)?;
    let contract: Value = serde_json::from_str(&p.contract).map_err(|_| STALE)?;
    let plan = worker::plan(root, id)?.review(revision)?;
    if contract["owner_binding_v1"] != plan["binding"]
        || request["data_class"] != "public"
        || contract["data_class"] != "public"
    {
        return Err("center_private_or_changed");
    }
    // Bind even the undisplayed bytes of the stored contract to the decision.
    let binding = Sha256::digest(serde_json::to_vec(&p).map_err(|_| IO)?);
    let mut shown = json!({
        "id":p.id,"task":id,"revision":revision,"expires":p.expires,"plan":plan,
        "request":agent::approval_text(&p.request),"binding":format!("{binding:x}"),
        "scopes":contract["scopes"],"denied_resources":contract["denied_resources"]
    });
    if request["action"] == "write" {
        let allowed = &contract["permitted_text"];
        if !allowed.is_string() || allowed != &request["arguments"]["text"] {
            return Err(STALE);
        }
        shown["permitted_text"] = json!(agent::approval_text(&allowed.to_string()));
    }
    Ok((p, shown))
}

fn valid_title(title: &str) -> bool {
    title.len() <= 256
        && !title.chars().any(|c| {
            c.is_control()
                || matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        })
}

pub(super) fn handle(root: &Path, op: &str, data: &Value) -> Result<Value> {
    let mut db = SqliteStore::open(root).map_err(|_| IO)?;
    if op == "ctl.tasks" {
        let offset = match data.get("offset") {
            None => 0,
            Some(_) => u32::try_from(number(data, "offset")?).map_err(|_| INVALID)?,
        };
        return db.center_tasks(offset).map_err(|_| IO);
    }
    let id = text(data, "id")?;
    let revision = if op == "ctl.create" {
        1
    } else {
        number(data, "revision")? as i64
    };
    let plan = || worker::plan(root, id)?.review(revision);
    match op {
        "ctl.plan" => return plan(),
        "ctl.detail" => {
            let mut detail = db.center_detail(id, revision).map_err(|_| STALE)?;
            detail["plan"] = plan().unwrap_or_default();
            return Ok(detail);
        }
        "ctl.create" => {
            let title = text(data, "title")?;
            if !valid_title(title) {
                return Err(INVALID);
            }
            if plan()? != data["plan"] {
                return Err(STALE);
            }
            let task = Task {
                id: id.into(),
                title: title.into(),
                version: 1,
            };
            db.create_task(&task, "created", &[]).map_err(|_| STALE)?;
        }
        "ctl.start" => {
            let current = plan()?;
            if current != data["plan"] {
                return Err(STALE);
            }
            db.enqueue_revision(id, text(&current, "resource")?, Some(revision))
                .map_err(|_| STALE)?;
        }
        "ctl.pause" => {
            let queue = db.queue_inspect(id).map_err(|_| IO)?;
            if queue != Some(("queued".into(), Some(revision))) {
                return Err(STALE);
            }
            db.queue_pause(id, revision, "owner").map_err(|_| STALE)?;
        }
        "ctl.resume" => db.queue_resume(id, revision).map_err(|_| STALE)?,
        "ctl.cancel" => db.queue_cancel(id, revision).map_err(|_| STALE)?,
        "ctl.review" | "ctl.decide" => {
            let (proposal, shown) = review(root, &db, id, revision, text(data, "proposal")?)?;
            if op == "ctl.review" {
                return Ok(shown);
            }
            if shown != data["review"] {
                return Err(STALE);
            }
            let approve = data["approve"].as_bool().ok_or(INVALID)?;
            db.decide_tool_proposal(&proposal, approve)
                .map_err(|_| STALE)?;
        }
        "ctl.question" => {
            let snapshot = worker::plan(root, id)?;
            if snapshot.review(revision)? != data["plan"] {
                return Err(STALE);
            }
            let mut reply = agent::side::question(&snapshot, text(data, "question")?)?;
            return Ok(reply["answer"].take());
        }
        _ => return Err(INVALID),
    }
    Ok(json!({"id":id,"revision":revision}))
}
