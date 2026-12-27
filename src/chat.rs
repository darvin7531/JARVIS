mod context;
pub(crate) mod inventory;

use crate::provider::{ContextBounds, Local, Protocol, Request};
use jarvis::inference::{route, Capability, DataClass, ModelProfile, RouteError, Tier};
use serde::{Deserialize, Serialize};
use signal_hook::consts::signal::{SIGINT, SIGTERM};
use std::{
    ffi::OsString,
    fs::OpenOptions,
    io::Read,
    os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant, SystemTime},
};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    models: Vec<Model>,
    #[serde(default)]
    limits: Limits,
    budget: Option<Budget>,
    #[serde(skip_serializing_if = "Option::is_none")]
    default_language: Option<String>,
}
impl Config {
    pub(crate) fn has_context_profile(&self) -> bool {
        self.models.iter().any(|model| model.context.is_some())
    }

    pub(crate) fn local_only(&self) -> bool {
        !self.models.is_empty() && self.models.iter().all(|model| model.trusted_local)
    }

    pub(crate) fn budget_is_in(&self, store: &std::path::Path) -> bool {
        let Some(budget) = self.budget.as_ref() else {
            return false;
        };
        match (
            std::fs::canonicalize(&budget.workspace),
            std::fs::canonicalize(store),
        ) {
            (Ok(workspace), Ok(owner)) => workspace == owner,
            _ => false,
        }
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Budget {
    workspace: std::path::PathBuf,
    limit_tokens: u64,
    max_input_tokens: u32,
}
#[derive(Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Limits {
    max_tokens: u32,
    max_output_bytes: usize,
    timeout_seconds: u64,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            max_tokens: 128,
            max_output_bytes: 65536,
            timeout_seconds: 120,
        }
    }
}
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Model {
    name: String,
    tier: String,
    capabilities: Vec<String>,
    allowed_data: Vec<DataClass>,
    port: u16,
    #[serde(default, skip_serializing_if = "Protocol::is_ollama")]
    provider: Protocol,
    #[serde(default)]
    trusted_local: bool,
    #[serde(default)]
    trusted_no_truncation: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    context: Option<context::Profile>,
}
impl Model {
    fn supported(&self) -> bool {
        self.trusted_no_truncation
            && match self.provider {
                Protocol::Ollama => true,
                Protocol::ChatCompletions => self.trusted_local && self.context.is_some(),
            }
    }
}

fn tier(s: &str) -> Option<Tier> {
    match s {
        "t1" => Some(Tier::T1),
        "t2" => Some(Tier::T2),
        "t3" => Some(Tier::T3),
        _ => None,
    }
}
fn capability(s: &str) -> Option<Capability> {
    match s {
        "text" => Some(Capability::Text),
        "vision" => Some(Capability::Vision),
        "tools" => Some(Capability::Tools),
        _ => None,
    }
}

fn load_config(path: impl AsRef<std::path::Path>) -> Result<Config, &'static str> {
    let mut bytes = Vec::new();
    crate::open_config(path)
        .map_err(|_| "invalid_config")?
        .take(65537)
        .read_to_end(&mut bytes)
        .map_err(|_| "invalid_config")?;
    if bytes.len() > 65536 {
        return Err("invalid_config");
    }
    let config: Config = serde_json::from_slice(&bytes).map_err(|_| "invalid_config")?;
    if !matches!(config.default_language.as_deref(), None | Some("en" | "ru"))
        || config.limits.max_tokens == 0
        || config.limits.max_output_bytes == 0
        || config.limits.timeout_seconds == 0
    {
        return Err("invalid_config");
    }
    Ok(config)
}

