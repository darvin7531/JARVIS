use jarvis::storage::SqliteStore;
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

struct Lab(PathBuf);

impl Drop for Lab {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

fn save(path: &Path, body: &str, mode: u32) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

impl Lab {
    fn new(name: &str, port: u16, trusted: bool) -> Self {
        let root = std::env::temp_dir().join(format!("v13-{name}-{}", std::process::id()));
        drop(SqliteStore::create(&root).unwrap());
        fs::create_dir(root.join("bin")).unwrap();
        let models = json!({
            "models":[{"name":"local","tier":"t1","capabilities":["text"],"port":port,
                       "allowed_data":["sensitive"],"trusted_local":trusted,"trusted_no_truncation":true}],
            "budget":{"workspace":root,"limit_tokens":10000,"max_input_tokens":2048}
        });
        save(&root.join("models.json"), &models.to_string(), 0o600);
        save(
            &root.join("voice.json"),
            r#"{"style":"F2","threads":2,"microphone":false}"#,
            0o600,
        );
        // Protocol peers only. The native model checks run separately.
        save(
            &root.join("bin/jarvis-listen"),
            r#"#!/usr/bin/python3
import json,sys
assert sys.stdin.buffer.read()==b'\x33\x00'*512
print(json.dumps(dict(text='Как работает Docker?',samples=512,stt_ms=1)))
"#,
            0o700,
        );
        save(
            &root.join("bin/jarvis-speak"),
            r#"#!/usr/bin/python3
import json,sys
assert sys.argv[3]=='F2'
for line in sys.stdin.buffer:
    phrase=json.loads(line)
    code={'Готово.':('ru',1),'Docker is ready!':('en',2)}[phrase['text']]
    assert phrase['lang']==code[0]
    sys.stdout.buffer.write(bytes([2,0,0,0,code[1],0]))
    sys.stdout.buffer.flush()
"#,
            0o700,
        );
        Self(root)
    }

    fn command(&self, op: &str) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_jarvis"));
        cmd.args(["voice", op]).arg(&self.0);
        cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
        cmd
    }
}

#[test]
fn mixed_phrases_stream_before_the_end_of_the_local_core_reply() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let lab = Lab::new("stream", listener.local_addr().unwrap().port(), true);
    let mut child = lab.command("pipe").spawn().unwrap();
    child.stdin.take().unwrap().write_all(&[51, 0].repeat(512)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let until = Instant::now() + Duration::from_secs(6);
    let mut conn = loop {
        if let Ok((conn, _)) = listener.accept() {
            break conn;
        }
        assert!(child.try_wait().unwrap().is_none() && Instant::now() < until);
        std::thread::sleep(Duration::from_millis(10));
    };
    conn.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let mut reader = BufReader::new(&conn);
    let mut len = 0;
    loop {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        if line == "\r\n" { break; }
        if let Some(size) = line.to_lowercase().strip_prefix("content-length:") {
            len = size.trim().parse().unwrap();
        }
    }
    let mut request = vec![0; len];
    reader.read_exact(&mut request).unwrap();
    let body: Value = serde_json::from_slice(&request).unwrap();
    assert_eq!(body["prompt"], "Как работает Docker?");
    write!(conn, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n").unwrap();
    writeln!(conn, "{}", json!({"response":"Гото","done":false})).unwrap();
    writeln!(conn, "{}", json!({"response":"во. ","done":false})).unwrap();
    let mut first = [0; 2];
    child.stdout.as_mut().unwrap().read_exact(&mut first).unwrap();
    assert_eq!(first, [1, 0]);
    writeln!(conn, "{}", json!({"response":"Docker is ready!","done":true,"done_reason":"stop","prompt_eval_count":10,"eval_count":8})).unwrap();
    drop(conn);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, [2, 0]);
    let report = String::from_utf8(output.stderr).unwrap();
    assert!(!report.contains("Docker"));
    assert!(report.contains("turn_id") && report.contains("ttfa_ms"));
    assert!(!lab.0.join("voice.sock").exists());
}

#[test]
fn microphone_requires_consent_and_the_provider_must_be_local() {
    let lab = Lab::new("deny", 1, false);
    for op in ["hold", "pipe"] {
        let out = lab.command(op).output().unwrap();
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8(out.stderr).unwrap().contains("voice_denied"));
        assert!(!lab.0.join("voice.sock").exists());
    }
}
