//! Owner-only, disposable local systemd probe. No model or remote transport.
use crate::{open_config, verification, Error};
use serde::Deserialize;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const UNIT: &str = "jarvis-r08-probe.service";
const DENIED: Error = Error::Chat("diagnostic_denied");
const TIMEOUT: Error = Error::Chat("diagnostic_timeout");

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Inventory {
    unit: String,
    invocation: String,
}

fn query(deadline: Instant, program: &str, args: &[&str]) -> Result<String, Error> {
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .filter(|duration| !duration.is_zero())
        .ok_or(TIMEOUT)?;
    let mut child = Command::new("/usr/bin/timeout")
        .args([
            "--signal=KILL",
            &format!("{}s", remaining.as_secs_f64()),
            program,
        ])
        .args(args)
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| DENIED)?;
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .ok_or(DENIED)?
        .take(4097)
        .read_to_end(&mut bytes);
    let status = child.wait().map_err(|_| DENIED)?;
    if Instant::now() >= deadline {
        return Err(TIMEOUT);
    }
    if !status.success() || read.is_err() || bytes.len() > 4096 {
        return Err(DENIED);
    }
    String::from_utf8(bytes).map_err(|_| DENIED)
}

pub(super) fn run(args: Vec<OsString>) -> Result<(), Error> {
    let [path, unit, pin, timeout] = args.as_slice() else {
        return Err(Error::InvalidArguments);
    };
    if option_env!("JARVIS_R08_CI") != Some("fixture") || unit != UNIT {
        return Err(DENIED);
    }
    let millis: u64 = timeout
        .to_str()
        .ok_or(DENIED)?
        .parse()
        .map_err(|_| DENIED)?;
    if !(1..=5000).contains(&millis) {
        return Err(TIMEOUT);
    }
    let deadline = Instant::now() + Duration::from_millis(millis);
    let file = open_config(path).map_err(|_| DENIED)?;
    let mut bytes = Vec::new();
    file.take(1025)
        .read_to_end(&mut bytes)
        .map_err(|_| DENIED)?;
    if bytes.len() > 1024 {
        return Err(DENIED);
    }
    let inventory: Inventory = serde_json::from_slice(&bytes).map_err(|_| DENIED)?;
    let id = inventory.invocation;
    if inventory.unit != UNIT
        || pin.to_str() != Some(id.as_str())
        || id.len() != 32
        || !id.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(DENIED);
    }
    let snapshot = || {
        query(
            deadline,
            "/usr/bin/systemctl",
            &["show", UNIT, "-p", "InvocationID,ActiveState,MainPID"],
        )
    };
    let before = snapshot()?;
    let pinned = format!("InvocationID={id}");
    if !before.lines().any(|line| line == pinned)
        || !before.lines().any(|line| line == "ActiveState=active")
    {
        return Err(DENIED);
    }
    let journal = query(
        deadline,
        "/usr/bin/journalctl",
        &[
            "--no-pager",
            "--quiet",
            "-o",
            "cat",
            "-n",
            "8",
            &format!("_SYSTEMD_UNIT={UNIT}"),
            &format!("_SYSTEMD_INVOCATION_ID={id}"),
            "MESSAGE=jarvis-r08-ready",
        ],
    )?;
    let after = snapshot()?;
    let verdict = verification::readback(&before, Some(&after), || journal == "jarvis-r08-ready\n");
    if verdict != verification::Verdict::Pass {
        return Err(Error::Chat("diagnostic_unverified"));
    }
    let report = serde_json::json!({"unit":UNIT,"invocation":id,"active":true,
        "logs":journal.lines().collect::<Vec<_>>(),"verdict":verdict});
    writeln!(std::io::stdout().lock(), "{report}").map_err(|_| Error::OutputFailed)
}
