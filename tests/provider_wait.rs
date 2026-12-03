#[allow(dead_code)]
#[path = "../src/provider.rs"]
mod provider;

#[cfg(target_os = "linux")]
#[test]
fn closed_stdout_child_obeys_cancellation_and_deadline() {
    use provider::{Error, Ollama, Provider, Request};
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        process::Command,
        sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        },
        thread,
        time::{Duration, Instant},
    };

    if let Ok(mode) = std::env::var("PROVIDER_WAIT_TEST_MODE") {
        let marker = std::env::var("PROVIDER_WAIT_TEST_MARKER").unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&cancelled);
        let trigger = thread::spawn(move || {
            while !std::path::Path::new(&marker).exists() {
                thread::sleep(Duration::from_millis(5));
            }
            if mode == "cancel" {
                thread::sleep(Duration::from_millis(200));
                flag.store(true, Ordering::Relaxed);
            }
        });
        let request = Request {
            model: "test",
            prompt: "synthetic",
            max_tokens: 8,
            max_output_bytes: 64,
            deadline: Instant::now() + Duration::from_secs(1),
        };
        let start = Instant::now();
        let result = Ollama {
            port: 1,
            trusted_no_truncation: true,
        }
        .generate(&request, &cancelled, &mut |_| {});
        trigger.join().unwrap();
        let expected = if std::env::var("PROVIDER_WAIT_TEST_MODE").unwrap() == "cancel" {
            Error::Cancelled
        } else {
            Error::Timeout
        };
        assert_eq!(result, Err(expected));
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "child wait ignored cancellation/deadline"
        );
        let pid = fs::read_to_string(std::env::var("PROVIDER_WAIT_TEST_MARKER").unwrap()).unwrap();
        assert!(
            !std::path::Path::new(&format!("/proc/{}", pid.trim())).exists(),
            "child was not reaped"
        );
        return;
    }

    let dir = std::env::temp_dir().join(format!("provider-wait-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let curl = dir.join("curl");
    fs::write(
        &curl,
        "#!/bin/sh\nexec 1>&-\necho $$ > \"$PROVIDER_WAIT_TEST_MARKER\"\nexec /bin/sleep 4\n",
    )
    .unwrap();
    fs::set_permissions(&curl, fs::Permissions::from_mode(0o700)).unwrap();
    for mode in ["cancel", "deadline"] {
        let marker = dir.join(mode);
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "closed_stdout_child_obeys_cancellation_and_deadline",
                "--nocapture",
            ])
            .env("PATH", &dir)
            .env("PROVIDER_WAIT_TEST_MODE", mode)
            .env("PROVIDER_WAIT_TEST_MARKER", &marker)
            .status()
            .unwrap();
        assert!(status.success(), "{mode} subprocess failed");
    }
    fs::remove_dir_all(dir).unwrap();
}