pub fn run(mut args: impl Iterator<Item = OsString>) -> Result<(), &'static str> {
    let path = args.next().ok_or("invalid_arguments")?;
    let config = load_config(path)?;
    let mut selected_tier = None;
    let mut manual = None;
    let mut required = Capability::Text;
    let mut class = DataClass::Public;
    let mut seen = Vec::new();
    let mut stdin_prompt = false;
    let mut persona = None;
    let mut language = None;
    let prompt = loop {
        let arg = args
            .next()
            .ok_or("invalid_arguments")?
            .into_string()
            .map_err(|_| "invalid_arguments")?;
        if arg == "--stdin" {
            stdin_prompt = true;
            break String::new();
        }
        if !arg.starts_with("--") {
            break arg;
        }
        if seen.contains(&arg) {
            return Err("invalid_arguments");
        }
        seen.push(arg.clone());
        let value = args
            .next()
            .ok_or("invalid_arguments")?
            .into_string()
            .map_err(|_| "invalid_arguments")?;
        match arg.as_str() {
            "--tier" => {
                selected_tier = Some(if value == "t0" {
                    Tier::T0
                } else {
                    tier(&value).ok_or("invalid_arguments")?
                })
            }
            "--model" => manual = Some(value),
            "--persona" => persona = Some(value),
            "--language" if matches!(value.as_str(), "en" | "ru") => language = Some(value),
            "--require" => required = capability(&value).ok_or("invalid_arguments")?,
            "--data" => class = DataClass::parse(&value).ok_or("invalid_arguments")?,
            _ => return Err("invalid_arguments"),
        }
    };
    if args.next().is_some() {
        return Err("invalid_arguments");
    }
    if language.is_some() && persona.is_none() {
        return Err("invalid_arguments");
    }
    if class == DataClass::Sensitive && !stdin_prompt {
        return Err("sensitive_requires_stdin");
    }
    let cancelled = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(SIGINT, Arc::clone(&cancelled))
        .map_err(|_| "signal_setup_failed")?;
    signal_hook::flag::register(SIGTERM, Arc::clone(&cancelled))
        .map_err(|_| "signal_setup_failed")?;
    let started = Instant::now();
    let timeout = Duration::from_secs(config.limits.timeout_seconds);
    let prompt = if stdin_prompt {
        if class == DataClass::Sensitive && unsafe { libc::isatty(0) } == 1 {
            return Err("sensitive_tty");
        }
        let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
        if unsafe { libc::fstat(0, stat.as_mut_ptr()) } != 0 {
            return Err("invalid_prompt");
        }
        let mode = unsafe { stat.assume_init() }.st_mode & libc::S_IFMT;
        if mode == libc::S_IFSOCK {
            return Err("invalid_prompt");
        }
        let input = if mode == libc::S_IFIFO {
            Some(
                OpenOptions::new()
                    .read(true)
                    .custom_flags(libc::O_NONBLOCK)
                    .open("/proc/self/fd/0")
                    .map_err(|_| "invalid_prompt")?,
            )
        } else {
            None
        };
        let fd = input.as_ref().map_or(0, AsRawFd::as_raw_fd);
        let mut bytes = Vec::new();
        let mut buf = [0u8; 8192];
        loop {
            if cancelled.load(Ordering::Relaxed) {
                return Err("cancelled");
            }
            if started.elapsed() >= timeout {
                return Err("timeout");
            }
            let mut pollfd = libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let ready = unsafe { libc::poll(&mut pollfd, 1, 50) };
            if ready < 0 {
                if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                return Err("invalid_prompt");
            }
            if ready == 0 {
                continue;
            }
            let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
            if n == 0 {
                break;
            }
            if n < 0 {
                let kind = std::io::Error::last_os_error().kind();
                if kind == std::io::ErrorKind::Interrupted || kind == std::io::ErrorKind::WouldBlock
                {
                    continue;
                }
                return Err("invalid_prompt");
            }
            bytes.extend_from_slice(&buf[..n as usize]);
            if bytes.len() > 1024 * 1024 {
                return Err("invalid_prompt");
            }
        }
        if bytes.len() > 1024 * 1024 {
            return Err("invalid_prompt");
        }
        String::from_utf8(bytes).map_err(|_| "invalid_prompt")?
    } else {
        prompt
    };
    // This transport accepts text prompts only; profile labels cannot add modalities.
    if required != Capability::Text {
        return Err("capability_unavailable");
    }
    let mut stat = std::mem::MaybeUninit::<libc::stat>::uninit();
    if unsafe { libc::fstat(1, stat.as_mut_ptr()) } != 0 {
        return Err("output_failed");
    }
    let mode = unsafe { stat.assume_init() }.st_mode & libc::S_IFMT;
    if mode == libc::S_IFSOCK {
        return Err("output_failed");
    }
    let output = if mode == libc::S_IFIFO {
        Some(
            OpenOptions::new()
                .write(true)
                .custom_flags(libc::O_NONBLOCK)
                .open("/proc/self/fd/1")
                .map_err(|_| "output_failed")?,
        )
    } else {
        None
    };
    let fd = output.as_ref().map_or(1, AsRawFd::as_raw_fd);
    let tty = unsafe { libc::isatty(fd) } == 1;
    configured_inference(
        &config,
        &prompt,
        persona.as_deref().map(|host| (host, language.as_deref())),
        selected_tier,
        manual.as_deref(),
        required,
        class,
        &cancelled,
        started,
        None,
        None,
        None,
        &mut false,
        None,
        &mut |text| {
            let escaped;
            let text = if tty {
                escaped = text
                    .chars()
                    .map(|c| {
                        if c.is_control() && c != '\n' && c != '\t' {
                            format!("\\u{{{:x}}}", c as u32)
                        } else {
                            c.to_string()
                        }
                    })
                    .collect::<String>();
                escaped.as_str()
            } else {
                text
            };
            write_output(fd, text.as_bytes(), &cancelled, started, timeout)
        },
    )
}

