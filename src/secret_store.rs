//! Trusted Core only. Not a boundary against code running as the Core UID.
use std::{
    ffi::CString,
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

#[derive(Debug, PartialEq, Eq)]
pub enum ProvisionError {
    NotPublished,
    PublicationUnknown,
    PublishedDurabilityUnknown,
}

fn rename_error(error: io::Error) -> ProvisionError {
    match error.raw_os_error() {
        Some(libc::EEXIST | libc::ENOSYS | libc::EINVAL | libc::EOPNOTSUPP) => {
            ProvisionError::NotPublished
        }
        _ => ProvisionError::PublicationUnknown,
    }
}

pub struct SecretStore {
    dir: File,
}

impl SecretStore {
    pub fn create(path: &Path) -> io::Result<Self> {
        DirBuilder::new().mode(0o700).create(path)?;
        let store = Self::open(path)?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        File::open(parent)?.sync_all()?;
        Ok(store)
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
    pub fn provision(&self, name: &CredentialRef, value: &[u8]) -> Result<(), ProvisionError> {
        if value.is_empty() || value.len() > MAX_SECRET {
            return Err(ProvisionError::NotPublished);
        }
        // ponytail: stale pending files require owner cleanup after crashes; add recovery when needed.
        let pending_name = format!(".pending-{}", name.0);
        let pending = self.entry(&pending_name);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&pending)
            .map_err(|_| ProvisionError::NotPublished)?;
        let result = (|| {
            file.write_all(value)
                .map_err(|_| ProvisionError::NotPublished)?;
            file.sync_all().map_err(|_| ProvisionError::NotPublished)?;
            #[cfg(test)]
            crash_tests::fault("before_publish");
            let from = CString::new(pending_name).expect("validated reference");
            let to = CString::new(name.0.as_str()).expect("validated reference");
            #[cfg(test)]
            if std::env::var_os("JARVIS_TEST_RENAME_UNSUPPORTED").is_some() {
                return Err(rename_error(io::Error::from_raw_os_error(libc::ENOSYS)));
            }
            #[cfg(test)]
            if std::env::var_os("JARVIS_TEST_RENAME_IO_ERROR").is_some() {
                return Err(rename_error(io::Error::from_raw_os_error(libc::EIO)));
            }
            // Linux renameat2 is atomic and never replaces an existing credential.
            let status = unsafe {
                libc::renameat2(
                    self.dir.as_raw_fd(),
                    from.as_ptr(),
                    self.dir.as_raw_fd(),
                    to.as_ptr(),
                    libc::RENAME_NOREPLACE,
                )
            };
            if status != 0 {
                return Err(rename_error(io::Error::last_os_error()));
            }
            #[cfg(test)]
            if std::env::var_os("JARVIS_TEST_CRASH_AFTER_PUBLISH").is_some() {
                unsafe { libc::_exit(42) };
            }
            #[cfg(test)]
            if std::env::var_os("JARVIS_TEST_SYNC_FAILURE").is_some() {
                return Err(ProvisionError::PublishedDurabilityUnknown);
            }
            self.dir
                .sync_all()
                .map_err(|_| ProvisionError::PublishedDurabilityUnknown)
        })();
        if result == Err(ProvisionError::NotPublished) {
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

#[cfg(test)]
mod crash_tests {
    use super::*;
    use std::process::Command;

    pub(super) fn fault(stage: &str) {
        if std::env::var("JARVIS_TEST_CRASH_STAGE").ok().as_deref() == Some(stage) {
            unsafe { libc::_exit(42) };
        }
    }

    #[test]
    fn publication_faults_fail_closed() {
        let root = std::env::temp_dir().join(format!("jarvis-secret-fault-{}", std::process::id()));
        if let Some(path) = std::env::var_os("JARVIS_TEST_SECRET_PATH") {
            let store = SecretStore::open(Path::new(&path)).unwrap();
            let result = store.provision(
                &CredentialRef::parse("host").unwrap(),
                b"synthetic-fault-value",
            );
            let expected = if std::env::var_os("JARVIS_TEST_SYNC_FAILURE").is_some() {
                ProvisionError::PublishedDurabilityUnknown
            } else if std::env::var_os("JARVIS_TEST_RENAME_IO_ERROR").is_some() {
                ProvisionError::PublicationUnknown
            } else {
                ProvisionError::NotPublished
            };
            assert_eq!(result, Err(expected));
            return;
        }
        for (variable, value, code, published) in [
            ("JARVIS_TEST_CRASH_STAGE", "before_publish", 42, false),
            ("JARVIS_TEST_RENAME_UNSUPPORTED", "1", 0, false),
            ("JARVIS_TEST_RENAME_IO_ERROR", "1", 0, false),
            ("JARVIS_TEST_SYNC_FAILURE", "1", 0, true),
        ] {
            let _ = fs::remove_dir_all(&root);
            SecretStore::create(&root).unwrap();
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "secret_store::crash_tests::publication_faults_fail_closed",
                ])
                .env("JARVIS_TEST_SECRET_PATH", &root)
                .env(variable, value)
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(code));
            let store = SecretStore::open(&root).unwrap();
            let read = store.read(&CredentialRef::parse("host").unwrap());
            assert_eq!(read.is_ok(), published);
            let pending = root.join(".pending-host").exists();
            assert_eq!(
                pending,
                variable == "JARVIS_TEST_CRASH_STAGE" || variable == "JARVIS_TEST_RENAME_IO_ERROR"
            );
            if let Ok(secret) = read {
                assert!(secret.expose() == b"synthetic-fault-value");
            }
            fs::remove_dir_all(&root).unwrap();
        }
    }

    #[test]
    fn crash_after_publication_leaves_readable_credential() {
        let root = std::env::temp_dir().join(format!("jarvis-secret-crash-{}", std::process::id()));
        if let Some(path) = std::env::var_os("JARVIS_TEST_SECRET_PATH") {
            let store = SecretStore::open(Path::new(&path)).unwrap();
            store
                .provision(
                    &CredentialRef::parse("host").unwrap(),
                    b"synthetic-crash-value",
                )
                .unwrap();
            panic!("crash hook did not fire");
        }
        let _ = fs::remove_dir_all(&root);
        SecretStore::create(&root).unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "secret_store::crash_tests::crash_after_publication_leaves_readable_credential",
            ])
            .env("JARVIS_TEST_SECRET_PATH", &root)
            .env("JARVIS_TEST_CRASH_AFTER_PUBLISH", "1")
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(42));
        let store = SecretStore::open(&root).unwrap();
        let value = store.read(&CredentialRef::parse("host").unwrap());
        assert!(
            value.is_ok(),
            "published credential must remain readable after crash"
        );
        assert!(value.unwrap().expose() == b"synthetic-crash-value");
        fs::remove_dir_all(root).unwrap();
    }
}
