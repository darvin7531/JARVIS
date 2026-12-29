use jarvis::storage::{SqliteStore, Task};
use serde_json::{json, Value};
use std::{fs, process::Command};

#[test]
fn private_diagnostic_keeps_links_not_identifiers_across_restart() {
    let root = std::env::temp_dir().join(format!("jarvis-privacy-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    for id in ["case-a", "case-b"] {
        let task = Task {
            id: id.into(),
            version: 1,
            title: "diagnosis".into(),
        };
        store.create_task(&task, "created", &[]).unwrap();
    }
    let path = root.join("request");
    let run = |op: &str, body: &Value| {
        fs::write(&path, body.to_string()).unwrap();
        Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["privacy", op])
            .arg(&root)
            .arg(&path)
            .output()
            .unwrap()
    };
    let mut request = json!({
        "task":"case-a","revision":1,"session":"session","child":"analysis",
        "observations":[
            {"host":"alpha.internal","port":5432,"error":"refused","class":"internal",
             "evidence":"obs-3","password":"DO_NOT_COPY_843"},
            {"host":"alpha.internal","port":80,"error":"timeout","class":"internal",
             "evidence":"obs-4","authorization":"DO_NOT_COPY_843"}
        ]
    });
    let preview = |req: &Value| {
        let out = run("preview", req);
        assert!(out.status.success(), "{:?}", out.stderr);
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(!text.contains("alpha") && !text.contains("DO_NOT_COPY"));
        serde_json::from_str::<Value>(&text).unwrap()
    };
    let first = preview(&request);
    let rows = &first["observations"];
    assert_eq!(rows[0]["host"], rows[1]["host"]);
    assert_eq!(rows[0]["port"], 5432);
    assert_eq!(rows[0]["error"], "refused");
    assert_eq!(preview(&request)["observations"], *rows);
    let reply = json!({"task":"case-a","revision":1,"session":"session","child":"analysis",
        "request":first["request"],"host":rows[0]["host"],"action":"check_listener"});
    let resolved = run("resolve", &reply);
    assert!(resolved.status.success());
    let result: Value = serde_json::from_slice(&resolved.stdout).unwrap();
    assert_eq!(result["evidence"], "obs-3");
    assert_eq!(result["executed"], false);
    for (field, bad) in [
        ("session", json!("second")),
        ("child", json!("other")),
        ("action", json!("check_listener; write")),
        ("revision", json!(2)),
        ("host", json!("HOST_UNKNOWN")),
    ] {
        let mut invalid = reply.clone();
        invalid[field] = bad;
        assert!(!run("resolve", &invalid).status.success());
    }
    assert!(!run("send", &request).status.success());
    request["task"] = "case-b".into();
    assert_ne!(
        preview(&request)["observations"][0]["host"],
        rows[0]["host"]
    );
    request["observations"][0]["class"] = "sensitive".into();
    assert!(!run("preview", &request).status.success());
    request["observations"][0]["class"] = "internal".into();
    request["observations"][0]["attachment"] = "image".into();
    assert!(!run("preview", &request).status.success());
    assert!(run("revoke", &reply).status.success());
    assert!(!run("resolve", &reply).status.success());
    let state = fs::read(root.join("privacy.sqlite3")).unwrap();
    assert!(!state.windows(11).any(|s| s == b"DO_NOT_COPY"));
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn reviewed_egress_is_single_use_and_charged_at_the_workspace() {
    delegated("diagnose");
    delegated("audit");
    delegated("stage");
    delegated("veto");
    delegated("missing_usage");
    delegated("retarget");
}

fn delegated(mode: &'static str) {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        os::unix::fs::PermissionsExt,
    };
    let root = std::env::temp_dir().join(format!("jarvis-egress-{mode}-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    let task = Task {
        id: "ticket".into(),
        version: 1,
        title: "diagnosis".into(),
    };
    store.create_task(&task, "created", &[]).unwrap();
    let local = TcpListener::bind("127.0.0.1:0").unwrap();
    let peer = TcpListener::bind("127.0.0.1:0").unwrap();
    let input = root.join("request");
    let run = |op: &str| {
        Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["privacy", op])
            .arg(&root)
            .arg(&input)
            .output()
            .unwrap()
    };
    let mut body = json!({"task":"ticket","revision":1,"session":"owner","child":"analysis",
        "observations":[{"host":"sensitive.internal","evidence":"ref-7","port":5432,
        "error":"refused","class":"internal","authorization":"CANARY_NOT_FOR_MODELS"}]});
    let staging = matches!(mode, "stage" | "retarget");
    let op = if staging {
        for (command, args) in [("init", vec![]), ("alias", vec!["alpha", "lab"])] {
            let out = Command::new(env!("CARGO_BIN_EXE_jarvis"))
                .args(["memory", command])
                .arg(&root)
                .args(args)
                .output()
                .unwrap();
            assert!(out.status.success());
        }
        body.as_object_mut().unwrap().remove("observations");
        body["formula"] = json!({"operation":"remove-bias","amount":13});
        fs::write(root.join("formula-owner.json"),json!({"host":"alpha","name":"offset","version":1,"base":null,"operation":"remove-bias","amount":13,"checks":[[0,-13],[20,7]]}).to_string()).unwrap();
        "stage"
    } else {
        if mode == "audit" {
            body["audit"] = json!("check_route");
        }
        "send"
    };
    fs::write(&input, body.to_string()).unwrap();
    if mode == "stage" {
        let owner = root.join("formula-owner.json");
        let mut spec = fs::read(&owner).unwrap();
        spec.resize(64 * 1024 + 1, b' ');
        fs::write(&owner, &spec).unwrap();
        assert!(!run("preview").status.success());
        spec.pop();
        fs::write(&owner, spec).unwrap();
    }
    let preview: Value = serde_json::from_slice(&run("preview").stdout).unwrap();
    let mut permit = json!({"task":"ticket","revision":1,"session":"owner","child":"analysis",
        "request":preview["request"],"transport":{"fixture":peer.local_addr().unwrap().port()},
        "model":"fixture","token_limit":20000,"max_calls":1,"microusd_per_token":3,"max_microusd":12288,
        "expires":std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()+180});
    let grant = root.join("egress.json");
    fs::write(&grant, permit.to_string()).unwrap();
    fs::set_permissions(&grant, fs::Permissions::from_mode(0o600)).unwrap();
    fs::write(root.join("privacy-model.json"),json!({"models":[{"name":"gate","port":local.local_addr().unwrap().port(),"trusted_local":true,"trusted_no_truncation":true,"allowed_data":["internal"],"capabilities":["text"],"tier":"t1"}],"budget":{"workspace":root,"limit_tokens":20000,"max_input_tokens":2048},"limits":{"timeout_seconds":4}}).to_string()).unwrap();
    fs::write(root.join("local-only"), "").unwrap();
    assert!(!run(op).status.success());
    fs::remove_file(root.join("local-only")).unwrap();
    std::os::unix::fs::symlink("missing", root.join("local-only")).unwrap();
    assert!(!run(op).status.success());
    local.set_nonblocking(true).unwrap();
    assert!(local.accept().is_err());
    fs::remove_file(root.join("local-only")).unwrap();
    permit["max_microusd"] = json!(12287);
    fs::write(&grant, permit.to_string()).unwrap();
    assert!(!run(op).status.success());
    permit["max_microusd"] = json!(12288);
    fs::write(&grant, permit.to_string()).unwrap();
    let mut substituted = body.clone();
    if staging {
        substituted["formula"]["amount"] = json!(14);
    } else {
        substituted["observations"][0]["port"] = json!(80);
    }
    fs::write(&input, substituted.to_string()).unwrap();
    assert!(!run(op).status.success());
    fs::write(&input, body.to_string()).unwrap();
    let target = root.join("formula-owner.json");
    let outbound = peer.try_clone().unwrap();
    outbound.set_nonblocking(true).unwrap();
    let server = std::thread::spawn(move || {
        for (index, listener) in [local, peer].into_iter().enumerate() {
            listener.set_nonblocking(true).unwrap();
            let start = std::time::Instant::now();
            let mut socket = loop {
                if let Ok((socket, _)) = listener.accept() {
                    break socket;
                }
                assert!(start.elapsed().as_secs() < 10, "missing stage {index}");
                std::thread::sleep(std::time::Duration::from_millis(10));
            };
            socket
                .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                .unwrap();
            let mut buf = Vec::new();
            let mut byte = [0; 1];
            while !buf.ends_with(b"\r\n\r\n") {
                socket.read_exact(&mut byte).unwrap();
                buf.push(byte[0]);
            }
            let headers = String::from_utf8(buf).unwrap().to_lowercase();
            let n: usize = headers
                .lines()
                .find_map(|s| s.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            let mut bytes = vec![0; n];
            socket.read_exact(&mut bytes).unwrap();
            let text = String::from_utf8(bytes).unwrap();
            for private in [
                "CANARY_NOT_FOR_MODELS",
                "sensitive.internal",
                "ref-7",
                "ticket",
            ] {
                assert!(!text.contains(private));
            }
            if staging {
                assert!(
                    text.contains("remove-bias")
                        && !text.contains("checks")
                        && !text.contains("alpha")
                );
            } else {
                assert!(text.contains("5432") && text.contains("refused"));
            }
            let response = if index == 0 {
                let vote = if mode == "veto" { "block" } else { "allow" };
                json!({"response":json!({"kind":"claim","value":vote}).to_string(),"done":true,"done_reason":"stop","prompt_eval_count":10,"eval_count":8})
            } else {
                let content = match mode {
                    "stage" | "retarget" => {
                        if mode == "retarget" {
                            let spec = fs::read_to_string(&target).unwrap();
                            fs::write(&target, spec.replace("offset", "other")).unwrap();
                        }
                        json!({"code":"x 13 sub"})
                    }
                    "audit" => {
                        json!({"request":preview["request"],"host":preview["observations"][0]["host"],"verdict":"rework"})
                    }
                    _ => {
                        json!({"request":preview["request"],"host":preview["observations"][0]["host"],"action":"check_listener"})
                    }
                };
                json!({"choices":[{"index":0,"finish_reason":"stop","message":{"role":"assistant","content":content.to_string()}}],"usage":{"prompt_tokens":100,"completion_tokens":20,"total_tokens":120}})
            };
            let mut response = response;
            if index == 1 && mode == "missing_usage" {
                response.as_object_mut().unwrap().remove("usage");
            }
            writeln!(socket,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{response}").unwrap();
            if mode == "veto" {
                break;
            }
        }
    });
    let sent = run(op);
    if matches!(mode, "retarget" | "veto" | "missing_usage") {
        server.join().unwrap();
        assert!(!sent.status.success(), "{mode}: {sent:?}");
        let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let charges: (i64, i64) = db
            .query_row(
                "SELECT sum(tokens),sum(pending) FROM inference_budget WHERE id>0",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        match mode {
            "veto" => assert_eq!(charges, (18, 0)),
            "missing_usage" => assert_eq!(charges, (4114, 1)),
            _ => assert_eq!(charges, (138, 0)),
        }
        if mode != "veto" {
            assert!(!run(op).status.success());
        }
        assert!(outbound.accept().is_err());
        fs::remove_dir_all(root).unwrap();
        return;
    }
    assert!(
        sent.status.success(),
        "{}",
        String::from_utf8_lossy(&sent.stderr)
    );
    server.join().unwrap();
    let result: Value = serde_json::from_slice(&sent.stdout).unwrap();
    match mode {
        "stage" => assert_eq!(result["stage"]["state"], "tested"),
        "audit" => assert_eq!(result["audit"]["consistent_with_rule"], true),
        _ => assert_eq!(result["proposal"]["evidence"], "ref-7"),
    }
    assert_eq!(result["microusd"], 360);
    assert!(!run(op).status.success());
    permit["max_calls"] = json!(100);
    fs::write(&grant, permit.to_string()).unwrap();
    assert!(!run(op).status.success());
    let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
    let total: i64 = db
        .query_row(
            "SELECT sum(tokens) FROM inference_budget WHERE pending=0 AND id>0",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(total, 138);
    fs::remove_dir_all(root).unwrap();
}
