use jarvis::storage::SqliteStore;
use serde::Deserialize;
use std::{ffi::OsStr, io::Read, path::PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Config {
    pub(crate) store: PathBuf,
    owners: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    owner: PathBuf,
    config: Option<PathBuf>,
    mock_response: Option<PathBuf>,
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
    if config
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
    for entry in config.owners {
        let snapshot = match &entry.mock_response {
            Some(path) => Some(crate::agent::prepare_mock_owner(
                entry.owner.as_os_str(),
                path.as_os_str(),
                &config.store,
            )?),
            None => None,
        };
        let task = if let Some(snapshot) = &snapshot {
            snapshot.task().to_owned()
        } else {
            crate::agent::worker_owner(entry.owner.as_os_str(), &config.store, false)?
        };
        if let Some(claim) = store
            .claim_inference_task(&task)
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
            return if let Some(snapshot) = snapshot {
                crate::agent::run_mock_observe_with_claim(snapshot, &claim)
            } else if let Some(input) = entry.config {
                crate::agent::run_configured_with_claim(
                    entry.owner.as_os_str(),
                    input.as_os_str(),
                    &claim,
                )
            } else {
                Err("invalid_config")
            };
        }
    }
    Ok(())
}
