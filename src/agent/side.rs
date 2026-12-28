//! Owner CLI only. A side reply never enters the decision loop or the broker.
use super::{
    bounded_file, model_checkpoint_binding, owner_decision, untrusted_view,
    valid_observe_approvals, DataClass, MockResult, Mode, Owner, SqliteStore,
};
use crate::chat::{agent_config, agent_inference, Config, Reply};
use jarvis::storage::context::Reads;
use serde_json::{json, Value};
use std::{
    ffi::OsString,
    io::{Read, Write},
    sync::{atomic::AtomicBool, Arc},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn profiled(config: &Config) -> bool {
    config.local_only()
        && json!(config)["models"].as_array().is_some_and(|models| {
            models
                .iter()
                .all(|model| model["context"].is_object() && model["trusted_no_truncation"] == true)
        })
}

pub(crate) fn run(args: Vec<OsString>) -> Result<(), &'static str> {
    let [op, owner_flag, path, rest @ ..] = args.as_slice() else {
        return Err("invalid_arguments");
    };
    if owner_flag != "--owner" {
        return Err("invalid_arguments");
    }
    let owner: Owner = serde_json::from_str(&bounded_file(path)?).map_err(|_| "agent_input")?;
    if op == "status" && rest.is_empty() {
        guard(&owner)?;
        let progress = SqliteStore::open(&owner.store)
            .and_then(|store| store.side_snapshot(&owner.task, owner.revision))
            .map_err(|_| "agent_storage")?;
        return writeln!(std::io::stdout(), "{progress}").map_err(|_| "agent_output");
    }
    let [config_flag, file, options @ ..] = rest else {
        return Err("invalid_arguments");
    };
    if config_flag != "--config" {
        return Err("invalid_arguments");
    }
    let config = agent_config(file)?;
    if !profiled(&config) || !config.budget_is_in(&owner.store) {
        return Err("invalid_config");
    }
    match options {
        [flag, file] if op == "switch" && flag == "--to" => {
            authorize(&owner, &config, Some(&agent_config(file)?))
        }
        [flag, file] if op == "ask" && flag == "--input" => {
            let (expires, cancelled) = guard(&owner)?;
            let reply = ask(&owner, &config, &bounded_file(file)?, expires, &cancelled)?;
            writeln!(std::io::stdout(), "{reply}").map_err(|_| "agent_output")
        }
        [flag, id, range, offset]
            if op == "original" && flag == "--outcome" && range == "--offset" =>
        {
            let id = id
                .to_str()
                .and_then(|v| v.parse::<i64>().ok())
                .ok_or("invalid_arguments")?;
            let offset = offset
                .to_str()
                .and_then(|v| v.parse::<usize>().ok())
                .ok_or("invalid_arguments")?;
            original(&owner, &config, id, offset)
        }
        _ => Err("invalid_arguments"),
    }
}

fn original(owner: &Owner, config: &Config, id: i64, offset: usize) -> Result<(), &'static str> {
    if !extended(owner, config) {
        return Err("agent_input");
    }
    let (expires, cancelled) = guard(owner)?;
    let key = model_checkpoint_binding(owner, config)?;
    let mut store = SqliteStore::open(&owner.store).map_err(|_| "agent_storage")?;
    let snapshot = reads(owner, &key, expires, &cancelled)
        .inspect(&mut store)
        .map_err(|_| "agent_storage")?
        .ok_or("agent_steps")?;
    let raw = snapshot["value"].as_str().ok_or("agent_storage")?;
    let history: super::History = serde_json::from_str(raw).map_err(|_| "agent_storage")?;
    let index = history
        .outcomes
        .iter()
        .position(|v| *v == id)
        .ok_or("agent_input")?;
    let value = &history.values[index];
    let rest = value.get(offset..).ok_or("agent_input")?;
    // At most eight ASCII characters per escaped input byte, so this page never loses a byte.
    let mut end = rest.len().min(256);
    while !rest.is_char_boundary(end) {
        end -= 1;
    }
    let mut page = untrusted_view(&rest[..end], owner.data_class);
    page["outcome"] = json!(id);
    page["offset_bytes"] = json!(offset);
    page["next_offset_bytes"] = json!((end < rest.len()).then_some(offset + end));
    writeln!(std::io::stdout(), "{page}").map_err(|_| "agent_output")
}

