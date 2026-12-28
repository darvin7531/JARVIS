use serde_json::{json, Value};
use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::PathBuf;
use std::process::Command;

struct World(PathBuf);

impl World {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("world-{name}-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        Self(root)
    }

    fn write(&self, file: &str, data: Value) {
        let path = self.0.join(file);
        fs::write(&path, data.to_string()).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn run(&self, action: &str, success: bool) -> Value {
        let out = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["world", action])
            .arg(&self.0)
            .output()
            .unwrap();
        assert_eq!(out.status.success(), success, "{action}: {out:?}");
        if !success {
            assert!(out.stdout.is_empty());
            return Value::Null;
        }
        serde_json::from_slice(&out.stdout).unwrap()
    }
}

impl Drop for World {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn now() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis()
}

#[test]
fn correlated_outage_survives_reopen_without_duplicate_events() {
    let w = World::new("correlation");
    w.write(
        "world.json",
        json!({"entities":[
            {"id":"api","source":{"kind":"monitor"},"ttl_ms":60000,"depends_on":["db"]},
            {"id":"db","source":{"kind":"monitor"},"ttl_ms":60000}
        ]}),
    );
    assert_eq!(w.run("show", true)["entities"][0]["state"], "unknown");
    let first_ms = now() - 1000;
    for i in 0_u128..24 {
        let ts = first_ms + i;
        w.write(
            "monitor.json",
            json!([
                {"id":"api","observed_ms":ts,"state":"down"},
                {"id":"db","observed_ms":ts,"state":"down"}
            ]),
        );
        let result = w.run("ingest", true);
        assert_eq!(result["entities"][0]["cause"], "db");
        assert_eq!(result["events"].as_array().unwrap().len(), 1, "{i}");
    }
    let snapshot = w.run("show", true);
    let event = &snapshot["events"][0];
    assert_eq!(event["entity"], "db");
    assert_eq!(snapshot["entities"][1]["observed_ms"], json!(first_ms + 23));
    assert_eq!(event["transition"], "opened");
    assert_eq!(event["source"], "monitor");
    assert_eq!(event["schema_version"], 1);
    assert_eq!(event["affected"], json!(["api", "db"]));
    let ts = now();
    w.write(
        "monitor.json",
        json!([
            {"id":"db","observed_ms":ts,"state":"up"},
            {"id":"api","observed_ms":ts,"state":"up"}
        ]),
    );
    let recovery = w.run("ingest", true);
    let recovered = &recovery["events"][1];
    assert_eq!(recovered["transition"], "recovered");
    assert_eq!(recovered["correlation_id"], event["correlation_id"]);
    assert_ne!(recovered["id"], event["id"]);
    assert!(!w.0.join("memory.sqlite3").exists());
}

#[test]
fn bad_batches_are_atomic_stale_is_not_failure_and_writers_back_off() {
    let w = World::new("atomic");
    let config = json!({"entities":[
        {"id":"a","source":{"kind":"monitor"},"ttl_ms":60000},
        {"id":"b","source":{"kind":"monitor"},"ttl_ms":60000}
    ]});
    w.write("world.json", config.clone());
    let ts = now() - 3000;
    let a = json!({"id":"a","observed_ms":ts,"state":"up","metric":9});
    let b = json!({"id":"b","observed_ms":ts-61000,"state":"down"});
    w.write("monitor.json", json!([a, b]));
    let snapshot = w.run("ingest", true);
    assert_eq!(snapshot["entities"][1]["state"], "stale");
    assert_eq!(snapshot["events"], json!([]));
    let down = json!({"id":"a","observed_ms":ts+1,"state":"down"});
    for batch in [
        json!([down, {"id":"b","observed_ms":ts-62000,"state":"up"}]),
        json!([down, {"id":"b","observed_ms":ts+60000,"state":"up"}]),
        json!([down, down]),
        json!([{"id":"a","observed_ms":ts,"state":"down"}]),
        json!([{"id":"a","observed_ms":ts+2,"state":"down","raw":"blocked"}]),
        json!(vec![down.clone(); 65]),
    ] {
        w.write("monitor.json", batch);
        w.run("ingest", false);
    }
    w.write("monitor.json", json!([down]));
    let db = rusqlite::Connection::open(w.0.join("world.sqlite3")).unwrap();
    db.execute_batch("BEGIN IMMEDIATE").unwrap();
    w.run("ingest", false);
    assert_eq!(w.run("show", true)["entities"], snapshot["entities"]);
    db.execute_batch("ROLLBACK").unwrap();
    assert_eq!(w.run("ingest", true)["events"][0]["entity"], "a");
    let mut other = config.clone();
    other["entities"][0]["source"] = json!({"kind":"linux"});
    w.write("world.json", other);
    w.run("sample", false);
    w.write("world.json", config);
    assert_eq!(w.run("show", true)["entities"][0]["state"], "down");
}

