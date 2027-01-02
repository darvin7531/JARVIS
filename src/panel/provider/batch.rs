//! One admission for all turns; serialize settlement, never provider I/O.
use super::{load, prepare, transport, Result, Saved, Turn, BUDGET, FAILED, INVALID};
use jarvis::storage::SqliteStore;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Mutex;
use std::thread;

pub(super) fn run(root: &Path, secrets: &Path, data: &Value, batch: bool) -> Result<Value> {
    let calls = if batch {
        let calls = data["calls"].as_array().ok_or("invalid_request")?;
        if data.as_object().ok_or("invalid_request")?.len() != 1 || !(1..=4).contains(&calls.len())
        {
            return Err("invalid_request");
        }
        calls.as_slice()
    } else {
        std::slice::from_ref(data)
    };
    let mut saved = load(root)?.ok_or(INVALID)?;
    let configured = saved.settings.limit;
    let mut ledger = SqliteStore::open(root).map_err(|_| "storage_failed")?;
    if let Some(limit) = ledger.panel_limit().map_err(|_| "storage_failed")? {
        saved.settings.limit = limit;
    }
    let c = &saved.settings;
    if c.blocked(root) {
        return Err("local_only");
    }
    let turns = calls
        .iter()
        .map(|call| prepare(c, call, batch))
        .collect::<Result<Vec<_>>>()?;
    let amounts: Vec<_> = turns.iter().map(|t| t.input + t.max_output).collect();
    let credential = saved.secret(secrets)?;
    let key = credential.as_ref().map(|s| c.key(s)).transpose()?;
    let pin = transport::prepare(&c.kind, &c.base_url)?;
    let ids = ledger
        .reserve_panel_batch(c.limit, &amounts)
        .map_err(|_| "storage_failed")?
        .ok_or(BUDGET)?;
    // Recheck the file against its original contents, not the effective Core limit.
    saved.settings.limit = configured;
    let c = &saved.settings;
    // Admission may wait for a writer. Nothing has left the process yet.
    if let Err(error) = recheck(root, &saved) {
        for id in ids {
            ledger.settle_tokens(id, 0).map_err(|_| BUDGET)?;
        }
        return Err(error);
    }
    let ledger = Mutex::new(ledger);
    let settle = |id, tokens| {
        ledger
            .lock()
            .map_err(|_| BUDGET)?
            .settle_tokens(id, tokens)
            .map_err(|_| BUDGET)
    };
    let dispatch = |id, turn: &Turn<'_>| -> Result<Value> {
        if batch {
            if let Err(error) = recheck(root, &saved) {
                settle(id, 0)?;
                return Err(error);
            }
        }
        let reply = transport::send(c, pin.as_deref(), key, turn, batch);
        let reserved = turn.input + turn.max_output;
        let mut result = match &reply {
            Ok(r) if !r.estimated => {
                let tokens = r.input.checked_add(r.output).ok_or(FAILED)?;
                settle(id, tokens)?;
                if r.input > turn.input || r.output > turn.max_output {
                    return Err(BUDGET);
                }
                json!({"tokens":tokens,"input_tokens":r.input})
            }
            _ if c.gentle => {
                ledger
                    .lock()
                    .map_err(|_| BUDGET)?
                    .estimate_panel_usage(id, reserved)
                    .map_err(|_| BUDGET)?;
                json!({"tokens":reserved,"estimated":true})
            }
            _ => return Err(FAILED),
        };
        let Ok(reply) = reply else {
            if batch {
                result["error"] = "usage_estimated".into();
                return Ok(result);
            }
            return Err("usage_estimated");
        };
        if let Some(proposal) = reply.content? {
            result["proposal"] = proposal;
        }
        if batch {
            result["text"] = reply.text.into();
        }
        Ok(result)
    };
    if !batch {
        return dispatch(ids[0], &turns[0]);
    }
    thread::scope(|scope| {
        let mut workers = Vec::new();
        for (id, turn) in ids.into_iter().zip(&turns) {
            let worker = thread::Builder::new().spawn_scoped(scope, move || dispatch(id, turn));
            workers.push((id, worker));
        }
        let mut results = Vec::new();
        for (id, worker) in workers {
            let result = match worker {
                Ok(worker) => worker.join().unwrap_or(Err(FAILED)),
                Err(_) => settle(id, 0).and(Err(FAILED)),
            };
            results.push(result.unwrap_or_else(|error| json!({"error":error})));
        }
        Ok(Value::Array(results))
    })
}

fn recheck(root: &Path, saved: &Saved) -> Result<()> {
    if load(root)?.as_ref() != Some(saved) {
        return Err(INVALID);
    }
    if saved.settings.blocked(root) {
        return Err("local_only");
    }
    Ok(())
}
