use jarvis::storage::{SqliteStore, Task};
use serde_json::json;
use std::{
    os::unix::process::CommandExt,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

struct Guard(Child);
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

// The interposer pauses the real worker immediately after its claim datagram is
// delivered, before it can enter the runtime. It is built and used only in CI.
#[test]
fn killed_claimed_workers_retry_only_to_limit() {
    let root = std::env::temp_dir().join(format!("daemon-killed-retry-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    store
        .create_task(
            &Task {
                id: "task".into(),
                version: 1,
                title: "test".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    store.enqueue_task("task", "mock/item").unwrap();
    drop(store);
    let source = root.join("pause.c");
    let library = root.join("pause.so");
    std::fs::write(
        &source,
        r#"
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdio.h>
#include <stdlib.h>
#include <sys/socket.h>
#include <unistd.h>
static void stop_after_send(int fd, ssize_t result) {
    const char *claim_fd = getenv("JARVIS_CLAIM_FD");
    const char *dir = getenv("JARVIS_TEST_PAUSE_DIR");
    if (result > 0 && claim_fd && dir && fd == atoi(claim_fd)) {
        char path[4096];
        snprintf(path, sizeof(path), "%s/%ld", dir, (long)getpid());
        FILE *f = fopen(path, "w");
        if (f) { fclose(f); for (;;) pause(); }
    }
}
ssize_t send(int fd, const void *buf, size_t len, int flags) {
    ssize_t (*real_send)(int, const void *, size_t, int) = dlsym(RTLD_NEXT, "send");
    ssize_t result = real_send(fd, buf, len, flags);
    stop_after_send(fd, result);
    return result;
}
ssize_t sendto(int fd, const void *buf, size_t len, int flags, const struct sockaddr *addr, socklen_t addrlen) {
    ssize_t (*real_sendto)(int, const void *, size_t, int, const struct sockaddr *, socklen_t) = dlsym(RTLD_NEXT, "sendto");
    ssize_t result = real_sendto(fd, buf, len, flags, addr, addrlen);
    stop_after_send(fd, result);
    return result;
}
"#,
    )
    .unwrap();
    assert!(Command::new("cc")
        .args(["-shared", "-fPIC", "-o"])
        .arg(&library)
        .arg(&source)
        .arg("-ldl")
        .status()
        .unwrap()
        .success());
    let markers = root.join("markers");
    std::fs::create_dir(&markers).unwrap();
    let owner = root.join("owner.json");
    std::fs::write(&owner, json!({"store":root,"task":"task","revision":1,"approval":"write","read_approval":"read","resource":"mock/item","data_class":"public","permitted_text":"approved","expected":"approved","expires_unix":1,"mode":"write","context":"synthetic"}).to_string()).unwrap();
    let worker = root.join("worker.json");
    std::fs::write(
        &worker,
        json!({"store":root,"owners":[{"owner":owner,"config":root.join("missing.json")}]})
            .to_string(),
    )
    .unwrap();
    let daemon = Guard(
        Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["daemon", "--config"])
            .arg(worker)
            .arg("--socket")
            .arg(root.join("daemon.sock"))
            .env("LD_PRELOAD", &library)
            .env("JARVIS_TEST_PAUSE_DIR", &markers)
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::from(std::fs::File::create(root.join("daemon.stderr")).unwrap()))
            .spawn()
            .unwrap(),
    );
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    for generation in 1..=4 {
        let deadline = Instant::now() + Duration::from_secs(20);
        let marker = loop {
            if let Some(entry) = std::fs::read_dir(&markers).unwrap().next() {
                break entry.unwrap();
            }
            assert!(
                Instant::now() < deadline,
                "worker {generation} did not report its claim; queue={:?}; stderr={:?}",
                db.query_row("SELECT state, claim_generation FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))),
                std::fs::read_to_string(root.join("daemon.stderr"))
            );
            std::thread::sleep(Duration::from_millis(20));
        };
        let pid: i32 = marker.file_name().to_str().unwrap().parse().unwrap();
        let children = std::fs::read_to_string(format!(
            "/proc/{}/task/{}/children",
            daemon.0.id(),
            daemon.0.id()
        ))
        .unwrap();
        assert!(children
            .split_whitespace()
            .any(|child| child == pid.to_string()));
        let evidence: (String, i64, i64, i64, i64, i64) = db.query_row("SELECT state, claim_generation, (SELECT count(*) FROM events WHERE task_id='task' AND event='task_pre_dispatch_retry'), (SELECT count(*) FROM inference_budget), (SELECT count(*) FROM agent_runtime), (SELECT count(*) FROM tool_executions) FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))).unwrap();
        assert_eq!(
            evidence,
            ("running".into(), generation, generation - 1, 0, 0, 0)
        );
        assert_eq!(unsafe { libc::kill(pid, libc::SIGKILL) }, 0);
        std::fs::remove_file(marker.path()).unwrap();
    }
    std::thread::sleep(Duration::from_secs(2));
    let evidence: (String, i64, i64) = db.query_row("SELECT state, claim_generation, (SELECT count(*) FROM events WHERE task_id='task' AND event='task_pre_dispatch_retry') FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!(evidence, ("running".into(), 4, 3));
    assert_eq!(std::fs::read_dir(&markers).unwrap().count(), 0);
    drop(daemon);
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn stale_exited_claim_cannot_recover_a_new_worker_claim() {
    let root = std::env::temp_dir().join(format!("daemon-retry-stale-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    store
        .create_task(
            &Task {
                id: "task".into(),
                version: 1,
                title: "test".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    store.enqueue_task("task", "mock/item").unwrap();
    let old = store.claim_inference_task("task").unwrap().unwrap();
    assert!(store.recover_task("task").unwrap());
    let current = store.claim_inference_task("task").unwrap().unwrap();
    assert!(!store.recover_exited_worker(&old).unwrap());
    assert!(store.recover_exited_worker(&current).unwrap());
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn daemon_retries_exited_predispatch_worker_only_up_to_limit() {
    let root = std::env::temp_dir().join(format!("daemon-retry-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    store
        .create_task(
            &Task {
                id: "task".into(),
                version: 1,
                title: "test".into(),
            },
            "created",
            &[],
        )
        .unwrap();
    store.enqueue_task("task", "mock/item").unwrap();
    drop(store);
    let owner = root.join("owner.json");
    std::fs::write(&owner, json!({"store":root,"task":"task","revision":1,"approval":"write","read_approval":"read","resource":"mock/item","data_class":"public","permitted_text":"approved","expected":"approved","expires_unix":1,"mode":"write","context":"synthetic"}).to_string()).unwrap();
    let worker = root.join("worker.json");
    std::fs::write(
        &worker,
        json!({"store":root,"owners":[{"owner":owner,"config":root.join("missing.json")}]})
            .to_string(),
    )
    .unwrap();
    let socket = root.join("daemon.sock");
    let _daemon = Guard(
        Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["daemon", "--config"])
            .arg(worker)
            .arg("--socket")
            .arg(socket)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let evidence: (i64, i64, i64, i64) = db.query_row("SELECT claim_generation, (SELECT count(*) FROM events WHERE task_id='task' AND event='task_pre_dispatch_retry'), (SELECT count(*) FROM inference_budget), (SELECT count(*) FROM agent_runtime) FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
        if evidence == (4, 3, 0, 0) {
            break;
        }
        assert!(Instant::now() < deadline, "retry evidence: {evidence:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_secs(2));
    let evidence: (String, i64, i64) = db.query_row("SELECT state, claim_generation, (SELECT count(*) FROM events WHERE task_id='task' AND event='task_pre_dispatch_retry') FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!(evidence, ("running".into(), 4, 3));
    drop(_daemon);
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}
