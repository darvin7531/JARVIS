//! Idle-worker rules. A trigger identifies work, never an approval or executable.
mod ledger;

use crate::Error;
use jarvis::storage::SqliteStore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

type Result<T> = std::result::Result<T, Error>;
const INVALID: Error = Error::Chat("proactive_invalid");
const STORAGE: Error = Error::Chat("proactive_storage");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    rules: Vec<Rule>,
    quiet_utc: Option<[u16; 2]>,
    #[serde(default)]
    disabled: bool,
    #[serde(default)]
    initiative: Initiative,
}

#[derive(Default, Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Initiative {
    #[default]
    Suggestions,
    AlertsOnly,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Rule {
    id: String,
    trigger: Trigger,
    action: Action,
    budget: u32,
    #[serde(default)]
    cooldown_ms: u64,
    #[serde(default, skip_serializing)]
    disabled: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Trigger {
    Schedule { at_ms: u64, every_ms: Option<u64> },
    Incident { entity: String },
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Notify {},
    Dream { host: String },
    Stats { model: String },
    Runbook { id: String, max_calls: usize },
}

fn now() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|t| t.as_millis() as u64)
        .map_err(|_| STORAGE)
}

fn valid_id(id: &str) -> bool {
    (1..=48).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

impl Policy {
    fn read(root: &Path) -> Result<Self> {
        let mut bytes = Vec::new();
        crate::world::owner_file(&root.join("proactive.json"))?
            .take(crate::MAX_CONFIG_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| INVALID)?;
        if bytes.len() as u64 > crate::MAX_CONFIG_BYTES {
            return Err(INVALID);
        }
        let policy: Self = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
        if !(1..=64).contains(&policy.rules.len())
            || policy
                .quiet_utc
                .is_some_and(|[a, b]| a >= 1440 || b >= 1440 || a == b)
        {
            return Err(INVALID);
        }
        for (i, rule) in policy.rules.iter().enumerate() {
            if !valid_id(&rule.id)
                || policy.rules[..i].iter().any(|r| r.id == rule.id)
                || !(1..=128).contains(&rule.budget)
                || rule.cooldown_ms > 31_536_000_000
                || !rule.valid()
            {
                return Err(INVALID);
            }
        }
        Ok(policy)
    }

    fn quiet(&self, ms: u64) -> bool {
        let Some([start, end]) = self.quiet_utc else {
            return false;
        };
        let minute = ((ms / 60_000) % 1440) as u16;
        if start < end {
            (start..end).contains(&minute)
        } else {
            minute >= start || minute < end
        }
    }
}

impl Rule {
    fn valid(&self) -> bool {
        let trigger = match &self.trigger {
            Trigger::Schedule { at_ms, every_ms } => {
                (1..=i64::MAX as u64).contains(at_ms)
                    && every_ms.is_none_or(|n| (1000..=31_536_000_000).contains(&n))
            }
            Trigger::Incident { entity } => valid_id(entity),
        };
        trigger
            && match &self.action {
                Action::Notify {} => true,
                Action::Dream { host } => valid_id(host),
                Action::Stats { model } => valid_id(model),
                Action::Runbook { id, max_calls } => {
                    valid_id(id) && (1..=64).contains(max_calls) && self.budget == 1
                }
            }
    }

    fn due(&self, ms: u64, incidents: &[crate::world::Incident]) -> Option<String> {
        match &self.trigger {
            Trigger::Schedule { at_ms, every_ms } => {
                let elapsed = ms.checked_sub(*at_ms)?;
                let due = every_ms.map_or(*at_ms, |period| ms - elapsed % period);
                Some(due.to_string())
            }
            Trigger::Incident { entity } => incidents
                .iter()
                .find(|i| i.entity == *entity && i.observed_ms <= ms)
                .map(|i| i.id.clone()),
        }
    }

    fn execute(&self, root: &Path, store: &mut SqliteStore) -> (&'static str, Value) {
        let outcome = match &self.action {
            Action::Notify {} => "notified",
            Action::Dream { host } => {
                crate::memory::persona::dream(root, host, store).unwrap_or("unavailable")
            }
            Action::Stats { model } => match crate::chat::scheduled_stats(root, model) {
                Ok(report) => return ("stats", report),
                Err(_) => "unavailable",
            },
            Action::Runbook { id, max_calls } => {
                crate::workflow::runbook(root, id, *max_calls).unwrap_or("unverified")
            }
        };
        (outcome, Value::Null)
    }
}

fn blocked(store: &SqliteStore) -> Result<bool> {
    store.foreground_pending().map_err(|_| STORAGE)
}

pub(crate) fn tick(root: &Path, store: &mut SqliteStore) -> Result<&'static str> {
    let mut ledger = ledger::Ledger::open(root)?;
    if !ledger.lock()? {
        return Ok("busy");
    }
    let policy = Policy::read(root)?;
    let at = now()?;
    if policy.disabled || ledger.paused()? {
        return Ok("paused");
    }
    if policy.quiet(at) {
        return Ok("quiet");
    }
    if blocked(store)? {
        return Ok("foreground");
    }
    if store.restore_pending().map_err(|_| STORAGE)? {
        return Ok("restore_pending");
    }
    // Acquiring the file lock proves that any previous owner has exited its tick.
    if ledger.interrupted()? {
        return Ok("reconciliation_required");
    }
    let mut incident_view = None;
    let mut unavailable = false;
    for rule in ledger.ordered(&policy)? {
        if rule.disabled {
            continue;
        }
        let incidents = if matches!(rule.trigger, Trigger::Incident { .. }) {
            match incident_view.get_or_insert_with(|| crate::world::incidents(root)) {
                Ok(events) => events.as_slice(),
                Err(_) => {
                    unavailable = true;
                    continue;
                }
            }
        } else {
            &[]
        };
        let Some(key) = rule.due(at, incidents) else {
            continue;
        };
        if blocked(store)? {
            return Ok("foreground");
        }
        let Some(id) = ledger.reserve(rule, &key, at, &policy.initiative)? else {
            continue;
        };
        let (outcome, report) = rule.execute(root, store);
        ledger.finish(id, outcome, report)?;
        return Ok(outcome);
    }
    Ok(if unavailable {
        "world_unavailable"
    } else {
        "idle"
    })
}

