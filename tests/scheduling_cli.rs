use jarvis::storage::{SqliteStore, Task};
use std::process::Command;

#[test]
fn offline_scheduling_persists_and_refuses_unsafe_recovery() {
    let root = std::env::temp_dir().join(format!("jarvis-scheduling-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    for id in ["safe", "uncertain"] {
        store.create_task(&Task { id: id.into(), version: 1, title: id.into() }, "created", &[]).unwrap();
        store.enqueue_task(id, &format!("mock/{id}")).unwrap();
    }
    drop(store);
    let run = |args: &[&str]| Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["scheduling", "--workspace"]).arg(&root).args(args).output().unwrap().status.success();
    assert!(!run(&["capacity", "2"]));
    assert!(!run(&["capacity", "0", "--workers-stopped"]));
    assert!(run(&["capacity", "2", "--workers-stopped"]));
    assert!(run(&["policy", "safe", "none", "true", "1", "--workers-stopped"]));
    assert!(!run(&["policy", "safe", "none", "true", "101", "--workers-stopped"]));
    let mut store = SqliteStore::open(&root).unwrap();
    assert_eq!(store.task_capacity().unwrap(), 2);
    assert!(store.claim_task("safe").unwrap());
    assert!(!run(&["policy", "safe", "none", "false", "1", "--workers-stopped"]));
    drop(store);
    assert!(run(&["recover", "safe", "--workers-stopped"]));
    let mut store = SqliteStore::open(&root).unwrap();
    assert!(store.claim_task("safe").unwrap());
    drop(store);
    assert!(!run(&["recover", "safe", "--workers-stopped"]));
    std::fs::remove_dir_all(root).unwrap();
}