fn expiry(owner: &Owner) -> Result<SystemTime, &'static str> {
    UNIX_EPOCH
        .checked_add(Duration::from_secs(owner.expires_unix))
        .filter(|t| *t > SystemTime::now())
        .ok_or("agent_expired")
}

fn guard(owner: &Owner) -> Result<(SystemTime, Arc<AtomicBool>), &'static str> {
    let expires = expiry(owner)?;
    let cancelled = Arc::new(AtomicBool::new(false));
    for signal in [signal_hook::consts::SIGINT, signal_hook::consts::SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&cancelled)).map_err(|_| "agent_signal")?;
    }
    Ok((expires, cancelled))
}

pub(crate) fn question(
    plan: &super::WorkerSnapshot,
    question: &str,
) -> Result<Value, &'static str> {
    let owner = &plan.owner;
    let file = plan.store.join("models.json");
    crate::world::owner_file(&file).map_err(|_| "invalid_config")?;
    let config = agent_config(file.as_os_str())?;
    if !profiled(&config) || !config.budget_is_in(&plan.store) {
        return Err("invalid_config");
    }
    ask(
        owner,
        &config,
        question,
        expiry(owner)?,
        &Arc::new(AtomicBool::new(false)),
    )
}

fn ask(
    owner: &Owner,
    config: &Config,
    question: &str,
    expires: SystemTime,
    cancelled: &Arc<AtomicBool>,
) -> Result<Value, &'static str> {
    if owner.data_class != DataClass::Public || question.trim().is_empty() || question.len() > 4096
    {
        return Err("agent_input");
    }
    let store = SqliteStore::open(&owner.store).map_err(|_| "agent_storage")?;
    if store.side_busy().map_err(|_| "agent_storage")? {
        return Err("foreground_pending");
    }
    let snapshot = store
        .side_snapshot(&owner.task, owner.revision)
        .map_err(|_| "agent_storage")?;
    let mut random = [0; 16];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(&mut random))
        .map_err(|_| "agent_input")?;
    let session = format!("side:{:032x}", u128::from_le_bytes(random));
    let prompt = json!({
        "instructions":"Read-only question. Return a JSON claim with your reply in value. No actions, tools, or changes to the task are available.",
        "question":question,"progress":snapshot
    });
    let output = agent_inference(
        config,
        Reply::Side,
        &prompt.to_string(),
        question,
        jarvis::inference::DataClass::Internal,
        cancelled,
        expires,
        (&session, 1),
        &owner.store,
        None,
    )
    .map_err(|(code, _)| code)?;
    let MockResult::Claim { value } =
        serde_json::from_str(&output).map_err(|_| "agent_inference")?
    else {
        return Err("agent_tool");
    };
    let view = untrusted_view(&value, jarvis::inference::DataClass::Internal);
    Ok(json!({"session":session,"answer":view}))
}

pub(super) fn extended(owner: &Owner, config: &Config) -> bool {
    owner.mode == Mode::ModelObserve
        && (!owner.additional_approvals.is_empty() || !owner.checkpoint_after_reads.is_empty())
        && owner.data_class == DataClass::Public
        && owner.diagnostic_grant.is_none()
        && owner.read_tool.is_none()
        && owner.inert_approval.is_none()
        && owner.write_approval.is_none()
        && jarvis::storage::flat_mock(&owner.resource)
        && valid_observe_approvals(owner)
        && std::env::var_os("JARVIS_EXECUTOR_SOCKET").is_none()
        && std::env::var_os("JARVIS_EXECUTOR_UID").is_none()
        && profiled(config)
        && config.budget_is_in(&owner.store)
}

