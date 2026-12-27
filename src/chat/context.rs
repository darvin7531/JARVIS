//! Admission for a profiled text model, before taking a workspace reservation.
use crate::provider::ContextBounds;
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Profile {
    window_tokens: NonZeroU32,
    template_tokens: NonZeroU32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) preferred_input_tokens: Option<NonZeroU32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) prefer_compact: Option<bool>,
}

impl Profile {
    pub(super) fn admit(
        &self,
        input_cap: u32,
        output: u32,
        prompt: &str,
        system: Option<&str>,
        format: Option<&serde_json::Value>,
    ) -> Result<ContextBounds, &'static str> {
        let room = self.window_tokens.get().saturating_sub(output);
        let input = input_cap.min(room);
        // shortcut: conservative byte fallback for byte-level text models until calibrated tokenizers.
        let schema_bytes = format.map_or(0, |schema| schema.to_string().len());
        let estimate = prompt.len() as u64
            + system.unwrap_or_default().len() as u64
            + schema_bytes as u64
            + u64::from(self.template_tokens.get());
        if estimate > u64::from(input) {
            return Err("budget_exceeded");
        }
        Ok(ContextBounds {
            input,
            window: input + output,
        })
    }
}

use rusqlite::{params, Connection, OpenFlags};
use serde_json::{json, Value};
use std::{ffi::OsString, io::Write, path::Path, time::Instant};

// Only lengths and reservation IDs cross the telemetry boundary. No prompt fingerprint.
#[allow(clippy::too_many_arguments)]
pub(super) fn sample(
    profile: &Profile,
    bounds: &ContextBounds,
    prompt: &str,
    original_bytes: usize,
    reason: Option<&str>,
    system: Option<&str>,
    schema: Option<&Value>,
    structured: bool,
    output: u32,
) -> Value {
    let input = structured
        .then(|| serde_json::from_str::<Value>(prompt).ok())
        .flatten();
    let bytes = |fields: &[&str]| -> usize {
        fields
            .iter()
            .filter_map(|field| input.as_ref()?.get(*field))
            .map(|v| v.to_string().len())
            .sum()
    };
    let schema = schema.map_or(0, |v| v.to_string().len());
    let system = system.map_or(0, str::len);
    json!({
        "window_tokens":profile.window_tokens,"effective_window":bounds.window,
        "input_cap":bounds.input,"output_reserve":output,"template_tokens":profile.template_tokens,
        "prompt_bytes":prompt.len(),"original_bytes":original_bytes,"system_bytes":system,
        "schema_bytes":schema,"estimated_input":prompt.len()+system+schema+profile.template_tokens.get() as usize,
        "compacted":reason.is_some(),"compaction_reason":reason,
        "preferred_input_tokens":profile.preferred_input_tokens.map(|n| n.get().min(bounds.input)),
        "tool_context":if bytes(&["tools","discovery"]) > 0 { "catalog" }
            else if bytes(&["completed_actions_untrusted"]) > 0 { "claim_only" } else { "none" },
        "sections_bytes":{
            "tools":bytes(&["tools","discovery"]),"skills":bytes(&["guide_untrusted"]),
            "memory":bytes(&["memory_untrusted"]),"history":bytes(&["completed_actions_untrusted"]),
            "observations":bytes(&["observation_views","observations_untrusted","value"]),
            "retrieval":bytes(&["retrieved_untrusted"]),"checkpoint":bytes(&["context"])
        }
    })
}

