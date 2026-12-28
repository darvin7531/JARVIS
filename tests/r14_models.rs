use jarvis::storage::SqliteStore;
use serde_json::{json, Value};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

struct Lab {
    root: PathBuf,
    config: Value,
    peer: TcpListener,
}

impl Drop for Lab {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.root).unwrap();
    }
}

impl Lab {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("r14-models-{name}-{}", std::process::id()));
        drop(SqliteStore::create(&root).unwrap());
        let peer = TcpListener::bind("127.0.0.1:0").unwrap();
        peer.set_nonblocking(true).unwrap();
        let config = json!({
            "models":[{"name":"local","tier":"t1","port":peer.local_addr().unwrap().port(),
                "trusted_local":true,"trusted_no_truncation":true,"capabilities":["text"],
                "roles":["conversation","planner"],"allowed_data":["public","internal"]}],
            "budget":{"workspace":root,"max_input_tokens":2048,"limit_tokens":10000},
            "limits":{"timeout_seconds":1}
        });
        let lab = Self { root, config, peer };
        lab.save();
        lab
    }

    fn file(&self) -> PathBuf {
        self.root.join("models.json")
    }

    fn save(&self) {
        fs::write(self.file(), self.config.to_string()).unwrap();
        fs::set_permissions(self.file(), fs::Permissions::from_mode(0o600)).unwrap();
    }

    fn start(&self, input: &str) -> Child {
        let mut child = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .arg("center")
            .arg(&self.root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child
            .stdin
            .as_mut()
            .unwrap()
            .write_all(input.as_bytes())
            .unwrap();
        child
    }

    fn run(&self, input: &str) -> String {
        let out = self.start(input).wait_with_output().unwrap();
        assert!(out.status.success(), "{out:?}");
        String::from_utf8(out.stdout).unwrap()
    }

    fn no_dispatch(&self) {
        assert_eq!(
            self.peer.accept().unwrap_err().kind(),
            std::io::ErrorKind::WouldBlock
        );
        assert!(!self.root.join("model.sqlite3").exists());
        let usage = SqliteStore::open(&self.root)
            .unwrap()
            .center_usage()
            .unwrap();
        assert_eq!(usage["inference"]["used"], 0);
    }
}

#[test]
fn narrowing_survives_reopen_and_manual_model_selection() {
    let lab = Lab::new("restrict");
    let original = fs::File::open(lab.file()).unwrap();
    let text =
        lab.run("m\n1\nr\nconversation\nsave\nm\n1\np\npublic\nsave\nm\n1\nt\nt3\nsave\nm\n\nq\n");
    for label in ["ollama", "T1", "T3", "conversation", "internal"] {
        assert!(text.contains(label), "{text}");
    }
    let mut expected = lab.config.clone();
    expected["models"][0]["roles"] = json!(["conversation"]);
    expected["models"][0]["allowed_data"] = json!(["public"]);
    expected["models"][0]["tier"] = json!("t3");
    let bytes = fs::read(lab.file()).unwrap();
    assert_eq!(serde_json::from_slice::<Value>(&bytes).unwrap(), expected);
    let meta = fs::metadata(lab.file()).unwrap();
    assert_ne!(meta.ino(), original.metadata().unwrap().ino());
    assert_eq!(meta.mode() & 0o7777, 0o600);
    for (flag, value, error) in [
        ("--role", "planner", "role_unavailable"),
        ("--data", "internal", "data_not_allowed"),
    ] {
        let out = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["chat", "--config"])
            .arg(lab.file())
            .args(["--model", "local", flag, value, "hi"])
            .output()
            .unwrap();
        assert!(!out.status.success());
        assert_eq!(
            serde_json::from_slice::<Value>(&out.stderr).unwrap()["error"],
            error
        );
    }
    for input in ["r\nconversation executor", "p\npublic sensitive", "t\nt0"] {
        let text = lab.run(&format!("m\n1\n{input}\nsave\nq\n"));
        assert!(text.contains("invalid_arguments"), "{text}");
        assert_eq!(fs::read(lab.file()).unwrap(), bytes);
    }
    lab.no_dispatch();
}

#[test]
fn stale_confirmation_cannot_overwrite_a_newer_policy() {
    let mut lab = Lab::new("stale");
    let mut child = lab.start("m\n1\np\npublic\n");
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut line = String::new();
    while !line.contains("После изменения") {
        assert!(reader.read_line(&mut line).unwrap() > 0, "{line}");
    }
    lab.config["models"][0]["allowed_data"] = json!([]);
    lab.save();
    child.stdin.take().unwrap().write_all(b"save\nq\n").unwrap();
    let rest = std::io::read_to_string(reader).unwrap();
    assert!(child.wait().unwrap().success());
    assert!(rest.contains("center_stale"), "{rest}");
    assert_eq!(
        fs::read_to_string(lab.file()).unwrap(),
        lab.config.to_string()
    );
}

#[test]
fn only_private_local_profiles_are_listed_and_bench_needs_confirmation() {
    let mut lab = Lab::new("bench");
    let m = &mut lab.config["models"][0];
    m["provider"] = json!("chat_completions");
    m["context"] = json!({"window_tokens":4096,"template_tokens":128});
    m["calibration"] = json!({"revision":"hidden-revision","backend":"b1",
        "template":"v1","quantization":"q4","mode":"structured_json"});
    lab.save();
    let text = lab.run("m\n1\nsmoke\n\nm\n1\nb\nm\n1\nu\nq\n");
    assert!(
        text.contains("chat_completions") && text.contains("run"),
        "{text}"
    );
    assert!(!text.contains("hidden-revision"));
    // Removing a measured tier/role gate would silently admit an unmeasured fallback.
    let mut fallback = lab.config["models"][0].clone();
    fallback["name"] = json!("fallback");
    fallback.as_object_mut().unwrap().remove("calibration");
    lab.config["models"].as_array_mut().unwrap().push(fallback);
    lab.save();
    let before = fs::read(lab.file()).unwrap();
    for edit in ["r\nconversation", "t\nt2"] {
        let text = lab.run(&format!("m\n1\n{edit}\nsave\nq\n"));
        assert!(text.contains("calibration_required"), "{text}");
        assert_eq!(fs::read(lab.file()).unwrap(), before);
    }
    lab.no_dispatch();
    let file = lab.file();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(!lab.run("m\nq\n").contains("chat_completions"));
    lab.config["models"][0]["trusted_local"] = json!(false);
    lab.save();
    assert!(!lab.run("m\nq\n").contains("chat_completions"));
    lab.config["models"][0]["trusted_local"] = json!(true);
    lab.save();
    let target = lab.root.join("other");
    fs::rename(&file, &target).unwrap();
    symlink(&target, &file).unwrap();
    assert!(!lab.run("m\nq\n").contains("chat_completions"));
    lab.no_dispatch();
}
