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
        cmd.stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        cmd
    }
}

#[test]
fn mixed_phrases_stream_before_the_end_of_the_local_core_reply() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let lab = Lab::new("stream", listener.local_addr().unwrap().port(), true);
    let mut child = lab.command("pipe").spawn().unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&[51, 0].repeat(512))
        .unwrap();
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
        if line == "\r\n" {
            break;
        }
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
    use std::os::fd::AsRawFd;
    let mut ready = libc::pollfd {
        fd: child.stdout.as_ref().unwrap().as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    assert_eq!(unsafe { libc::poll(&mut ready, 1, 5000) }, 1);
    let mut first = [0; 2];
    child
        .stdout
        .as_mut()
        .unwrap()
        .read_exact(&mut first)
        .unwrap();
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
fn selected_stt_receives_pcm_and_voice_options_without_the_default_listener() {
    let lab = Lab::new("stt", 1, true);
    fs::remove_file(lab.0.join("bin/jarvis-listen")).unwrap();
    save(
        &lab.0.join("voice.json"),
        r#"{"style":"F2","threads":2,"microphone":false,"stt":"local-2","vad":[55,256,512]}"#,
        0o600,
    );
    save(
        &lab.0.join("bin/jarvis-listen-local-2"),
        r#"#!/usr/bin/python3
import os,sys
from pathlib import Path
assert 'PRIVATE_SENTINEL' not in os.environ
assert Path(sys.argv[1]) == Path(sys.argv[0]).parents[1] / 'models'
assert sys.argv[2:] == ['2','55','256','512']
assert sys.stdin.buffer.read() == bytes([51,0])*512
print('PRIVATE_SENTINEL',file=sys.stderr)
print('{"text":"ping","samples":512,"stt_ms":17}')
"#,
        0o700,
    );
    save(
        &lab.0.join("bin/jarvis-speak"),
        r#"#!/usr/bin/python3
import sys,json
assert json.loads(sys.stdin.readline())['text']=='pong'
sys.stdout.buffer.write(bytes([2,0,0,0,7,0]))
"#,
        0o700,
    );
    let mut child = lab
        .command("pipe")
        .env("PRIVATE_SENTINEL", "1")
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&[51, 0].repeat(512))
        .unwrap();
    let output = child.wait_with_output().unwrap();
    let log = String::from_utf8(output.stderr).unwrap();
    assert!(output.status.success(), "{log}");
    assert_eq!(output.stdout, [7, 0]);
    assert!(log.contains(r#""stt_ms":17"#));
    assert!(!log.contains("PRIVATE_SENTINEL"));
}

#[test]
fn unavailable_or_unsafe_stt_never_falls_back_to_the_default() {
    let lab = Lab::new("unsafe-stt", 1, true);
    let bin = lab.0.join("bin");
    save(&bin.join("jarvis-listen"), "#!/bin/sh\nexit 1\n", 0o700);
    std::os::unix::fs::symlink("jarvis-listen", bin.join("jarvis-listen-link")).unwrap();
    save(
        &bin.join("jarvis-listen-unsafe"),
        "#!/bin/sh\nexit 1\n",
        0o722,
    );
    for id in [
        "missing", "link", "unsafe", "", "../speak", "a;echo", "/bin/sh",
    ] {
        let config = json!({"threads":2,"microphone":false,"style":"F2","stt":id});
        save(&lab.0.join("voice.json"), &config.to_string(), 0o600);
        let result = lab.command("pipe").output().unwrap();
        assert!(!result.status.success());
        assert!(String::from_utf8(result.stderr)
            .unwrap()
            .contains("voice_denied"));
        assert!(!lab.0.join("voice.sock").exists());
    }
}

#[test]
fn microphone_requires_consent_and_the_provider_must_be_local() {
    for op in ["hold", "pipe"] {
        let lab = Lab::new(op, 1, op == "hold");
        let out = lab.command(op).output().unwrap();
        assert!(!out.status.success());
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8(out.stderr)
            .unwrap()
            .contains("voice_denied"));
        assert!(!lab.0.join("voice.sock").exists());
    }
}

#[test]
fn pause_resume_and_stale_cancel_are_scoped_to_the_active_turn() {
    let lab = Lab::new("cancel", 1, true);
    save(
        &lab.0.join("bin/jarvis-listen"),
        "#!/usr/bin/python3\nimport sys\nsys.stdin.buffer.read()\n",
        0o700,
    );
    let mut child = lab.command("pipe").spawn().unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    while !lab.0.join("voice.sock").exists() {
        assert!(child.try_wait().unwrap().is_none() && Instant::now() < end);
        std::thread::sleep(Duration::from_millis(10));
    }
    let status = lab.command("status").output().unwrap();
    let state: Value = serde_json::from_slice(&status.stdout).unwrap();
    let id = state["turn_id"].as_str().unwrap();
    let call = |op: &str| {
        let out = lab.command(op).arg(id).output().unwrap();
        assert!(out.status.success(), "{out:?}");
        serde_json::from_slice::<Value>(&out.stdout).unwrap()
    };
    assert_eq!(call("pause")["paused"], true);
    let stale = lab
        .command("cancel")
        .arg("xxxxxxxxxxxxxxxx")
        .output()
        .unwrap();
    assert!(!stale.status.success());
    assert_eq!(call("resume")["paused"], false);
    assert_eq!(call("cancel")["cancelled"], true);
    while child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(10));
    }
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(!lab.0.join("voice.sock").exists());
    assert!(!SqliteStore::open(&lab.0)
        .unwrap()
        .foreground_pending()
        .unwrap());
}

