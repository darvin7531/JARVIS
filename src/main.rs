mod agent;
mod center;
mod chat;
mod daemon;
mod deployment;
mod diagnostics;
mod memory;
mod nodes;
mod panel;
mod privacy;
mod proactive;
#[allow(dead_code)]
mod provider;
mod screen;
mod verification;
mod voice;
mod worker;
mod workflow;
mod world;

use jarvis::{Event, Lifecycle};
use serde::Deserialize;
use signal_hook::{
    consts::signal::{SIGINT, SIGTERM},
    iterator::Signals,
};
use std::{
    env,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::OpenOptionsExt,
    process::ExitCode,
    sync::mpsc,
    time::Duration,
};

const MAX_CONFIG_BYTES: u64 = 64 * 1024;

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Config {}

#[derive(Debug)]
enum Error {
    InvalidArguments,
    InvalidConfig,
    MissingApiKey,
    CapabilityUnavailable,
    DataNotAllowed,
    SignalSetupFailed,
    OutputFailed,
    Chat(&'static str),
}

impl Error {
    fn code(&self) -> &'static str {
        match self {
            Self::InvalidArguments => "invalid_arguments",
            Self::InvalidConfig => "invalid_config",
            Self::MissingApiKey => "missing_api_key",
            Self::CapabilityUnavailable => "capability_unavailable",
            Self::DataNotAllowed => "data_not_allowed",
            Self::SignalSetupFailed => "signal_setup_failed",
            Self::OutputFailed => "output_failed",
            Self::Chat(code) => code,
        }
    }
}

fn open_config(path: impl AsRef<std::path::Path>) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    Ok(file)
}

