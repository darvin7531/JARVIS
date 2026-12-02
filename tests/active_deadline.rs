use jarvis::storage::{SqliteStore, Task};
use serde_json::json;
use std::{
    io::Read,
    net::TcpListener,
    process::{Child, Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

struct Guard(Child);
fn diagnostic(root: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(root.join("diagnostic.log"))
        .unwrap_or_default()
        .lines()
        .filter_map(|line| serde_json::from_str::<serde_json::Value>(line).ok())
        .filter_map(|value| value.get("error")?.as_str().map(str::to_owned))
        .filter(|value| {
            value.len() <= 64 && value.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
        })
        .collect()
}
impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn running_worker_stops_on_expiry_or_cancellation() {
    for cancel in [false, true] {
        let root =
            std::env::temp_dir().join(format!("active-deadline-{}-{cancel}", std::process::id()));
        let mut store = SqliteStore::create(&root).unwrap();
        store
            .create_task(
                &Task {
                    id: "task".into(),
                    version: 1,
                    title: "task".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        store.initialize_tool_budget(4).unwrap();
        store.enqueue_task("task", "mock/task").unwrap();
        drop(store);
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let expires = (SystemTime::now() + Duration::from_secs(300))
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let owner = root.join("owner.json");
        std::fs::write(&owner, json!({"store":root,"task":"task","revision":1,"approval":"write","read_approval":"read","resource":"mock/task","data_class":"public","permitted_text":"approved","expected":"approved","expires_unix":expires,"mode":"write","context":"synthetic objective"}).to_string()).unwrap();
        let config = root.join("model.json");
        std::fs::write(&config, json!({"models":[{"name":"model","tier":"t1","capabilities":["text"],"allowed_data":["public"],"trusted_no_truncation":true,"port":port}],"limits":{"max_tokens":100,"timeout_seconds":120},"budget":{"workspace":root,"limit_tokens":4096,"max_input_tokens":2048}}).to_string()).unwrap();
        let worker = root.join("worker.json");
        std::fs::write(
            &worker,
            json!({"store":root,"owners":[{"owner":owner,"config":config}]}).to_string(),
        )
        .unwrap();
        let socket = root.join("daemon.sock");
        let mut daemon = Guard(
            Command::new(env!("CARGO_BIN_EXE_jarvis"))
                .args(["daemon", "--config"])
                .arg(&worker)
                .arg("--socket")
                .arg(&socket)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(std::fs::File::create(root.join("diagnostic.log")).unwrap())
                .spawn()
                .unwrap(),
        );
        listener.set_nonblocking(true).unwrap();
        let until = Instant::now() + Duration::from_secs(25);
        let mut stream = loop {
            match listener.accept() {
                Ok((s, _)) => break s,
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(20))
                }
                Err(e) => panic!("provider not reached: {e}; errors={:?}", diagnostic(&root)),
            }
        };
        stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut request = Vec::new();
        let mut buf = [0; 4096];
        loop {
            let n = stream.read(&mut buf).unwrap();
            assert!(n > 0);
            request.extend_from_slice(&buf[..n]);
            if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                let headers = String::from_utf8_lossy(&request[..end]);
                let len: usize = headers
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse().unwrap())
                    })
                    .unwrap();
                if request.len() >= end + 4 + len {
                    break;
                }
            }
        }
        if cancel {
            SqliteStore::open(&root)
                .unwrap()
                .queue_cancel("task", 1)
                .unwrap();
        } else {
            let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
            db.execute("UPDATE task_queue SET deadline=CAST(strftime('%s','now') AS INTEGER)+1 WHERE task_id='task'", []).unwrap();
        }
        // The server stays silent: only active claim enforcement can close this connection promptly.
        let mut byte = [0];
        assert_eq!(
            stream
                .read(&mut byte)
                .expect("worker kept provider connection open"),
            0
        );
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let (locks, pending, writes): (i64, i64, i64) = db.query_row("SELECT (SELECT count(*) FROM task_resource_locks WHERE task_id='task'), (SELECT count(*) FROM inference_budget WHERE task_id='task' AND pending=1), (SELECT count(*) FROM tool_executions)", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
        assert_eq!((locks, pending, writes), (1, 1, 0));
        let _ = daemon.0.kill();
        let _ = daemon.0.wait();
        drop(db);
        drop(stream);
        std::fs::remove_dir_all(root).unwrap();
    }
}