#[test]
fn closed_event_reader_releases_voice_socket_and_foreground() {
    use std::{net::Shutdown, os::fd::OwnedFd, os::unix::net::UnixStream};

    let lab = Lab::new("events", 1, true);
    save(
        &lab.0.join("bin/jarvis-listen"),
        r#"#!/usr/bin/python3
import sys
sys.stdin.buffer.read()
print('{"text":"ping","samples":512,"stt_ms":1}')
"#,
        0o700,
    );
    let (reader, writer) = UnixStream::pair().unwrap();
    reader
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut child = lab
        .command("pipe")
        .stderr(Stdio::from(OwnedFd::from(writer)))
        .spawn()
        .unwrap();
    let mut events = BufReader::new(reader);
    let mut line = String::new();
    events.read_line(&mut line).unwrap();
    let state: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(state["voice"], "pcm_input");
    // The next event is emitted when capture finishes, after the reader has gone.
    events.get_ref().shutdown(Shutdown::Read).unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&[51, 0].repeat(512))
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("voice turn hung after the event reader closed");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(child.wait().unwrap().code(), Some(1));
    assert!(!lab.0.join("voice.sock").exists());
    assert!(!SqliteStore::open(&lab.0)
        .unwrap()
        .foreground_pending()
        .unwrap());
}

#[test]
fn cancel_stops_speech_even_when_the_audio_pipe_is_full() {
    let lab = Lab::new("blocked", 1, true);
    save(
        &lab.0.join("bin/jarvis-listen"),
        r#"#!/usr/bin/python3
print('{"text":"ping","samples":512,"stt_ms":1}')
"#,
        0o700,
    );
    save(
        &lab.0.join("bin/jarvis-speak"),
        r#"#!/usr/bin/python3
import json,sys
assert json.loads(sys.stdin.readline())['text']=='pong'
frame = bytes([7,0]) * 1000000
sys.stdout.buffer.write(len(frame).to_bytes(4, 'little') + frame)
"#,
        0o700,
    );
    let mut child = lab.command("pipe").spawn().unwrap();
    drop(child.stdin.take());
    let mut events = BufReader::new(child.stderr.take().unwrap()).lines();
    let mut speaking = false;
    for event in &mut events {
        let msg: Value = serde_json::from_str(&event.unwrap()).unwrap();
        if msg["voice"] == "speaking" {
            let id = msg["turn_id"].as_str().unwrap();
            assert!(lab
                .command("cancel")
                .arg(id)
                .output()
                .unwrap()
                .status
                .success());
            speaking = true;
            break;
        }
    }
    assert!(speaking);
    let end = Instant::now() + Duration::from_secs(3);
    while child.try_wait().unwrap().is_none() {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(10));
    }
    let out = child.wait_with_output().unwrap();
    assert!(!out.status.success());
    assert!(!out.stdout.is_empty() && out.stdout.len() < 2_000_000);
    assert!(events.any(|event| event.unwrap().contains("cancelled")));
}

#[test]
fn release_closes_capture_and_pause_holds_audio_until_resumed() {
    let lab = Lab::new("ptt", 1, true);
    save(
        &lab.0.join("bin/jarvis-listen"),
        r#"#!/usr/bin/python3
import sys
sys.stdin.buffer.read()
print('{"text":"ping","samples":512,"stt_ms":1}')
"#,
        0o700,
    );
    save(
        &lab.0.join("bin/jarvis-speak"),
        r#"#!/usr/bin/python3
import sys,json
assert json.loads(sys.stdin.readline())['text']=='pong'
sys.stdout.buffer.write(bytes([2,0,0,0,7,0]))
"#,
        0o700,
    );
    let mut child = lab.command("pipe").spawn().unwrap();
    let mut lines = BufReader::new(child.stderr.take().unwrap()).lines();
    let line = lines.next().unwrap().unwrap();
    let info: Value = serde_json::from_str(&line).unwrap();
    let id = info["turn_id"].as_str().unwrap();
    let stale = lab
        .command("release")
        .arg("xxxxxxxxxxxxxxxx")
        .output()
        .unwrap();
    assert!(!stale.status.success());
    assert!(String::from_utf8(stale.stderr)
        .unwrap()
        .contains("voice_stale"));
    let status = lab.command("status").arg(id).output().unwrap();
    let status: Value = serde_json::from_slice(&status.stdout).unwrap();
    assert_eq!(status["released"], false);
    for op in ["pause", "release"] {
        assert!(lab.command(op).arg(id).output().unwrap().status.success());
    }
    assert!(lines.any(|l| l.unwrap().contains("thinking")));
    use std::os::fd::AsRawFd;
    let mut fds = libc::pollfd {
        fd: child.stdout.as_ref().unwrap().as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    assert_eq!(unsafe { libc::poll(&mut fds, 1, 150) }, 0);
    assert!(lab
        .command("resume")
        .arg(id)
        .output()
        .unwrap()
        .status
        .success());
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    assert_eq!(out.stdout, [7, 0]);
}