fn run() -> Result<(), Error> {
    let mut args = env::args_os().skip(1).peekable();
    if args.peek().is_some_and(|arg| arg == "--formula-worker") {
        memory::formula::worker();
    }
    if args.peek().is_some_and(|arg| arg == "panel-api") {
        std::process::exit(panel::run(args.skip(1).collect()));
    }
    if let Some("setup" | "doctor" | "backup" | "restore" | "migrate" | "--version") =
        args.peek().and_then(|arg| arg.to_str())
    {
        return deployment::run(args.collect()).map_err(Error::Chat);
    }
    if args.peek().is_some_and(|arg| arg == "center") {
        return center::run(args.skip(1).collect()).map_err(Error::Chat);
    }
    if args.peek().is_some_and(|arg| arg == "screen") {
        return screen::run(args.skip(1).collect()).map_err(Error::Chat);
    }
    if args.peek().is_some_and(|arg| arg == "voice") {
        return voice::run(args.skip(1).collect()).map_err(Error::Chat);
    }
    if args.peek().is_some_and(|arg| arg == "nodes") {
        return nodes::run(args.skip(1).collect()).map_err(Error::Chat);
    }
    if args.peek().is_some_and(|arg| arg == "diagnose") {
        return diagnostics::run(args.skip(1).collect());
    }
    if args.peek().is_some_and(|arg| arg == "memory") {
        return memory::run(args.skip(1));
    }
    if args.peek().is_some_and(|arg| arg == "secret") {
        use jarvis::secret_store::{CredentialRef, ProvisionError, SecretStore};
        args.next();
        let command = args.next().ok_or(Error::InvalidArguments)?;
        if args.next().is_none_or(|a| a != "--store") {
            return Err(Error::InvalidArguments);
        }
        let path = args.next().ok_or(Error::InvalidArguments)?;
        if command == "init" && args.next().is_none() {
            SecretStore::create(std::path::Path::new(&path))
                .map_err(|_| Error::Chat("secret_store_failed"))?;
            return Ok(());
        }
        if command != "provision" || args.next().is_none_or(|a| a != "--ref") {
            return Err(Error::InvalidArguments);
        }
        let name = args
            .next()
            .and_then(|a| a.into_string().ok())
            .ok_or(Error::InvalidArguments)?;
        if args.next().is_some() || unsafe { libc::isatty(0) } == 1 {
            return Err(Error::InvalidArguments);
        }
        let name = CredentialRef::parse(&name).map_err(|_| Error::InvalidArguments)?;
        let store = SecretStore::open(std::path::Path::new(&path))
            .map_err(|_| Error::Chat("secret_store_failed"))?;
        let mut bytes = Vec::new();
        io::stdin()
            .take(65537)
            .read_to_end(&mut bytes)
            .map_err(|_| Error::Chat("secret_store_failed"))?;
        store
            .provision(&name, &bytes)
            .map_err(|error| match error {
                ProvisionError::NotPublished => Error::Chat("secret_not_published"),
                ProvisionError::PublicationUnknown => Error::Chat("secret_publication_unknown"),
                ProvisionError::PublishedDurabilityUnknown => {
                    Error::Chat("secret_durability_unknown")
                }
            })?;
        return Ok(());
    }
    if args.peek().is_some_and(|arg| arg == "tools") {
        args.next();
        if args.next().is_none_or(|a| a != "discover")
            || args.next().is_none_or(|a| a != "--offset")
        {
            return Err(Error::InvalidArguments);
        }
        let offset = args
            .next()
            .and_then(|a| a.to_str()?.parse::<usize>().ok())
            .ok_or(Error::InvalidArguments)?;
        if args.next().is_none_or(|a| a != "--limit") {
            return Err(Error::InvalidArguments);
        }
        let limit = args
            .next()
            .and_then(|a| a.to_str()?.parse::<usize>().ok())
            .filter(|n| (1..=100).contains(n))
            .ok_or(Error::InvalidArguments)?;
        if args.next().is_some() {
            return Err(Error::InvalidArguments);
        }
        let catalog = jarvis::tool_policy::tool_catalog();
        let tools: Vec<_> = catalog.iter().skip(offset).take(limit).collect();
        let end = offset.saturating_add(tools.len());
        let next = (end < catalog.len()).then_some(end);
        writeln!(
            io::stdout(),
            "{}",
            serde_json::json!({"tools":tools,"next_offset":next})
        )
        .map_err(|_| Error::OutputFailed)?;
        return Ok(());
    }
    if args.peek().is_some_and(|arg| arg == "workspace") {
        args.next();
        if args.next().is_none_or(|a| a != "create")
            || args.next().is_none_or(|a| a != "--workspace")
        {
            return Err(Error::InvalidArguments);
        }
        let workspace = args.next().ok_or(Error::InvalidArguments)?;
        if args.next().is_none_or(|a| a != "--tool-limit") {
            return Err(Error::InvalidArguments);
        }
        let limit = args
            .next()
            .and_then(|a| a.to_str()?.parse::<i64>().ok())
            .filter(|v| *v >= 0)
            .ok_or(Error::InvalidArguments)?;
        if args.next().is_some() {
            return Err(Error::InvalidArguments);
        }
        let mut store = jarvis::storage::SqliteStore::create(std::path::Path::new(&workspace))
            .map_err(|_| Error::Chat("storage_failed"))?;
        store
            .provision_tool_budget(limit as u64)
            .map_err(|_| Error::Chat("storage_failed"))?;
        return Ok(());
    }
    if args.peek().is_some_and(|arg| arg == "scheduling") {
        args.next();
        if args.next().is_none_or(|a| a != "--workspace") {
            return Err(Error::InvalidArguments);
        }
        let workspace = args.next().ok_or(Error::InvalidArguments)?;
        let mode = args.next().ok_or(Error::InvalidArguments)?;
        let remaining: Vec<_> = args.collect();
        if remaining.last().is_none_or(|a| a != "--workers-stopped") {
            return Err(Error::InvalidArguments);
        }
        let values = &remaining[..remaining.len() - 1];
        let mut store = jarvis::storage::SqliteStore::open(std::path::Path::new(&workspace))
            .map_err(|_| Error::Chat("storage_failed"))?;
        let parse = |v: &std::ffi::OsString| v.to_str().and_then(|s| s.parse::<i64>().ok());
        match (mode.to_str(), values) {
            (Some("capacity"), [capacity]) => store
                .set_task_capacity(parse(capacity).ok_or(Error::InvalidArguments)?)
                .map_err(|_| Error::Chat("scheduling_denied"))?,
            (Some("policy"), [task, deadline, foreground, retries]) => {
                let deadline = if deadline == "none" {
                    None
                } else {
                    Some(parse(deadline).ok_or(Error::InvalidArguments)?)
                };
                let foreground = match foreground.to_str() {
                    Some("true") => true,
                    Some("false") => false,
                    _ => return Err(Error::InvalidArguments),
                };
                store
                    .set_task_policy(
                        task.to_str().ok_or(Error::InvalidArguments)?,
                        deadline,
                        foreground,
                        parse(retries).ok_or(Error::InvalidArguments)?,
                    )
                    .map_err(|_| Error::Chat("scheduling_denied"))?;
            }
            (Some("recover"), [task]) => {
                if !store
                    .recover_task(task.to_str().ok_or(Error::InvalidArguments)?)
                    .map_err(|_| Error::Chat("scheduling_denied"))?
                {
                    return Err(Error::Chat("scheduling_denied"));
                }
            }
            _ => return Err(Error::InvalidArguments),
        }
        return Ok(());
    }
    if args.peek().is_some_and(|arg| arg == "budget") {
        args.next();
        let mode = args.next().ok_or(Error::InvalidArguments)?;
        if mode == "inspect" || mode == "reconcile" || mode == "reconcile-restore" {
            if args.next().is_none_or(|a| a != "--workspace") {
                return Err(Error::InvalidArguments);
            }
            let workspace = args.next().ok_or(Error::InvalidArguments)?;
            if mode == "inspect" {
                if args.next().is_some() {
                    return Err(Error::InvalidArguments);
                }
                let store = jarvis::storage::SqliteStore::open(std::path::Path::new(&workspace))
                    .map_err(|_| Error::Chat("storage_failed"))?;
                let pending = store
                    .pending_inference()
                    .map_err(|_| Error::Chat("storage_failed"))?;
                writeln!(
                    io::stdout(),
                    "{}",
                    serde_json::to_string(&pending).map_err(|_| Error::OutputFailed)?
                )
                .map_err(|_| Error::OutputFailed)?;
                return Ok(());
            }
            if args.next().is_none_or(|a| a != "--id") {
                return Err(Error::InvalidArguments);
            }
            let id = args
                .next()
                .and_then(|a| a.to_str()?.parse::<i64>().ok())
                .ok_or(Error::InvalidArguments)?;
            if args.next().is_none_or(|a| a != "--expected") {
                return Err(Error::InvalidArguments);
            }
            let expected = args
                .next()
                .and_then(|a| a.to_str()?.parse::<u64>().ok())
                .ok_or(Error::InvalidArguments)?;
            if args.next().is_none_or(|a| a != "--charge") {
                return Err(Error::InvalidArguments);
            }
            let charge = args
                .next()
                .and_then(|a| a.to_str()?.parse::<u64>().ok())
                .ok_or(Error::InvalidArguments)?;
            let omitted_tool_calls = if mode == "reconcile-restore" {
                if args.next().is_none_or(|a| a != "--omitted-tool-calls") {
                    return Err(Error::InvalidArguments);
                }
                args.next()
                    .and_then(|a| a.to_str()?.parse::<u64>().ok())
                    .ok_or(Error::InvalidArguments)?
            } else {
                0
            };
            if args.next().is_none_or(|a| a != "--evidence") {
                return Err(Error::InvalidArguments);
            }
            let evidence = args.next().ok_or(Error::InvalidArguments)?;
            if args.next().is_none_or(|a| a != "--workers-stopped") || args.next().is_some() {
                return Err(Error::InvalidArguments);
            }
            let mut store = jarvis::storage::SqliteStore::open(std::path::Path::new(&workspace))
                .map_err(|_| Error::Chat("storage_failed"))?;
            let evidence = evidence.to_str().ok_or(Error::InvalidArguments)?;
            if mode == "reconcile-restore" {
                if id != -1 {
                    return Err(Error::InvalidArguments);
                }
                store.reconcile_restore_marker(expected, charge, omitted_tool_calls, evidence)
            } else {
                store.reconcile_inference(id, expected, charge, evidence)
            }
            .map_err(|_| Error::Chat("reconciliation_failed"))?;
            return Ok(());
        }
        if mode != "update" || args.next().is_none_or(|a| a != "--workspace") {
            return Err(Error::InvalidArguments);
        }
        let workspace = args.next().ok_or(Error::InvalidArguments)?;
        if args.next().is_none_or(|a| a != "--kind") {
            return Err(Error::InvalidArguments);
        }
        let kind = args.next().ok_or(Error::InvalidArguments)?;
        if args.next().is_none_or(|a| a != "--expected") {
            return Err(Error::InvalidArguments);
        }
        let expected = args
            .next()
            .and_then(|a| a.to_str()?.parse::<u64>().ok())
            .ok_or(Error::InvalidArguments)?;
        if args.next().is_none_or(|a| a != "--new") {
            return Err(Error::InvalidArguments);
        }
        let new = args
            .next()
            .and_then(|a| a.to_str()?.parse::<u64>().ok())
            .ok_or(Error::InvalidArguments)?;
        if args.next().is_none_or(|a| a != "--workers-stopped") || args.next().is_some() {
            return Err(Error::InvalidArguments);
        }
        let mut store = jarvis::storage::SqliteStore::open(std::path::Path::new(&workspace))
            .map_err(|_| Error::Chat("storage_failed"))?;
        store
            .update_budget(kind.to_str().ok_or(Error::InvalidArguments)?, expected, new)
            .map_err(|_| Error::Chat("budget_update_failed"))?;
        return Ok(());
    }
    if args
        .peek()
        .is_some_and(|arg| arg == "daemon" || arg == "client")
    {
        return daemon::run(args.collect()).map_err(Error::Chat);
    }
    if args.peek().is_some_and(|arg| arg == "worker") {
        args.next();
        if args.next().is_none_or(|a| a != "--once") || args.next().is_none_or(|a| a != "--config")
        {
            return Err(Error::InvalidArguments);
        }
        let path = args.next().ok_or(Error::InvalidArguments)?;
        let supervised = match args.next() {
            None => false,
            Some(arg) if arg == "--supervised" && args.next().is_none() => true,
            _ => return Err(Error::InvalidArguments),
        };
        return worker::run(&path, supervised).map_err(Error::Chat);
    }
    if args.peek().is_some_and(|arg| arg == "agent") {
        args.next();
        let mode = args.next().ok_or(Error::InvalidArguments)?;
        if mode == "authorize-resume" {
            if args.next().is_none_or(|arg| arg != "--owner") {
                return Err(Error::InvalidArguments);
            }
            let owner = args.next().ok_or(Error::InvalidArguments)?;
            if args
                .next()
                .is_none_or(|arg| arg != "--mock-response" && arg != "--config")
            {
                return Err(Error::InvalidArguments);
            }
            let script = args.next().ok_or(Error::InvalidArguments)?;
            if args.next().is_some() {
                return Err(Error::InvalidArguments);
            }
            return agent::authorize_resume(&owner, &script).map_err(Error::Chat);
        }
        if mode == "proposal" {
            if args.next().is_none_or(|arg| arg != "--socket") {
                return Err(Error::InvalidArguments);
            }
            let socket = args.next().ok_or(Error::InvalidArguments)?;
            if args.next().is_none_or(|arg| arg != "--id") {
                return Err(Error::InvalidArguments);
            }
            let id = args.next().ok_or(Error::InvalidArguments)?;
            if args.next().is_some() {
                return Err(Error::InvalidArguments);
            }
            return agent::decide_proposal(&socket, id.to_str().ok_or(Error::InvalidArguments)?)
                .map_err(Error::Chat);
        }
        if mode == "reconcile" {
            if args.next().is_none_or(|arg| arg != "--input") {
                return Err(Error::InvalidArguments);
            }
            let input = args.next().ok_or(Error::InvalidArguments)?;
            if args.next().is_some() {
                return Err(Error::InvalidArguments);
            }
            return agent::recover(&input).map_err(Error::Chat);
        }
        if mode == "revoke-grant" {
            if args.next().is_none_or(|arg| arg != "--input") {
                return Err(Error::InvalidArguments);
            }
            let input = args.next().ok_or(Error::InvalidArguments)?;
            if args.next().is_some() {
                return Err(Error::InvalidArguments);
            }
            return agent::revoke_grant(&input).map_err(Error::Chat);
        }
        if mode == "grant" {
            if args.next().is_none_or(|arg| arg != "--input") {
                return Err(Error::InvalidArguments);
            }
            let input = args.next().ok_or(Error::InvalidArguments)?;
            if args.next().is_some() {
                return Err(Error::InvalidArguments);
            }
            return agent::grant(&input).map_err(Error::Chat);
        }
        if mode == "approve" {
            if args.next().is_none_or(|arg| arg != "--input") {
                return Err(Error::InvalidArguments);
            }
            let input = args.next().ok_or(Error::InvalidArguments)?;
            if args.next().is_some() {
                return Err(Error::InvalidArguments);
            }
            return agent::approve(&input).map_err(Error::Chat);
        }
        if mode == "--owner" {
            let owner = args.next().ok_or(Error::InvalidArguments)?;
            let source = args.next().ok_or(Error::InvalidArguments)?;
            let input = args.next().ok_or(Error::InvalidArguments)?;
            if args.next().is_some() {
                return Err(Error::InvalidArguments);
            }
            return if source == "--mock-response" {
                agent::run_owner(&owner, &input)
            } else if source == "--config" {
                agent::run_configured(&owner, &input)
            } else {
                Err("invalid_arguments")
            }
            .map_err(Error::Chat);
        }
        return Err(Error::InvalidArguments);
    }
    if args.peek().is_some_and(|arg| arg == "bench") {
        return chat::bench::run(args.skip(1).collect()).map_err(Error::Chat);
    }
    if args.peek().is_some_and(|arg| arg == "side") {
        return agent::side::run(args.skip(1).collect()).map_err(Error::Chat);
    }
    if args.peek().is_some_and(|arg| arg == "proactive") {
        return proactive::run(args.skip(1).collect());
    }
    if args.peek().is_some_and(|arg| arg == "world") {
        return world::run(args.skip(1).collect());
    }
    if args.peek().is_some_and(|arg| arg == "workflow") {
        return workflow::run(args.skip(1).collect()).map_err(Error::Chat);
    }
    if args.peek().is_some_and(|arg| arg == "context") {
        return chat::context::inspect(args.skip(1).collect()).map_err(Error::Chat);
    }
    if args.peek().is_some_and(|arg| arg == "privacy") {
        return privacy::run(args.skip(1).collect()).map_err(Error::Chat);
    }
    if args.peek().is_some_and(|arg| arg == "models") {
        return chat::inventory::run(args.skip(1).collect()).map_err(Error::Chat);
    }
    if args.peek().is_some_and(|arg| arg == "chat") {
        args.next();
        let backend = args.next().ok_or(Error::InvalidArguments)?;
        if backend == "--config" {
            return chat::run(args).map_err(Error::Chat);
        }
        if backend == "--openai" {
            if args.next().is_none_or(|arg| arg != "--model")
                || args.next().is_none()
                || args.next().is_none()
                || args.next().is_some()
            {
                return Err(Error::InvalidArguments);
            }
            if !env::var("OPENAI_API_KEY").is_ok_and(|key| !key.trim().is_empty()) {
                return Err(Error::MissingApiKey);
            }
            return Err(Error::InvalidArguments);
        }
        if backend != "--mock" {
            return Err(Error::InvalidArguments);
        }
        use jarvis::inference::{route, Capability, DataClass, ModelProfile, RouteError, Tier};
        let mut capability = Capability::Text;
        let mut data = DataClass::Public;
        let mut seen_capability = false;
        let mut seen_data = false;
        let mut prompt = args.next().ok_or(Error::InvalidArguments)?;
        while prompt == "--require" || prompt == "--data" {
            let value = args.next().ok_or(Error::InvalidArguments)?;
            if prompt == "--require" {
                if seen_capability {
                    return Err(Error::InvalidArguments);
                }
                seen_capability = true;
                capability = match value.to_str() {
                    Some("text") => Capability::Text,
                    Some("vision") => Capability::Vision,
                    Some("tools") => Capability::Tools,
                    _ => return Err(Error::InvalidArguments),
                };
            } else {
                if seen_data {
                    return Err(Error::InvalidArguments);
                }
                seen_data = true;
                data = value
                    .to_str()
                    .and_then(DataClass::parse)
                    .ok_or(Error::InvalidArguments)?;
            }
            prompt = args.next().ok_or(Error::InvalidArguments)?;
        }
        let models = [ModelProfile {
            name: "mock",
            tier: Tier::T1,
            capabilities: &[Capability::Text],
            allowed_data: &[DataClass::Public],
        }];
        route(&models, Tier::T1, None, capability, data).map_err(|err| match err {
            RouteError::CapabilityUnavailable => Error::CapabilityUnavailable,
            RouteError::DataNotAllowed => Error::DataNotAllowed,
            RouteError::ModelUnavailable => Error::InvalidArguments,
        })?;
        if args.next().is_some() {
            return Err(Error::InvalidArguments);
        }
        println!("{}", prompt.to_string_lossy());
        return Ok(());
    }
    let _config: Config = match args.next() {
        None => Config::default(),
        Some(flag) if flag == "--config" => {
            let path = args.next().ok_or(Error::InvalidArguments)?;
            if args.next().is_some() {
                return Err(Error::InvalidArguments);
            }
            let mut data = Vec::new();
            open_config(path)
                .map_err(|_| Error::InvalidConfig)?
                .take(MAX_CONFIG_BYTES + 1)
                .read_to_end(&mut data)
                .map_err(|_| Error::InvalidConfig)?;
            if data.len() as u64 > MAX_CONFIG_BYTES {
                return Err(Error::InvalidConfig);
            }
            serde_json::from_slice(&data).map_err(|_| Error::InvalidConfig)?
        }
        Some(_) => return Err(Error::InvalidArguments),
    };
    let mut signals = Signals::new([SIGINT, SIGTERM]).map_err(|_| Error::SignalSetupFailed)?;
    let (sender, receiver) = mpsc::channel();
    let signal_sender = sender.clone();
    std::thread::spawn(move || {
        if signals.forever().next().is_some() {
            let _ = signal_sender.send(());
        }
    });
    std::thread::spawn(move || {
        let stdin = io::stdin();
        for byte in stdin.lock().bytes() {
            match byte {
                Ok(b'\n') => {
                    let _ = sender.send(());
                    break;
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    });
    let (stop_sender, stop_receiver) = mpsc::channel();
    let (done_sender, done_receiver) = mpsc::channel();
    std::thread::spawn(move || {
        let result = (|| -> io::Result<()> {
            writeln!(
                io::stdout(),
                "{}",
                serde_json::to_string(&Event {
                    event: Lifecycle::Started
                })?
            )?;
            let _ = stop_receiver.recv();
            writeln!(
                io::stdout(),
                "{}",
                serde_json::to_string(&Event {
                    event: Lifecycle::Stopped
                })?
            )
        })();
        let _ = done_sender.send(result);
    });
    let _ = receiver.recv();
    let _ = stop_sender.send(());
    // ponytail: blocked stdout may lose lifecycle events; use cancellable I/O if delivery is required.
    match done_receiver.recv_timeout(Duration::from_millis(100)) {
        Ok(Ok(())) | Err(mpsc::RecvTimeoutError::Timeout) => Ok(()),
        Ok(Err(_)) | Err(mpsc::RecvTimeoutError::Disconnected) => Err(Error::OutputFailed),
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            let _ = writeln!(io::stderr().lock(), "{{\"error\":\"{}\"}}", error.code());
            ExitCode::FAILURE
        }
    }
}
