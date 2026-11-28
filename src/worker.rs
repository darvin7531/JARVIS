use jarvis::storage::SqliteStore;
use serde::Deserialize;
use std::{ffi::OsStr, io::Read, path::PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    store: PathBuf,
    owners: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    owner: PathBuf,
    config: PathBuf,
}

pub fn run(path: &OsStr) -> Result<(), &'static str> {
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
    let mut store = SqliteStore::open(&config.store).map_err(|_| "agent_storage")?;
    for entry in config.owners {
        let task = crate::agent::worker_owner(entry.owner.as_os_str(), &config.store)?;
        if let Some(claim) = store
            .claim_task_identity(&task)
            .map_err(|_| "agent_storage")?
        {
            drop(store);
            // The runtime owns the opaque claim; failed/uncertain work is never replayed.
            return crate::agent::run_claimed(
                entry.owner.as_os_str(),
                entry.config.as_os_str(),
                true,
                claim,
            );
        }
    }
    Ok(())
}
