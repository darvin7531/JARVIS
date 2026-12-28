use std::process::{Command, Stdio};

fn screen() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_jarvis"));
    cmd.arg("screen").arg("once").env_clear();
    cmd.stdin(Stdio::piped());
    cmd
}

#[test]
fn no_implicit_capture_or_highlight_grant() {
    for args in [
        vec![],
        vec!["--allow-highlight"],
        vec!["--allow-capture", "--exec", "sensitive"],
    ] {
        let output = screen().args(args).output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert_eq!(output.stderr, b"{\"error\":\"screen_denied\"}\n");
    }
}

#[test]
fn explicit_grant_still_requires_a_pipe_and_a_desktop() {
    let denied = screen()
        .arg("--allow-capture")
        .stdout(Stdio::null())
        .output()
        .unwrap();
    assert!(!denied.status.success());
    assert_eq!(denied.stderr, b"{\"error\":\"screen_pipe_required\"}\n");
    let offline = screen().arg("--allow-capture").output().unwrap();
    assert!(!offline.status.success());
    assert!(offline.stdout.is_empty());
    assert_eq!(offline.stderr, b"{\"error\":\"screen_unavailable\"}\n");
}
