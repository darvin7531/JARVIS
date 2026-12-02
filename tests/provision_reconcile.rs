use jarvis::storage::SqliteStore;
use rusqlite::Connection;
use std::{fs, process::Command};

#[test]
fn provision_and_reconcile_survive_restart_without_refund_or_replay() {
    let root = std::env::temp_dir().join(format!("jarvis-provision-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(args)
            .output()
            .unwrap()
    };
    let path = root.to_str().unwrap();
    assert!(run(&[
        "workspace",
        "create",
        "--workspace",
        path,
        "--tool-limit",
        "5"
    ])
    .status
    .success());
    assert!(!run(&[
        "workspace",
        "create",
        "--workspace",
        path,
        "--tool-limit",
        "5"
    ])
    .status
    .success());
    let mut store = SqliteStore::open(&root).unwrap();
    let id = store.reserve_tokens(100, 30).unwrap().unwrap();
    drop(store);
    let mut reopened = SqliteStore::open(&root).unwrap();
    assert!(reopened.reserve_tokens(100, 1).unwrap().is_none());
    drop(reopened);
    let inspect = run(&["budget", "inspect", "--workspace", path]);
    assert!(inspect.status.success());
    let text = String::from_utf8(inspect.stdout).unwrap();
    assert!(text.contains(&format!("\"id\":{id}")) && text.contains("\"tokens\":30"));
    let id = id.to_string();
    let reconcile = |charge: &str, evidence: &str| {
        run(&[
            "budget",
            "reconcile",
            "--workspace",
            path,
            "--id",
            &id,
            "--expected",
            "30",
            "--charge",
            charge,
            "--evidence",
            evidence,
            "--workers-stopped",
        ])
    };
    assert!(!reconcile("29", "record").status.success());
    assert!(!reconcile("40", "").status.success());
    assert!(reconcile("40", "record").status.success());
    assert!(!reconcile("40", "record").status.success());
    let db = Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let state: (i64, i64, i64, i64) = db.query_row("SELECT (SELECT tokens FROM inference_budget WHERE id=?1), (SELECT pending FROM inference_budget WHERE id=?1), (SELECT count(*) FROM budget_audit WHERE json_valid(kind) AND json_extract(kind, '$.type')='inference_reconciliation'), (SELECT used FROM tool_budget)", [&id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
    assert_eq!(state, (40, 0, 1, 0));
    drop(db);
    let mut store = SqliteStore::open(&root).unwrap();
    assert!(store.reserve_tokens(100, 61).unwrap().is_none());
    let snapshot = root.join("snapshot");
    store.backup(&snapshot).unwrap();
    drop(store);
    let snapshot_path = snapshot.to_str().unwrap();
    let restore = || {
        run(&[
            "budget",
            "reconcile-restore",
            "--workspace",
            snapshot_path,
            "--id",
            "-1",
            "--expected",
            "0",
            "--charge",
            "10",
            "--omitted-tool-calls",
            "2",
            "--evidence",
            "record",
            "--workers-stopped",
        ])
    };
    assert!(restore().status.success());
    assert!(!restore().status.success());
    let db = Connection::open(snapshot.join("jarvis.sqlite3")).unwrap();
    let used: i64 = db
        .query_row("SELECT used FROM tool_budget", [], |r| r.get(0))
        .unwrap();
    assert_eq!(used, 2);
    drop(db);
    fs::remove_dir_all(root).unwrap();
}
