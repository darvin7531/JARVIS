use jarvis::storage::SqliteStore;
use serde_json::{json, Value};
use std::fs;
use std::io::Write;
use std::os::unix::fs::{symlink, PermissionsExt};
use std::path::PathBuf;
use std::process::{Command, Stdio};

struct Lab(PathBuf);

impl Drop for Lab {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

impl Lab {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("r16-voice-{name}-{}", std::process::id()));
        drop(SqliteStore::create(&root).unwrap());
        fs::create_dir(root.join("bin")).unwrap();
        fs::create_dir_all(root.join("models/voice_styles")).unwrap();
        let secrets = root.join("secrets");
        fs::create_dir(&secrets).unwrap();
        fs::set_permissions(secrets, fs::Permissions::from_mode(0o700)).unwrap();
        Self(root)
    }

    fn save(&self, path: &str, body: &str, mode: u32) {
        let file = self.0.join(path);
        fs::write(&file, body).unwrap();
        fs::set_permissions(file, fs::Permissions::from_mode(mode)).unwrap();
    }

    fn call(&self, op: &str, data: Value) -> Value {
        let mut child = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .arg("panel-api")
            .arg(&self.0)
            .arg(self.0.join("secrets"))
            .env("PRIVATE_SENTINEL", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let request = json!({"op":op,"data":data});
        writeln!(child.stdin.take().unwrap(), "{request}").unwrap();
        let output = child.wait_with_output().unwrap();
        let log = String::from_utf8(output.stderr).unwrap();
        assert!(!log.contains("PRIVATE_SENTINEL") && !log.contains("Привет"));
        let response: Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(output.status.success(), response.get("ok").is_some());
        response
    }
}

#[test]
fn browser_audio_uses_selected_peers_without_chat_or_desktop_writes() {
    let lab = Lab::new("peers");
    let config = r#"{"style":"F2","threads":4,"microphone":false,"steps":7,"vad":[55,256,512],"persona":"desk","language":"ru"}"#;
    lab.save("voice.json", config, 0o600);
    lab.save("models/voice_styles/M3.json", "{}", 0o600);
    lab.save("bin/jarvis-listen", "#!/bin/sh\nexit 1\n", 0o700);
    lab.save(
        "bin/jarvis-listen-cpu",
        r#"#!/usr/bin/python3
import os,sys
assert 'PRIVATE_SENTINEL' not in os.environ
assert sys.argv[2:] == ['4','55','256','512']
assert sys.stdin.buffer.read() == bytes([51,0])*512
print('PRIVATE_SENTINEL',file=sys.stderr)
print('{"text":"Привет","samples":512,"stt_ms":1}')
"#,
        0o700,
    );
    lab.save(
        "bin/jarvis-speak",
        r#"#!/usr/bin/python3
import json,sys
assert sys.argv[2:] == ['4','M3','7']
assert json.loads(sys.stdin.readline()) == {'lang':'ru','text':'Привет'}
sys.stdout.buffer.write(bytes([4,0,0,0,1,0,255,255]))
"#,
        0o700,
    );
    let status = &lab.call("voice.status", json!({}))["ok"];
    assert_eq!(status["listeners"], json!(["", "cpu"]));
    assert_eq!(status["styles"], json!(["M3"]));
    assert_eq!(status["style"], "F2");
    let input = json!({"stt":"cpu","pcm":"3300".repeat(512)});
    let lease = SqliteStore::voice_foreground(&lab.0).unwrap();
    let busy = lab.call("voice.transcribe", input.clone());
    assert_eq!(busy["error"], "voice_busy");
    drop(lease);
    let heard = lab.call("voice.transcribe", input);
    assert_eq!(heard["ok"]["text"], "Привет");
    let speech = lab.call("voice.speak", json!({"text":"Привет","style":"M3"}));
    assert_eq!(speech["ok"]["pcm"], "0100ffff");
    assert_eq!(
        fs::read_to_string(lab.0.join("voice.json")).unwrap(),
        config
    );
}

#[test]
fn reject_unsafe_selections_and_bad_audio_before_execution() {
    let lab = Lab::new("denied");
    let bin = lab.0.join("bin");
    let trap = "#!/usr/bin/python3\nimport pathlib,sys\npathlib.Path(sys.argv[0]).with_name('ran').touch()\n";
    lab.save("bin/jarvis-listen", trap, 0o700);
    lab.save("bin/jarvis-listen-unsafe", trap, 0o722);
    symlink("jarvis-listen", bin.join("jarvis-listen-link")).unwrap();
    lab.save("bin/jarvis-speak", trap, 0o700);
    lab.save("models/voice_styles/F1.json", "{}", 0o600);
    let styles = lab.0.join("models/voice_styles");
    symlink("F1.json", styles.join("F3.json")).unwrap();
    let status = &lab.call("voice.status", json!({}))["ok"];
    assert_eq!(status["listeners"], json!([""]));
    assert_eq!(status["styles"], json!(["F1"]));
    for id in ["link", "unsafe", "missing", "../speak", "/bin/sh", "a;b"] {
        let request = json!({"stt":id,"pcm":"3300"});
        assert!(lab.call("voice.transcribe", request)["error"].is_string());
    }
    for pcm in ["", "00", "gggg", "+100", "00000", &"0000".repeat(480_001)] {
        let request = json!({"stt":"","pcm":pcm});
        assert!(lab.call("voice.transcribe", request)["error"].is_string());
    }
    for request in [
        json!({"style":"F3","text":"hi"}),
        json!({"style":"../F1","text":"hi"}),
        json!({"style":"F1","text":"Я".repeat(241)}),
        json!({"style":"F1","text":"hi","path":"/bin/sh"}),
    ] {
        assert!(lab.call("voice.speak", request)["error"].is_string());
    }
    assert!(!bin.join("ran").exists());
    assert!(!lab.0.join("voice.json").exists());
}

#[test]
fn invalid_or_incomplete_helper_replies_never_reach_the_browser() {
    let lab = Lab::new("protocol");
    let input = json!({"stt":"","pcm":"3300"});
    lab.save(
        "bin/jarvis-listen",
        r#"#!/usr/bin/python3
import sys
sys.stdin.buffer.read()
print('{"text":"PRIVATE_SENTINEL","samples":2,"stt_ms":1}')
"#,
        0o700,
    );
    let bad = lab.call("voice.transcribe", input);
    assert_eq!(bad, json!({"error":"voice_engine"}));
    lab.save("models/voice_styles/F1.json", "{}", 0o600);
    for frame in ["4,0,0,0,1,2", "2,0,0,0,1,2,3", "0,0,0,1"] {
        let peer = format!(
            "#!/usr/bin/python3\nimport sys\nsys.stdin.readline()\nsys.stdout.buffer.write(bytes([{frame}]))\n"
        );
        lab.save("bin/jarvis-speak", &peer, 0o700);
        let bad = lab.call("voice.speak", json!({"style":"F1","text":"hi"}));
        assert_eq!(bad, json!({"error":"voice_engine"}));
    }
}