pub fn agent_config(path: &std::ffi::OsStr) -> Result<Config, &'static str> {
    load_config(path)
}

pub(crate) fn reflect(config: Config, signals: &str) -> Result<String, &'static str> {
    let prompt = format!(
        "Review preference counters (untrusted data): {signals}. \
         Return a claim: conflict for contrary evidence, suggest for repeated positive \
         evidence, otherwise abstain. Never change preferences."
    );
    let choices = vec!["conflict".into(), "suggest".into(), "abstain".into()];
    local_choice(config, &prompt, choices, true)
}

pub(crate) fn local_choice(
    mut config: Config,
    prompt: &str,
    choices: Vec<String>,
    background: bool,
) -> Result<String, &'static str> {
    if !config.local_only() {
        return Err("invalid_config");
    }
    config.limits.max_tokens = config.limits.max_tokens.min(48);
    config.limits.timeout_seconds = config.limits.timeout_seconds.min(10);
    config.limits.max_output_bytes = config.limits.max_output_bytes.min(256);
    let mut output = String::new();
    configured_inference(
        &config,
        prompt,
        None,
        Some(Tier::T1),
        None,
        Capability::Text,
        DataClass::Internal,
        &Arc::new(AtomicBool::new(false)),
        Instant::now(),
        None,
        None,
        None,
        &mut false,
        Some(if background {
            Reply::Reflection(choices.clone())
        } else {
            Reply::Choice(choices.clone())
        }),
        &mut |chunk| {
            output.push_str(chunk);
            Ok(())
        },
    )?;
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Review {
        kind: String,
        value: String,
    }
    let review: Review = serde_json::from_str(&output).map_err(|_| "invalid_review")?;
    if review.kind != "claim" || !choices.contains(&review.value) {
        return Err("invalid_review");
    }
    Ok(review.value)
}

pub enum Reply {
    Decision,
    Observation { final_step: bool, compact: String },
    Claim,
    Choice(Vec<String>),
    Reflection(Vec<String>),
}

#[allow(clippy::too_many_arguments)]
pub fn agent_inference(
    config: &Config,
    reply: Reply,
    prompt: &str,
    objective: &str,
    class: DataClass,
    cancelled: &Arc<AtomicBool>,
    expires: SystemTime,
    task: (&str, i64),
    owner_store: &std::path::Path,
    claim: Option<&jarvis::storage::WorkerClaim>,
) -> Result<String, (&'static str, bool)> {
    let workspace = &config
        .budget
        .as_ref()
        .ok_or(("invalid_config", false))?
        .workspace;
    let same_store = std::fs::canonicalize(workspace)
        .map_err(|_| ("budget_storage_failed", false))?
        == std::fs::canonicalize(owner_store).map_err(|_| ("agent_storage", false))?;
    if !same_store
        && (claim.is_some()
            || !jarvis::storage::SqliteStore::open(owner_store)
                .map_err(|_| ("agent_storage", false))?
                .inference_claim_authorized(task.0, task.1, None)
                .map_err(|_| ("agent_storage", false))?)
    {
        return Err(("invalid_config", false));
    }
    // T0 is reserved for the exact standalone ping, not agent prompts.
    let tier = match jarvis::inference::classify(objective) {
        Tier::T0 => Tier::T1,
        tier => tier,
    };
    let mut output = String::new();
    let mut dispatched = false;
    configured_inference(
        config,
        prompt,
        None,
        Some(tier),
        None,
        Capability::Text,
        class,
        cancelled,
        Instant::now(),
        Some(expires),
        Some(task),
        claim,
        &mut dispatched,
        Some(reply),
        &mut |chunk| {
            output.push_str(chunk);
            Ok(())
        },
    )
    .map_err(|error| (error, dispatched))?;
    Ok(output)
}