#[test]
fn only_explicit_public_root_incidents_become_unverified_notes() {
    let root = std::env::temp_dir().join(format!("world-memory-{}", std::process::id()));
    let w = World(root);
    let memory = |op: &str, args: &[&str]| {
        let out = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["memory", op])
            .arg(&w.0)
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        out.stdout
    };
    memory("init", &[]);
    w.write(
        "world.json",
        json!({"entities":[
            {"id":"a","source":{"kind":"monitor"},"ttl_ms":60000,"public":true},
            {"id":"b","source":{"kind":"monitor"},"ttl_ms":60000}
        ]}),
    );
    w.write(
        "monitor.json",
        json!([
            {"id":"a","observed_ms":now(),"state":"down"},
            {"id":"b","observed_ms":now(),"state":"down"}
        ]),
    );
    let report = w.run("ingest", true);
    let promote = |i: usize| {
        Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["world", "remember"])
            .arg(&w.0)
            .arg(report["events"][i]["id"].as_str().unwrap())
            .output()
            .unwrap()
            .status
            .success()
    };
    assert!(!promote(1));
    assert!(promote(0));
    assert!(!promote(0));
    let notes: Value = serde_json::from_slice(&memory("search", &["a", "outage"])).unwrap();
    assert_eq!(notes[0]["episode"], false);
    memory("forget", &["a", &notes[0]["id"].to_string()]);
    assert!(!promote(0));
}

#[test]
fn debounce_cooldown_and_history_bound_follow_observation_time() {
    let w = World::new("history");
    w.write(
        "world.json",
        json!({"entities":[{"id":"x","source":{"kind":"monitor"},"ttl_ms":60000}],
        "debounce_ms":5,"cooldown_ms":12}),
    );
    let base = now() - 15000;
    let observe = |delta: u128, state: &str| {
        w.write(
            "monitor.json",
            json!([{"id":"x","observed_ms":base+delta,"state":state}]),
        );
        w.run("ingest", true)
    };
    assert_eq!(observe(0, "down")["events"], json!([]));
    assert_eq!(observe(1, "up")["events"], json!([]));
    let first = observe(2, "down");
    assert_eq!(first["events"], json!([]));
    assert_eq!(observe(7, "down")["events"][0]["transition"], "opened");
    assert_eq!(observe(8, "up")["events"][1]["transition"], "recovered");
    observe(9, "down");
    assert_eq!(observe(14, "down")["events"].as_array().unwrap().len(), 2);
    for n in 1_u128..=65 {
        observe(n * 100, "down");
        observe(n * 100 + 10, "down");
        observe(n * 100 + 20, "up");
    }
    let report = w.run("show", true);
    let events = report["events"].as_array().unwrap();
    assert_eq!(events.len(), 128);
    assert_eq!(events[0]["observed_ms"], json!(base + 210));
    assert_eq!(events[127]["transition"], "recovered");
}

#[test]
fn merged_incident_cooldown_starts_at_the_dependency_failure() {
    let w = World::new("merge");
    w.write(
        "world.json",
        json!({"cooldown_ms":10000,"entities":[
            {"id":"api","source":{"kind":"monitor"},"ttl_ms":60000,"depends_on":["db"]},
            {"id":"db","source":{"kind":"monitor"},"ttl_ms":60000},
            {"id":"other","source":{"kind":"monitor"},"ttl_ms":60000}
        ]}),
    );
    let base = now() - 35000;
    let ingest = |batch: Value| {
        w.write("monitor.json", batch);
        w.run("ingest", true)
    };
    let api = |ms: u128| json!({"id":"api","observed_ms":base+ms,"state":"down"});
    let first = ingest(json!([api(0)]));
    let original = &first["entities"][0]["correlation_id"];
    assert!(original.is_string());
    let report = ingest(json!([
        {"id":"db","observed_ms":base+20000,"state":"down"},
        {"id":"other","observed_ms":base+24000,"state":"up"}
    ]));
    let merged = report["events"]
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["transition"] == "merged" && e["correlation_id"] == *original)
        .unwrap();
    let early = ingest(json!([
        {"id":"db","observed_ms":base+21000,"state":"up"},
        api(29999)
    ]));
    assert_eq!(early["entities"][0]["cause"], "api");
    assert!(early["entities"][0]["correlation_id"].is_null());
    assert_eq!(merged["observed_ms"], json!(base + 20000));
    let reopened = ingest(json!([api(30000)]));
    let next = &reopened["entities"][0]["correlation_id"];
    assert!(next.is_string());
    assert_ne!(next, original);
}

#[test]
fn a_stopped_health_service_is_one_outage_until_a_confirmed_recovery() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::time::Duration;

    if std::env::var("RUNNER_ENVIRONMENT").as_deref() != Ok("github-hosted") {
        return;
    }
    let w = World::new("health");
    let service = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = service.local_addr().unwrap();
    w.write(
        "world.json",
        json!({"entities":[{"id":"api","source":{"kind":"http","port":addr.port()},"ttl_ms":60000}]}),
    );
    let live = |listener: TcpListener| {
        let worker = std::thread::spawn(move || {
            let (mut client, _) = listener.accept().unwrap();
            client
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let request =
                format!("GET /health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
            let mut actual = vec![0; request.len()];
            client.read_exact(&mut actual).unwrap();
            assert_eq!(actual, request.as_bytes());
            client.write_all(b"HTTP/1.1 200 OK\r\n\r\n").unwrap();
            // Client closes first so the same port can be rebound for recovery.
            assert_eq!(client.read(&mut [0]).unwrap(), 0);
        });
        let report = w.run("sample", true);
        worker.join().unwrap();
        assert_eq!(report["entities"][0]["state"], "up");
        report
    };
    assert_eq!(live(service)["events"], json!([]));
    let down = w.run("sample", true);
    assert_eq!(down["entities"][0]["state"], "down");
    assert_eq!(down["events"][0]["transition"], "opened");
    assert_eq!(w.run("sample", true)["events"], down["events"]);
    let recovered = live(TcpListener::bind(addr).unwrap());
    assert_eq!(recovered["events"][1]["transition"], "recovered");
    assert_eq!(
        recovered["events"][1]["correlation_id"],
        down["events"][0]["correlation_id"]
    );
}