pub(super) fn reads<'a>(
    owner: &'a Owner,
    binding: &'a [u8; 32],
    expires: SystemTime,
    cancelled: &'a AtomicBool,
) -> Reads<'a> {
    Reads {
        task: &owner.task,
        revision: owner.revision,
        resource: &owner.resource,
        approvals: std::iter::once(&owner.approval)
            .chain(&owner.additional_approvals)
            .map(String::as_str)
            .collect(),
        verify: &owner.read_approval,
        binding,
        expires,
        cancelled,
    }
}

fn compatible(mut old: Value, new: Value) -> bool {
    let (Some([from]), Some([to])) = (
        old["models"].as_array_mut().map(Vec::as_mut_slice),
        new["models"].as_array().map(Vec::as_slice),
    ) else {
        return false;
    };
    if from["name"] == to["name"]
        || to["name"].as_str().is_none_or(|s| s.trim().is_empty())
        || to["port"] == 0
        || to["trusted_no_truncation"] != true
        || from["context"]["window_tokens"].as_u64() > to["context"]["window_tokens"].as_u64()
    {
        return false;
    }
    // Allowlist changes: future config fields remain pinned by default.
    from["name"] = to["name"].clone();
    from["port"] = to["port"].clone();
    from["context"]["window_tokens"] = to["context"]["window_tokens"].clone();
    if !from["calibration"].is_null() && !to["calibration"].is_null() {
        if !to["calibration"]["run"].is_i64()
            || from["calibration"]["run"] == to["calibration"]["run"]
        {
            return false;
        }
        for field in ["run", "revision", "quantization", "backend", "template"] {
            from["calibration"][field] = to["calibration"][field].clone();
        }
    }
    old == new
}

pub(super) fn authorize(
    owner: &Owner,
    config: &Config,
    target: Option<&Config>,
) -> Result<(), &'static str> {
    if !extended(owner, config) {
        return Err("agent_input");
    }
    let (expires, cancelled) = guard(owner)?;
    let selected = target.unwrap_or(config);
    if target.is_some()
        && (!extended(owner, selected) || !compatible(json!(config), json!(selected)))
    {
        return Err("invalid_config");
    }
    let old = model_checkpoint_binding(owner, config)?;
    let next = model_checkpoint_binding(owner, selected)?;
    let reads = reads(owner, &old, expires, &cancelled);
    let mut store = SqliteStore::open(&owner.store).map_err(|_| "agent_storage")?;
    let snapshot = reads
        .inspect(&mut store)
        .map_err(|_| "agent_storage")?
        .ok_or("agent_steps")?;
    if let Some(target) = target {
        // Avoid rebinding to a window whose next reservation already exceeds the ledger.
        let target = json!(target);
        let window = target["models"][0]["context"]["window_tokens"]
            .as_u64()
            .ok_or("invalid_config")?;
        let input = target["budget"]["max_input_tokens"]
            .as_u64()
            .ok_or("invalid_config")?;
        let output = target["limits"]["max_tokens"]
            .as_u64()
            .ok_or("invalid_config")?;
        let limit = snapshot["inference_limit"]
            .as_u64()
            .ok_or("agent_storage")?;
        let spent = snapshot["inference_tokens"]
            .as_u64()
            .ok_or("agent_storage")?;
        if window.min(input + output) > limit.saturating_sub(spent) {
            return Err("budget_exceeded");
        }
    }
    let details = json!({
        "operation":if target.is_some() { "switch_and_authorize_resume" } else { "authorize_checkpoint_resume" },
        "owner":owner,"input":config,"target":target,"checkpoint":snapshot,
        "warning":"OFFLINE PREREQUISITE: stop ALL old workers, daemons and provider/executor processes and independently reconcile their outcomes before approving. No OS fencing. This authorizes one continuation."
    });
    if !owner_decision(&details, expires, &cancelled)? {
        return Err("agent_denied");
    }
    if !reads
        .authorize(&mut store, &snapshot, &next)
        .map_err(|_| "agent_storage")?
    {
        return Err("agent_steps");
    }
    Ok(())
}