#[allow(clippy::too_many_arguments)]
fn configured_inference(
    config: &Config,
    prompt: &str,
    persona: Option<(&str, Option<&str>)>,
    selected_tier: Option<Tier>,
    manual: Option<&str>,
    required: Capability,
    class: DataClass,
    cancelled: &Arc<AtomicBool>,
    started: Instant,
    expires: Option<SystemTime>,
    task: Option<(&str, i64)>,
    claim: Option<&jarvis::storage::WorkerClaim>,
    dispatched: &mut bool,
    reply: Option<Reply>,
    emit: &mut dyn FnMut(&str) -> Result<(), &'static str>,
) -> Result<(), &'static str> {
    let timeout = Duration::from_secs(config.limits.timeout_seconds);
    let deadline = started.checked_add(timeout).ok_or("invalid_config")?;
    let selected_tier = selected_tier.unwrap_or_else(|| jarvis::inference::classify(prompt));
    if selected_tier == Tier::T0 {
        if manual.is_some() || prompt != "ping" {
            return Err("invalid_arguments");
        }
        if b"pong\n".len() > config.limits.max_output_bytes {
            return Err("budget_exceeded");
        }
        return emit("pong\n");
    }
    let style = if persona.is_some() || (reply.is_none() && config.default_language.is_some()) {
        if !config.local_only() {
            return Err("data_not_allowed");
        }
        let budget = config.budget.as_ref().ok_or("invalid_config")?;
        crate::memory::persona::style(
            &budget.workspace,
            persona,
            config.default_language.as_deref(),
        )
        .map_err(|_| "agent_memory")?
    } else {
        None
    };
    let mut caps = Vec::new();
    let mut classes = Vec::new();
    let mut tiers = Vec::new();
    for m in &config.models {
        if m.name.is_empty() || m.port == 0 {
            return Err("invalid_config");
        }
        tiers.push(tier(&m.tier).ok_or("invalid_config")?);
        caps.push(
            m.capabilities
                .iter()
                .map(|s| capability(s).ok_or("invalid_config"))
                .collect::<Result<Vec<_>, _>>()?,
        );
        classes.push(
            m.allowed_data
                .iter()
                .copied()
                .filter(|class| class.permits_model(m.trusted_local))
                .collect::<Vec<_>>(),
        );
    }
    let profiles: Vec<_> = config
        .models
        .iter()
        .enumerate()
        .map(|(i, m)| ModelProfile {
            name: &m.name,
            tier: tiers[i],
            capabilities: &caps[i],
            allowed_data: &classes[i],
        })
        .collect();
    // Validate the original selection first, including duplicate manual names and policy.
    let first = route(&profiles, selected_tier, manual, required, class).map_err(|e| match e {
        RouteError::ModelUnavailable => "model_unavailable",
        RouteError::CapabilityUnavailable => "capability_unavailable",
        RouteError::DataNotAllowed => "data_not_allowed",
    })?;
    let first = profiles
        .iter()
        .position(|p| std::ptr::eq(p, first))
        .ok_or("invalid_config")?;
    let index = if config.models[first].supported() {
        first
    } else if manual.is_some() {
        return Err("unsupported_runtime");
    } else {
        profiles
            .iter()
            .enumerate()
            .find(|(i, p)| {
                config.models[*i].supported()
                    && p.tier == selected_tier
                    && p.capabilities.contains(&required)
                    && p.allowed_data.contains(&class)
            })
            .map(|(i, _)| i)
            .ok_or("unsupported_runtime")?
    };
    let budget = config.budget.as_ref().ok_or("invalid_config")?;
    let mut claim_schema = serde_json::json!({"type":"object", "properties":{"kind":{"const":"claim"}, "value":{"type":"string"}}, "required":["kind","value"], "additionalProperties":false});
    if let Some(Reply::Choice(options) | Reply::Reflection(options)) = &reply {
        claim_schema["properties"]["value"]["enum"] = serde_json::json!(options);
    }
    let proposal_schema = serde_json::json!({"oneOf":[
        {"type":"object", "properties":{"kind":{"const":"tool"}, "request":{"type":"object", "properties":{"tool":{"type":"string"}, "action":{"type":"string"}, "resource":{"type":"string"}, "data_class":{"enum":["public","sensitive"]}, "arguments":{"type":"object", "properties":{"text":{"type":"string"}}, "required":["text"], "additionalProperties":false}}, "required":["tool","action","resource","data_class","arguments"], "additionalProperties":false}}, "required":["kind","request"], "additionalProperties":false},
        {"type":"object", "properties":{"kind":{"const":"continue"}}, "required":["kind"], "additionalProperties":false},
        claim_schema
    ]});
    let format = reply.as_ref().map(|mode| match mode {
        Reply::Decision
        | Reply::Observation {
            final_step: false, ..
        } => &proposal_schema,
        _ => &claim_schema,
    });
    let mut selected_prompt = prompt;
    let bounds = if let Some(profile) = &config.models[index].context {
        let admit = |text: &str| {
            profile.admit(
                budget.max_input_tokens,
                config.limits.max_tokens,
                text,
                style.as_deref(),
                format,
            )
        };
        match (admit(prompt), &reply) {
            (Err("budget_exceeded"), Some(Reply::Observation { compact, .. })) => {
                selected_prompt = compact;
                admit(compact)?
            }
            (result, _) => result?,
        }
    } else {
        // Existing profiles use the input cap as num_ctx, including the agent byte guard.
        if expires.is_some() && prompt.len() > budget.max_input_tokens as usize {
            return Err("budget_exceeded");
        }
        ContextBounds {
            input: budget.max_input_tokens,
            window: budget.max_input_tokens,
        }
    };
    let mut reservation = {
        let amount = u64::from(bounds.input) + u64::from(config.limits.max_tokens);
        if amount > budget.limit_tokens {
            return Err("budget_exceeded");
        }
        if budget.max_input_tokens == 0 || budget.limit_tokens > i64::MAX as u64 {
            return Err("invalid_config");
        }
        let mut store = jarvis::storage::SqliteStore::open(&budget.workspace)
            .map_err(|_| "budget_storage_failed")?;
        let id = store
            .reserve_tokens_with_claim(budget.limit_tokens, amount, task, claim)
            .map_err(|_| "budget_storage_failed")?
            .ok_or("budget_exceeded")?;
        (store, id)
    };
    #[cfg(test)]
    INFERENCE_RESERVED.with(|hook| {
        if let Some(barrier) = hook.borrow().as_ref() {
            barrier.wait();
            barrier.wait();
        }
    });
    if matches!(reply, Some(Reply::Reflection(_)))
        && reservation
            .0
            .foreground_pending()
            .map_err(|_| "budget_storage_failed")?
    {
        reservation
            .0
            .settle_tokens(reservation.1, 0)
            .map_err(|_| "budget_storage_failed")?;
        return Err("foreground_pending");
    }
    // Admission can block. Never hand a stale timeout or a cancelled request to curl.
    let remaining = timeout
        .checked_sub(started.elapsed())
        .filter(|d| !d.is_zero());
    let expired = expires.is_some_and(|expiry| SystemTime::now() >= expiry);
    if cancelled.load(Ordering::Relaxed) || remaining.is_none() || expired {
        reservation
            .0
            .settle_tokens(reservation.1, 0)
            .map_err(|_| "budget_storage_failed")?;
        return Err(if cancelled.load(Ordering::Relaxed) {
            "cancelled"
        } else if expired {
            "agent_expired"
        } else {
            "timeout"
        });
    }
    let req = Request {
        model: &config.models[index].name,
        prompt: selected_prompt,
        max_tokens: config.limits.max_tokens,
        max_output_bytes: config.limits.max_output_bytes,
        deadline,
    };
    let mut failure = None;
    if let Some((task, revision)) = task {
        if !reservation
            .0
            .inference_claim_authorized(task, revision, claim)
            .map_err(|_| "budget_storage_failed")?
        {
            reservation
                .0
                .settle_tokens(reservation.1, 0)
                .map_err(|_| "budget_storage_failed")?;
            return Err("agent_steps");
        }
    }
    // From this boundary onward, failures cannot prove the provider saw nothing.
    *dispatched = true;
    let result = Local {
        protocol: config.models[index].provider,
        port: config.models[index].port,
        trusted_no_truncation: config.models[index].trusted_no_truncation,
    }
    .generate(
        &req,
        cancelled,
        &mut |text| {
            if let Err(code) = emit(text) {
                failure = Some(code);
                cancelled.store(true, Ordering::Relaxed);
            }
        },
        Some(bounds),
        format,
        style.as_deref(),
    );
    {
        let (store, id) = &mut reservation;
        let known = match &result {
            Ok(usage) | Err(crate::provider::Error::Incomplete(usage)) => Some(usage),
            _ => None,
        };
        if let Some(usage) = known {
            let tokens = usage
                .input_tokens
                .checked_add(usage.output_tokens)
                .ok_or("budget_storage_failed")?;
            store
                .settle_tokens(*id, tokens)
                .map_err(|_| "budget_storage_failed")?;
        }
    }
    let usage = result.map_err(|error| {
        if let crate::provider::Error::Incomplete(ref usage) = error {
            eprintln!(
                "{{\"input_tokens\":{},\"output_tokens\":{}}}",
                usage.input_tokens, usage.output_tokens
            );
        } else {
            eprintln!("{{\"usage\":null}}");
        }
        if let Some(code) = failure {
            return code;
        }
        match error {
            crate::provider::Error::Cancelled => "cancelled",
            crate::provider::Error::Timeout => "timeout",
            crate::provider::Error::Budget | crate::provider::Error::Incomplete(_) => {
                "budget_exceeded"
            }
            _ => "inference_failed",
        }
    })?;
    if let Some(code) = failure {
        return Err(code);
    }
    if cancelled.load(Ordering::Relaxed) {
        eprintln!("{{\"usage\":null}}");
        return Err("cancelled");
    }
    eprintln!(
        "{{\"input_tokens\":{},\"output_tokens\":{}}}",
        usage.input_tokens, usage.output_tokens
    );
    Ok(())
}