pub(super) fn record(
    config: &super::Config,
    reservation: i64,
    mut report: Value,
    started: Instant,
    first: Option<u64>,
    result: &Result<crate::provider::Usage, crate::provider::Error>,
) -> Result<(), &'static str> {
    let elapsed = started.elapsed();
    let (outcome, usage) = match result {
        Ok(u) => ("complete", Some(u)),
        Err(crate::provider::Error::Incomplete(u)) => ("incomplete", Some(u)),
        Err(_) => ("unsettled", None),
    };
    report["reservation"] = json!(reservation);
    report["outcome"] = json!(outcome);
    report["latency_ms"] = json!(elapsed.as_millis());
    report["ttft_ms"] = json!(first);
    if let Some(u) = usage {
        report["usage"] = json!({"input":u.input_tokens,"output":u.output_tokens});
        report["cache_tokens"] = json!(u.cache_tokens);
        report["reasoning_tokens"] = json!(u.reasoning_tokens);
        if !elapsed.is_zero() {
            report["output_per_second"] = json!(u.output_tokens as f64 / elapsed.as_secs_f64());
        }
    }
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::uninit();
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) } == 0 {
        report["core_peak_kib"] = json!(unsafe { usage.assume_init() }.ru_maxrss);
    }
    let mut db = super::profile::open(config, true)?;
    let tx = db.transaction().map_err(|_| "context_storage")?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS context_log(id INTEGER PRIMARY KEY, sample TEXT NOT NULL);
        DELETE FROM context_log WHERE id <= (SELECT max(id)-255 FROM context_log);",
    )
    .map_err(|_| "context_storage")?;
    tx.execute(
        "INSERT INTO context_log(sample) VALUES(?1)",
        params![report.to_string()],
    )
    .map_err(|_| "context_storage")?;
    tx.commit().map_err(|_| "context_storage")
}

pub(crate) fn inspect(args: Vec<OsString>) -> Result<(), &'static str> {
    let [op, root] = args.as_slice() else {
        return Err("invalid_arguments");
    };
    if op != "inspect" {
        return Err("invalid_arguments");
    }
    let root = Path::new(root);
    let store = jarvis::storage::SqliteStore::open(root).map_err(|_| "context_storage")?;
    let db = Connection::open_with_flags(
        root.join("model.sqlite3"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| "context_unavailable")?;
    let mut stmt = db
        .prepare("SELECT sample FROM context_log ORDER BY id DESC LIMIT 256")
        .map_err(|_| "context_unavailable")?;
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|_| "context_storage")?;
    let mut samples = Vec::new();
    for row in rows {
        let mut sample: Value = serde_json::from_str(&row.map_err(|_| "context_storage")?)
            .map_err(|_| "context_storage")?;
        let Some(fields) = sample.as_object_mut() else {
            return Err("context_storage");
        };
        // Never forward unknown text or nested metadata supplied through an edited metrics store.
        fields.retain(|key, value| match key.as_str() {
            "outcome" => matches!(
                value.as_str(),
                Some("complete" | "incomplete" | "unsettled")
            ),
            "compaction_reason" => {
                matches!(
                    value.as_str(),
                    Some("owner" | "preferred_input" | "input_limit")
                ) || value.is_null()
            }
            "tool_context" => matches!(value.as_str(), Some("catalog" | "claim_only" | "none")),
            "preferred_input_tokens" | "cache_tokens" | "reasoning_tokens" => {
                value.is_u64() || value.is_null()
            }
            "usage" | "sections_bytes" => value.as_object().is_some_and(|m| {
                m.iter().all(|(k, v)| {
                    matches!(
                        k.as_str(),
                        "input"
                            | "output"
                            | "tools"
                            | "skills"
                            | "memory"
                            | "history"
                            | "observations"
                            | "retrieval"
                            | "checkpoint"
                    ) && v.is_u64()
                })
            }),
            "window_tokens" | "effective_window" | "input_cap" | "output_reserve"
            | "template_tokens" | "prompt_bytes" | "original_bytes" | "system_bytes"
            | "schema_bytes" | "estimated_input" | "compacted" | "reservation" | "latency_ms"
            | "ttft_ms" | "output_per_second" | "core_peak_kib" => {
                value.is_number() || value.is_boolean() || value.is_null()
            }
            _ => false,
        });
        samples.push(sample);
    }
    let pending = store
        .pending_inference()
        .map_err(|_| "context_storage")?
        .len();
    let total = |key: &str| {
        samples
            .iter()
            .try_fold(0u64, |sum, s| sum.checked_add(s.get(key)?.as_u64()?))
    };
    let report = json!({"samples":samples,"pending":pending,"estimate":"UTF-8 bytes + template tokens",
        "usage_source":"provider","cache_tokens":total("cache_tokens"),"reasoning_tokens":total("reasoning_tokens")});
    writeln!(std::io::stdout(), "{report}").map_err(|_| "output_failed")
}
