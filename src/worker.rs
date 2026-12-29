use jarvis::storage::SqliteStore;
use serde::Deserialize;
use std::{ffi::OsStr, io::Read, path::PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    pub(crate) store: PathBuf,
    owners: Vec<Entry>,
    #[serde(default)]
    consolidate: Vec<String>,
    reflection_model: Option<PathBuf>,
    #[serde(default)]
    pub(crate) proactive: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    owner: PathBuf,
    config: Option<PathBuf>,
    mock_response: Option<PathBuf>,
}

impl Entry {
    fn prepare(
        &self,
        store: &std::path::Path,
    ) -> Result<crate::agent::WorkerSnapshot, &'static str> {
        match &self.mock_response {
            Some(path) => {
                crate::agent::prepare_mock_owner(self.owner.as_os_str(), path.as_os_str(), store)
            }
            None => crate::agent::worker_owner(self.owner.as_os_str(), store),
        }
    }
}

pub(crate) fn plan(
    root: &std::path::Path,
    task: &str,
) -> Result<crate::agent::WorkerSnapshot, &'static str> {
    let file = root.join("worker.json");
    crate::world::owner_file(&file).map_err(|_| "center_no_plan")?;
    let config = config(file.as_os_str())?;
    if config.store.canonicalize().map_err(|_| "invalid_config")? != root {
        return Err("invalid_config");
    }
    let mut plans = config
        .owners
        .iter()
        .filter_map(|entry| entry.prepare(root).ok())
        .filter(|snapshot| snapshot.task() == task && snapshot.check_expiry().is_ok());
    let plan = plans.next().ok_or("center_no_plan")?;
    if plans.next().is_some() {
        return Err("center_ambiguous");
    }
    Ok(plan)
}

pub(crate) fn config(path: &OsStr) -> Result<Config, &'static str> {
    let mut data = Vec::new();
    crate::open_config(path)
        .map_err(|_| "invalid_config")?
        .take(crate::MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|_| "invalid_config")?;
    if data.len() as u64 > crate::MAX_CONFIG_BYTES {
        return Err("invalid_config");
    }
    let config: Config = serde_json::from_slice(&data).map_err(|_| "invalid_config")?;
    if (config.proactive && (!config.consolidate.is_empty() || config.reflection_model.is_some()))
        || config.consolidate.len() > 32
        || config
            .owners
            .iter()
            .any(|entry| entry.config.is_some() == entry.mock_response.is_some())
    {
        return Err("invalid_config");
    }
    Ok(config)
}

#[cfg(test)]
thread_local! {
    pub(crate) static AFTER_CLAIM: std::cell::RefCell<Option<Box<dyn FnOnce()>>> = const { std::cell::RefCell::new(None) };
}

pub fn run(path: &OsStr, supervised: bool) -> Result<(), &'static str> {
    use std::os::fd::FromRawFd;
    let report = if supervised {
        let fd: i32 = std::env::var("JARVIS_CLAIM_FD")
            .map_err(|_| "worker_failed")?
            .parse()
            .map_err(|_| "worker_failed")?;
        if unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } < 0 {
            return Err("worker_failed");
        }
        Some(unsafe { std::os::unix::net::UnixDatagram::from_raw_fd(fd) })
    } else {
        None
    };
    let config = config(path)?;
    let mut store = SqliteStore::open(&config.store).map_err(|_| "agent_storage")?;
    let mut first_error = None;
    let mut invalid_plan = false;
    let mut prepared = Vec::new();
    let mut expired = Vec::new();
    for (index, entry) in config.owners.into_iter().enumerate() {
        let snapshot = match entry.prepare(&config.store).and_then(|snapshot| {
            if let Err(error) = snapshot.check_expiry() {
                expired.push(snapshot.queue_key());
                return Err(error);
            }
            Ok(snapshot)
        }) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                use std::io::Write;
                let _ = writeln!(
                    std::io::stderr().lock(),
                    "worker entry {index} rejected: {error}"
                );
                invalid_plan |= error != "agent_expired";
                first_error.get_or_insert(error);
                continue;
            }
        };
        prepared.push((entry, snapshot));
    }
    // Only the shared workspace plan can establish that a priority entry expired.
    let shared = config.store.join("worker.json").canonicalize().ok();
    let shared_plan = shared.is_some_and(|p| std::fs::canonicalize(path).ok() == Some(p));
    expired.retain(|key| !prepared.iter().any(|(_, plan)| plan.queue_key() == *key));
    let skip = if shared_plan { expired.as_slice() } else { &[] };
    for (entry, snapshot) in prepared {
        if let Some(claim) = store
            .claim_planned_task(snapshot.task(), skip)
            .map_err(|_| "agent_storage")?
        {
            if let Some(report) = &report {
                let message = serde_json::to_vec(&claim).map_err(|_| "worker_failed")?;
                report.send(&message).map_err(|_| "worker_failed")?;
            }
            drop(store);
            #[cfg(test)]
            AFTER_CLAIM.with(|hook| {
                if let Some(hook) = hook.borrow_mut().take() {
                    hook();
                }
            });
            // The runtime owns the opaque claim; failed/uncertain work is never replayed.
            return if entry.mock_response.is_some() {
                crate::agent::run_mock_observe_with_claim(snapshot, &claim)
            } else if let Some(input) = entry.config {
                crate::agent::run_configured_with_claim(snapshot, input.as_os_str(), &claim)
            } else {
                Err("invalid_config")
            };
        }
    }
    if config.proactive {
        if let Some(error) = first_error {
            // An expired plan for a closed revision must not silence idle rules.
            if invalid_plan || expired.is_empty() {
                return Err(error);
            }
            for (task, revision, _) in &expired {
                let current = store.queue_inspect(task).map_err(|_| error)?;
                let Some((state, Some(r))) = current else {
                    return Err(error);
                };
                if state != "closed" || r != *revision {
                    return Err(error);
                }
            }
            if store
                .queue_status()
                .map_err(|_| error)?
                .iter()
                .any(|(state, _)| matches!(state.as_str(), "queued" | "running"))
            {
                return Err(error);
            }
        }
        let tick = crate::proactive::tick(&config.store, &mut store)
            .map(|_| ())
            .map_err(|e| e.code());
        return first_error.map_or(tick, Err);
    }
    match first_error {
        Some(error) => Err(error),
        None if !config.consolidate.is_empty() => {
            let model = config
                .reflection_model
                .as_deref()
                .map(|path| crate::chat::agent_config(path.as_os_str()))
                .transpose()?;
            if model
                .as_ref()
                .is_some_and(|m| !m.local_only() || !m.budget_is_in(&config.store))
            {
                return Err("invalid_config");
            }
            crate::memory::persona::idle(&config.store, &config.consolidate, &mut store, model)
                .map_err(|_| "worker_failed")
        }
        None => Ok(()),
    }
}