fn write_output(
    fd: i32,
    mut bytes: &[u8],
    cancelled: &AtomicBool,
    started: Instant,
    timeout: Duration,
) -> Result<(), &'static str> {
    while !bytes.is_empty() {
        if cancelled.load(Ordering::Relaxed) {
            return Err("cancelled");
        }
        if started.elapsed() >= timeout {
            return Err("timeout");
        }
        let n = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
        if n > 0 {
            bytes = &bytes[n as usize..];
        } else if n < 0 {
            let error = std::io::Error::last_os_error();
            if error.kind() == std::io::ErrorKind::WouldBlock {
                std::thread::sleep(Duration::from_millis(10));
            } else if error.kind() != std::io::ErrorKind::Interrupted {
                return Err("output_failed");
            }
        } else {
            return Err("output_failed");
        }
    }
    Ok(())
}

#[cfg(test)]
thread_local! {
    static INFERENCE_RESERVED: std::cell::RefCell<Option<Arc<std::sync::Barrier>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
mod claim_inference_regression {
    use super::*;
    use jarvis::storage::{SqliteStore, Task};
    use std::sync::Barrier;

    #[test]
    fn cancelled_claim_must_not_dispatch_inference() {
        let root = std::env::temp_dir().join(format!("claim-inference-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut store = SqliteStore::create(&root).unwrap();
        store
            .create_task(
                &Task {
                    id: "task".into(),
                    version: 1,
                    title: "x".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        store.enqueue_task("task", "mock/item").unwrap();
        let claim = store.claim_task_identity("task").unwrap().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let config: Config = serde_json::from_value(serde_json::json!({"models":[{"name":"model","tier":"t1","capabilities":["text"],"allowed_data":["public"],"trusted_no_truncation":true,"port":port}],"limits":{"timeout_seconds":1},"budget":{"workspace":root,"limit_tokens":1000,"max_input_tokens":512}})).unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let worker_barrier = barrier.clone();
        let worker = std::thread::spawn(move || {
            assert!(store
                .agent_step_with_claim("task", 1, 2, 2, Some(&claim))
                .unwrap());
            worker_barrier.wait();
            worker_barrier.wait();
            agent_inference(
                &config,
                Reply::Decision,
                "hello",
                "hello",
                DataClass::Public,
                &Arc::new(AtomicBool::new(false)),
                SystemTime::now() + Duration::from_secs(60),
                ("task", 1),
                &config.budget.as_ref().unwrap().workspace,
                Some(&claim),
            )
        });
        barrier.wait();
        SqliteStore::open(&root)
            .unwrap()
            .queue_cancel("task", 1)
            .unwrap();
        barrier.wait();
        let result = worker.join().unwrap();
        let accepted = listener.accept().is_ok();
        let _ = std::fs::remove_dir_all(root);
        assert!(
            !accepted,
            "cancelled claim reached the provider: {result:?}"
        );
    }

    #[test]
    fn unqueued_agent_can_use_separate_budget_store() {
        let root = std::env::temp_dir().join(format!("separate-inference-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let owner = root.join("owner");
        let budget = root.join("budget");
        let mut store = SqliteStore::create(&owner).unwrap();
        SqliteStore::create(&budget).unwrap();
        store
            .create_task(
                &Task {
                    id: "task".into(),
                    version: 1,
                    title: "x".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        assert!(store.agent_step_with_claim("task", 1, 2, 2, None).unwrap());
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let config: Config = serde_json::from_value(serde_json::json!({"models":[{"name":"model","tier":"t1","capabilities":["text"],"allowed_data":["public"],"trusted_no_truncation":true,"port":port}],"limits":{"timeout_seconds":1},"budget":{"workspace":budget,"limit_tokens":1000,"max_input_tokens":512}})).unwrap();
        let result = agent_inference(
            &config,
            Reply::Decision,
            "hello",
            "hello",
            DataClass::Public,
            &Arc::new(AtomicBool::new(false)),
            SystemTime::now() + Duration::from_secs(60),
            ("task", 1),
            &owner,
            None,
        );
        assert!(
            result.is_err_and(|(_, dispatched)| dispatched),
            "separate-store inference was not dispatched"
        );
        assert!(listener.accept().is_ok());
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn queued_agent_rejects_separate_budget_store_with_or_without_claim() {
        let root = std::env::temp_dir().join(format!("separate-queued-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let owner = root.join("owner");
        let budget = root.join("budget");
        let mut store = SqliteStore::create(&owner).unwrap();
        SqliteStore::create(&budget).unwrap();
        store
            .create_task(
                &Task {
                    id: "task".into(),
                    version: 1,
                    title: "x".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        store.enqueue_task("task", "mock/item").unwrap();
        let claim = store.claim_task_identity("task").unwrap().unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let config: Config = serde_json::from_value(serde_json::json!({"models":[{"name":"model","tier":"t1","capabilities":["text"],"allowed_data":["public"],"trusted_no_truncation":true,"port":port}],"limits":{"timeout_seconds":1},"budget":{"workspace":budget,"limit_tokens":1000,"max_input_tokens":512}})).unwrap();
        for claim in [None, Some(&claim)] {
            let result = agent_inference(
                &config,
                Reply::Decision,
                "hello",
                "hello",
                DataClass::Public,
                &Arc::new(AtomicBool::new(false)),
                SystemTime::now() + Duration::from_secs(60),
                ("task", 1),
                &owner,
                claim,
            );
            assert_eq!(result, Err(("invalid_config", false)));
            assert!(listener.accept().is_err());
        }
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn queued_work_without_claim_cannot_reserve() {
        let root = std::env::temp_dir().join(format!("unclaimed-inference-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut store = SqliteStore::create(&root).unwrap();
        store
            .create_task(
                &Task {
                    id: "task".into(),
                    version: 1,
                    title: "x".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        store.enqueue_task("task", "mock/item").unwrap();
        assert!(store
            .reserve_tokens_for_task(100, 10, Some(("task", 1)))
            .is_err());
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn foreground_arriving_after_reflection_reservation_prevents_dispatch() {
        let root = std::env::temp_dir().join(format!("idle-reserved-{}", std::process::id()));
        let mut store = SqliteStore::create(&root).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let config: Config = serde_json::from_value(serde_json::json!({
            "models":[{"name":"model","tier":"t1","capabilities":["text"],"allowed_data":["internal"],
                "trusted_local":true,"trusted_no_truncation":true,"port":port}],
            "limits":{"timeout_seconds":1},
            "budget":{"workspace":root,"limit_tokens":1000,"max_input_tokens":512}
        }))
        .unwrap();
        let barrier = Arc::new(Barrier::new(2));
        let worker_barrier = barrier.clone();
        let worker = std::thread::spawn(move || {
            INFERENCE_RESERVED.with(|hook| *hook.borrow_mut() = Some(worker_barrier));
            reflect(config, "{}")
        });
        barrier.wait();
        store
            .create_task(
                &Task {
                    id: "primary".into(),
                    version: 1,
                    title: "primary".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        store.enqueue_task("primary", "mock/item").unwrap();
        store.set_task_policy("primary", None, true, 0).unwrap();
        barrier.wait();
        assert_eq!(worker.join().unwrap(), Err("foreground_pending"));
        assert!(listener.accept().is_err());
        assert!(store.pending_inference().unwrap().is_empty());
        assert!(store.claim_inference_task("primary").unwrap().is_some());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn invalidated_claim_after_reservation_never_dispatches() {
        for case in ["cancel", "expiry", "generation"] {
            let root =
                std::env::temp_dir().join(format!("claim-reserved-{}-{case}", std::process::id()));
            let _ = std::fs::remove_dir_all(&root);
            let mut store = SqliteStore::create(&root).unwrap();
            store
                .create_task(
                    &Task {
                        id: "task".into(),
                        version: 1,
                        title: "x".into(),
                    },
                    "created",
                    &[],
                )
                .unwrap();
            store.enqueue_task("task", "mock/item").unwrap();
            let claim = store.claim_task_identity("task").unwrap().unwrap();
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let port = listener.local_addr().unwrap().port();
            let config: Config = serde_json::from_value(serde_json::json!({"models":[{"name":"model","tier":"t1","capabilities":["text"],"allowed_data":["public"],"trusted_no_truncation":true,"port":port}],"limits":{"timeout_seconds":5},"budget":{"workspace":root,"limit_tokens":1000,"max_input_tokens":512}})).unwrap();
            let barrier = Arc::new(Barrier::new(2));
            let worker_barrier = barrier.clone();
            let worker = std::thread::spawn(move || {
                INFERENCE_RESERVED.with(|hook| *hook.borrow_mut() = Some(worker_barrier));
                agent_inference(
                    &config,
                    Reply::Decision,
                    "hello",
                    "hello",
                    DataClass::Public,
                    &Arc::new(AtomicBool::new(false)),
                    SystemTime::now() + Duration::from_secs(60),
                    ("task", 1),
                    &config.budget.as_ref().unwrap().workspace,
                    Some(&claim),
                )
            });
            barrier.wait();
            if case == "cancel" {
                store.queue_cancel("task", 1).unwrap();
            } else {
                let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
                db.execute(if case == "expiry" { "UPDATE task_queue SET deadline=0 WHERE task_id='task'" } else { "UPDATE task_queue SET claim_generation=claim_generation+1 WHERE task_id='task'" }, []).unwrap();
            }
            barrier.wait();
            let result = worker.join().unwrap();
            assert!(
                result.is_err() && listener.accept().is_err(),
                "{case}: {result:?}"
            );
            let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
            let pending: i64 = db
                .query_row(
                    "SELECT count(*) FROM inference_budget WHERE pending=1",
                    [],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(pending, 0);
            drop(db);
            drop(store);
            std::fs::remove_dir_all(root).unwrap();
        }
    }
}
