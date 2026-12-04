use jarvis::secret_store::{CredentialRef, SecretStore};
use std::{
    io::Write,
    os::unix::fs::{symlink, MetadataExt, PermissionsExt},
    process::{Command, Stdio},
};

#[test]
fn restart_reader() {
    if let Some(path) = std::env::var_os("JARVIS_SYNTHETIC_STORE") {
        let store = SecretStore::open(std::path::Path::new(&path)).unwrap();
        let secret = store
            .read(&CredentialRef::parse("host_1").unwrap())
            .unwrap();
        assert!(secret.expose() == b"synthetic-only-credential-do-not-log");
    }
}

#[test]
fn owner_can_create_private_secret_store() {
    let root = std::env::temp_dir().join(format!("jarvis-secret-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let output = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["secret", "init", "--store"])
        .arg(&root)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "secret store initialization was rejected"
    );
    assert_eq!(std::fs::metadata(&root).unwrap().mode() & 0o077, 0);

    let synthetic = b"synthetic-only-credential-do-not-log";
    let mut child = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["secret", "provision", "--store"])
        .arg(&root)
        .args(["--ref", "host_1"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all(synthetic).unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    assert!(!output
        .stdout
        .windows(synthetic.len())
        .any(|x| x == synthetic));
    assert!(!output
        .stderr
        .windows(synthetic.len())
        .any(|x| x == synthetic));
    let reference = CredentialRef::parse("host_1").unwrap();
    let store = SecretStore::open(&root).unwrap();
    assert!(store.read(&reference).unwrap().expose() == synthetic);
    assert!(store.provision(&reference, b"other").is_err());
    assert!(store
        .provision(&CredentialRef::parse("empty").unwrap(), b"")
        .is_err());
    assert!(store
        .provision(&CredentialRef::parse("oversized").unwrap(), &vec![1; 65537])
        .is_err());
    if std::env::var_os("GITHUB_ACTIONS").is_some() {
        let identity = Command::new("sudo")
            .args(["-n", "-u", "nobody", "id", "-u"])
            .output()
            .unwrap();
        assert!(identity.status.success());
        let uid = std::str::from_utf8(&identity.stdout).unwrap().trim();
        assert_ne!(uid.parse::<u32>().unwrap(), unsafe { libc::geteuid() });
        let denied = Command::new("sudo")
            .args(["-n", "-u", "nobody", "cat"])
            .arg(root.join("host_1"))
            .output()
            .unwrap();
        assert!(!denied.status.success());
        assert!(denied.stdout.is_empty());
    }
    drop(store);
    let restarted = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "restart_reader", "--nocapture"])
        .env("JARVIS_SYNTHETIC_STORE", &root)
        .output()
        .unwrap();
    assert!(restarted.status.success());
    assert!(!restarted
        .stdout
        .windows(synthetic.len())
        .any(|x| x == synthetic));
    assert!(!restarted
        .stderr
        .windows(synthetic.len())
        .any(|x| x == synthetic));
    assert!(CredentialRef::parse("../host_1").is_err());
    assert!(CredentialRef::parse(".pending-host_1").is_err());
    let bad = CredentialRef::parse("link").unwrap();
    symlink(root.join("host_1"), root.join("link")).unwrap();
    assert!(SecretStore::open(&root).unwrap().read(&bad).is_err());
    std::fs::set_permissions(root.join("host_1"), std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(SecretStore::open(&root).unwrap().read(&reference).is_err());
    std::fs::remove_dir_all(root).unwrap();
}