pub(crate) fn run(args: Vec<OsString>) -> Result<()> {
    let [action, root, tail @ ..] = args.as_slice() else {
        return Err(Error::InvalidArguments);
    };
    let root = Path::new(root);
    let mut store = if action == "inbox" {
        match SqliteStore::inspect(root) {
            Err(jarvis::storage::StorageError::UnsupportedSchema) => SqliteStore::open(root),
            result => result,
        }
    } else {
        SqliteStore::open(root)
    }
    .map_err(|_| STORAGE)?;
    let reply = match (action.to_str(), tail) {
        (Some("tick"), []) => json!({"status":tick(root, &mut store)?}),
        (Some("inbox"), []) => ledger::Ledger::open(root)?.inbox()?,
        (Some("ack"), [id]) => {
            let id = id.to_str().and_then(|s| s.parse().ok()).ok_or(INVALID)?;
            ledger::Ledger::open(root)?.ack(id)?;
            json!({"acknowledged":id})
        }
        (Some(op @ ("pause" | "resume")), []) => {
            let paused = op == "pause";
            ledger::Ledger::open(root)?.set_paused(paused)?;
            json!({"paused":paused})
        }
        _ => return Err(Error::InvalidArguments),
    };
    writeln!(std::io::stdout().lock(), "{reply}").map_err(|_| Error::OutputFailed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn midnight_quiet_window_and_coalesced_schedule() {
        let policy: Policy = serde_json::from_value(json!({
            "quiet_utc":[1320,360],"rules":[{
                "id":"hourly","budget":4,"action":{"kind":"notify"},
                "trigger":{"kind":"schedule","at_ms":5,"every_ms":3600000}
            }]
        }))
        .unwrap();
        assert!(policy.quiet(23 * 3_600_000));
        assert!(policy.quiet(0));
        assert!(!policy.quiet(6 * 3_600_000));
        let rule = &policy.rules[0];
        assert_eq!(rule.due(4, &[]), None);
        assert_eq!(rule.due(7_200_008, &[]).as_deref(), Some("7200005"));
    }
}
