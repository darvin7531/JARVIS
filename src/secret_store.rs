//! Trusted Core only. Not a boundary against code running as the Core UID.
use std::{
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
        io::AsRawFd,
    },
    path::{Path, PathBuf},
};

const MAX_SECRET: usize = 64 * 1024;

/// A non-secret identifier chosen by the owner; never put credential material here.
pub struct CredentialRef(String);

impl CredentialRef {
    pub fn parse(name: &str) -> io::Result<Self> {
        if name.is_empty()
            || name.len() > 64
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid credential reference",
            ));
        }
        Ok(Self(name.to_owned()))
    }
}

/// Intentionally does not implement Debug, Display, Clone or Serialize.
///
/// ```compile_fail
/// fn requires_debug<T: std::fmt::Debug>() {}
/// requires_debug::<jarvis::secret_store::Secret>();
/// ```
/// ```compile_fail
/// fn requires_serialize<T: serde::Serialize>() {}
/// requires_serialize::<jarvis::secret_store::Secret>();
/// ```
pub struct Secret(Vec<u8>);

impl Secret {
    /// Only trusted Core code may use these bytes; never send them to inference or logs.
    pub fn expose(&self) -> &[u8] {
        &self.0
    }
}

pub struct SecretStore {
    dir: File,
}

impl SecretStore {
    pub fn create(path: &Path) -> io::Result<Self> {
        DirBuilder::new().mode(0o700).create(path)?;
        Self::open(path)
    }

    pub fn open(path: &Path) -> io::Result<Self> {
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(path)?;
        let meta = dir.metadata()?;
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unsafe secret store",
            ));
        }
        Ok(Self { dir })
    }

    fn entry(&self, name: &str) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}/{}", self.dir.as_raw_fd(), name))
    }

    /// Creates a new credential; an existing name is never replaced.
    pub fn provision(&self, name: &CredentialRef, value: &[u8]) -> io::Result<()> {
        if value.is_empty() || value.len() > MAX_SECRET {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid secret length",
            ));
        }
        // ponytail: stale pending files require owner cleanup after crashes; add recovery when needed.
        let pending = self.entry(&format!(".pending-{}", name.0));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&pending)?;
        let result = (|| {
            file.write_all(value)?;
            file.sync_all()?;
            fs::hard_link(&pending, self.entry(&name.0))?;
            fs::remove_file(&pending)?;
            self.dir.sync_all()
        })();
        if result.is_err() {
            let _ = fs::remove_file(&pending);
        }
        result
    }

    /// Caller is trusted Core; references do not themselves grant authorization.
    pub fn read(&self, name: &CredentialRef) -> io::Result<Secret> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(self.entry(&name.0))?;
        let meta = file.metadata()?;
        if !meta.is_file()
            || meta.uid() != unsafe { libc::geteuid() }
            || meta.mode() & 0o077 != 0
            || meta.nlink() != 1
            || meta.len() == 0
            || meta.len() > MAX_SECRET as u64
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "unsafe credential file",
            ));
        }
        let mut bytes = Vec::new();
        file.take((MAX_SECRET + 1) as u64).read_to_end(&mut bytes)?;
        if bytes.is_empty() || bytes.len() > MAX_SECRET {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid secret length",
            ));
        }
        Ok(Secret(bytes))
    }
}
