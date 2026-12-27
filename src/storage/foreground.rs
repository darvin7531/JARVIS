use super::{Connection, SqliteStore, StorageError};
use std::fs::File;
use std::io::{Error, ErrorKind};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

fn voice_file(root: &Path, create: bool) -> Result<Option<File>, StorageError> {
    let failed = |_| StorageError::OperationFailed;
    let dir = File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(root)
        .map_err(failed)?;
    let meta = dir.metadata().map_err(failed)?;
    let owner = unsafe { libc::geteuid() };
    if meta.uid() != owner || meta.mode() & 0o077 != 0 {
        return Err(StorageError::OperationFailed);
    }
    let workspace = Path::new("/proc/self/fd").join(dir.as_raw_fd().to_string());
    let database = workspace.join("jarvis.sqlite3");
    if create && !database.symlink_metadata().map_err(failed)?.is_file() {
        return Err(StorageError::OperationFailed);
    }
    let file = match File::options()
        .read(true)
        .write(create)
        .create(create)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(workspace.join("voice.lock"))
    {
        Ok(file) => file,
        Err(e) if !create && e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(StorageError::OperationFailed),
    };
    let meta = file.metadata().map_err(failed)?;
    if !meta.is_file() || meta.nlink() != 1 || meta.uid() != owner || meta.mode() & 0o077 != 0 {
        return Err(StorageError::OperationFailed);
    }
    Ok(Some(file))
}

// Linux open-file-description locks die with the last fd. GETLK never blocks a new turn.
fn voice_lock(file: &File, command: libc::c_int) -> Result<bool, StorageError> {
    // Zero selects SEEK_SET, the entire file and the required l_pid = 0.
    let mut lock: libc::flock = unsafe { std::mem::zeroed() };
    lock.l_type = libc::F_WRLCK as _;
    if unsafe { libc::fcntl(file.as_raw_fd(), command, &mut lock) } == -1 {
        return Err(match Error::last_os_error().raw_os_error() {
            Some(libc::EAGAIN | libc::EACCES) => StorageError::Busy,
            _ => StorageError::OperationFailed,
        });
    }
    Ok(i32::from(lock.l_type) != libc::F_UNLCK)
}

impl SqliteStore {
    /// Keep the returned file open for the entire voice turn. Never unlink the lock file.
    pub fn voice_foreground(root: &Path) -> Result<File, StorageError> {
        let file = voice_file(root, true)?.ok_or(StorageError::OperationFailed)?;
        voice_lock(&file, libc::F_OFD_SETLK)?;
        Ok(file)
    }
}

pub(super) fn voice_pending(db: &Connection) -> Result<bool, StorageError> {
    let root = Path::new(db.path().ok_or(StorageError::OperationFailed)?)
        .parent()
        .ok_or(StorageError::OperationFailed)?;
    match voice_file(root, false)? {
        Some(file) => voice_lock(&file, libc::F_OFD_GETLK),
        None => Ok(false),
    }
}

pub(super) fn pending(db: &Connection) -> Result<bool, StorageError> {
    if voice_pending(db)? {
        return Ok(true);
    }
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_queue WHERE foreground=1 AND state IN ('queued','running'))",
        [],
        |r| r.get(0),
    )?)
}
