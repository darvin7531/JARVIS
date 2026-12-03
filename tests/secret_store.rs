use std::process::Command;

#[test]
fn owner_can_create_private_secret_store() {
    let root = std::env::temp_dir().join(format!("jarvis-secret-test-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let output = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["secret", "init", "--store"])
        .arg(&root)
        .output()
        .unwrap();
    assert!(output.status.success(), "secret store initialization was rejected");
    assert!(root.is_dir());
    std::fs::remove_dir_all(root).unwrap();
}
