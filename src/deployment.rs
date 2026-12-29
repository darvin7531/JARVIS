//! Offline owner operations. Keep authority in Core and never restore a live directory.
use crate::{memory, worker, world};
use jarvis::storage::{SqliteStore, StorageError, SCHEMA_VERSION};
use serde_json::json;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

type Result<T> = std::result::Result<T, &'static str>;
const INVALID: &str = "invalid_arguments";
const PRIVATE: &str = "private_workspace_required";
const STORAGE: &str = "storage_failed";
const MEMORY: &str = "check_memory";
const WORKER: &str = "check_worker_config";
const PENDING: &str = "reconciliation_required";
const BUILD: &str = match option_env!("JARVIS_REVISION") {
    Some(id) => id,
    None => "source",
};

pub(crate) fn workspace(path: &Path) -> Result<PathBuf> {
    let meta = path.symlink_metadata().map_err(|_| PRIVATE)?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err(PRIVATE);
    }
    let root = path.canonicalize().map_err(|_| PRIVATE)?;
    let db = root
        .join("jarvis.sqlite3")
        .symlink_metadata()
        .map_err(|_| STORAGE)?;
    if !db.is_file() || db.uid() != meta.uid() || db.nlink() != 1 {
        return Err(PRIVATE);
    }
    Ok(root)
}

fn new_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = File::options()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|_| PRIVATE)?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| STORAGE)
}

fn defaults(root: &Path, server: bool) -> Result<()> {
    let root = workspace(root)?;
    let config = json!({"store":root.to_str().ok_or(WORKER)?,"owners":[]});
    let policy = if server { "panel-public" } else { "local-only" };
    new_file(&root.join(policy), &[])?;
    memory::prepare(&root, true).map_err(|_| MEMORY)?;
    // Publish the worker configuration last. Partial installs cannot start the service.
    new_file(&root.join("worker.json"), config.to_string().as_bytes())?;
    File::open(root)
        .and_then(|dir| dir.sync_all())
        .map_err(|_| STORAGE)
}

fn inspect(root: &Path) -> Result<SqliteStore> {
    SqliteStore::inspect(root).map_err(|err| match err {
        StorageError::UnsupportedSchema => "check_schema_version",
        StorageError::Busy => "storage_busy",
        _ => STORAGE,
    })
}

fn doctor(root: &Path) -> Result<()> {
    let store = inspect(root)?;
    if store.restore_pending().map_err(|_| STORAGE)? {
        return Err(PENDING);
    }
    let config = root.join("worker.json");
    world::owner_file(&config).map_err(|_| WORKER)?;
    if worker::config(config.as_os_str())?.store != root {
        return Err(WORKER);
    }
    let local = root.join("local-only");
    let policy = match local.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => root.join("panel-public"),
        _ => local,
    };
    world::owner_file(&policy).map_err(|_| "check_local_only")?;
    memory::inspect(root).map_err(|_| MEMORY)?;
    let usage = store.center_usage().map_err(|_| STORAGE)?;
    if usage["tool"]["limit"].is_null() {
        return Err("tool_budget_missing");
    }
    Ok(())
}

pub(crate) fn run(args: Vec<OsString>) -> Result<()> {
    let (command, args) = args.split_first().ok_or(INVALID)?;
    let command = command.to_str().ok_or(INVALID)?;
    // One-shot maintenance process, before any threads or SQLite files are created.
    unsafe { libc::umask(0o077) };
    let status = match (command, args) {
        ("--version", []) => "version",
        ("setup", [path]) | ("setup", [path, _])
            if args.len() == 1 || args[1] == "--panel-public" =>
        {
            let root = Path::new(path);
            let mut store = SqliteStore::create(root).map_err(|_| "new_workspace_required")?;
            store.provision_tool_budget(0).map_err(|_| STORAGE)?;
            drop(store);
            defaults(root, args.len() == 2)?;
            doctor(&workspace(root)?)?;
            "ready"
        }
        ("doctor", [path]) => {
            doctor(&workspace(Path::new(path))?)?;
            "ok"
        }
        ("migrate", [path]) => {
            let root = workspace(Path::new(path))?;
            SqliteStore::open(&root).map_err(|_| "migration_failed")?;
            if root
                .join("memory.sqlite3")
                .try_exists()
                .map_err(|_| MEMORY)?
            {
                memory::prepare(&root, false).map_err(|_| MEMORY)?;
            }
            "migrated"
        }
        ("backup" | "restore", [path, destination]) => {
            let root = workspace(Path::new(path))?;
            let store = inspect(&root)?;
            let restoring = command == "restore";
            if restoring && !store.restore_pending().map_err(|_| STORAGE)? {
                return Err("snapshot_required");
            }
            let dest = Path::new(destination);
            store.backup(dest).map_err(|_| "backup_failed")?;
            if !inspect(dest)?.restore_pending().map_err(|_| STORAGE)? {
                return Err("snapshot_invalid");
            }
            if restoring {
                defaults(dest, false)?;
                PENDING
            } else {
                "core_snapshot"
            }
        }
        _ => return Err(INVALID),
    };
    let result = json!({"status":status,"version":env!("CARGO_PKG_VERSION"),"revision":BUILD,"core_schema":SCHEMA_VERSION});
    writeln!(io::stdout().lock(), "{result}").map_err(|_| "output_failed")
}
