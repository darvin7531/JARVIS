//! Owner-only disposable probes. No model access or external targets.
use crate::{open_config, verification, Error};
use jarvis::secret_store::{CredentialRef, SecretStore};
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

fn query(
    deadline: Instant,
    program: &str,
    args: &[&str],
    header: Option<&[u8]>,
) -> Result<String, Error> {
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
        .stdin(header.map_or_else(Stdio::null, |_| Stdio::piped()))
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| DENIED)?;
    if let Some(line) = header {
        if child.stdin.take().ok_or(DENIED)?.write_all(line).is_err() {
            let _ = child.wait();
            return Err(DENIED);
        }
    }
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
    let [mode, path, store, timeout] = args.as_slice() else {
        return Err(Error::InvalidArguments);
    };
    if option_env!("JARVIS_R08_CI") != Some("fixture") {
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
    if path == UNIT {
        let target: Inventory = inventory(mode)?;
        if store.to_str() != Some(&target.invocation) {
            return Err(DENIED);
        }
        return systemd(deadline, target, None);
    }
    if mode == "ssh" {
        return systemd(deadline, inventory(path)?, Some(store));
    }
    let api = match mode.to_str() {
        Some("https") => Api::Health,
        Some("docker") => Api::Docker,
        Some("pve") => Api::Pve,
        _ => return Err(DENIED),
    };
    health(deadline, api, &inventory(path)?, store)
}

fn inventory<T: serde::de::DeserializeOwned>(path: &OsString) -> Result<T, Error> {
    let file = open_config(path).map_err(|_| DENIED)?;
    let mut bytes = Vec::new();
    file.take(1025)
        .read_to_end(&mut bytes)
        .map_err(|_| DENIED)?;
    if bytes.len() > 1024 {
        return Err(DENIED);
    }
    serde_json::from_slice(&bytes).map_err(|_| DENIED)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Health {
    endpoint: String,
    pin: String,
    credential_ref: String,
}

enum Api {
    Health,
    Docker,
    Pve,
}

const CONTAINER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

impl Api {
    fn ready(&self, response: &str) -> bool {
        let Some(body) = response.strip_suffix("\n200") else {
            return false;
        };
        match self {
            Self::Health => body == "ready",
            Self::Docker => serde_json::from_str::<Docker>(body)
                .is_ok_and(|d| d.id == CONTAINER && d.state.running && d.state.status == "running"),
            Self::Pve => serde_json::from_str::<Pve>(body)
                .is_ok_and(|p| p.data.vmid == 901 && p.data.status == "running"),
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Docker {
    id: String,
    state: DockerState,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct DockerState {
    running: bool,
    status: String,
}

#[derive(Deserialize)]
struct Pve {
    data: Guest,
}

#[derive(Deserialize)]
struct Guest {
    vmid: u32,
    status: String,
}

fn health(deadline: Instant, api: Api, target: &Health, store: &OsString) -> Result<(), Error> {
    let bearer = "Authorization: Bearer ";
    let (path, reference, prefix) = match api {
        Api::Health => ("/health".to_owned(), "probe", bearer),
        Api::Docker => (
            format!("/v1.45/containers/{CONTAINER}/json"),
            "docker",
            bearer,
        ),
        Api::Pve => (
            "/api2/json/nodes/lab/lxc/901/status/current".to_owned(),
            "pve",
            "Authorization: PVEAPIToken=probe@pve!read=",
        ),
    };
    let digest = target.pin.strip_prefix("sha256//").ok_or(DENIED)?;
    if target.endpoint != format!("https://127.0.0.1:18443{path}")
        || target.credential_ref != reference
        || digest.len() != 44
        || !digest.ends_with('=')
        || !digest
            .bytes()
            .take(43)
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/'))
    {
        return Err(DENIED);
    }
    let name = CredentialRef::parse(&target.credential_ref).map_err(|_| DENIED)?;
    let token = SecretStore::open(store.as_ref())
        .and_then(|store| store.read(&name))
        .map_err(|_| DENIED)?;
    if token.expose().len() != 64 || !token.expose().iter().all(u8::is_ascii_hexdigit) {
        return Err(DENIED);
    }
    let header = [prefix.as_bytes(), token.expose(), b"\n"].concat();
    // The disposable peer has a self-signed certificate. curl checks its SPKI before HTTP.
    let read = || {
        query(
            deadline,
            "/usr/bin/curl",
            &[
                "--disable",
                "--silent",
                "--insecure",
                "--pinnedpubkey",
                &target.pin,
                "--header",
                "@-",
                "--write-out",
                "\n%{http_code}",
                &target.endpoint,
            ],
            Some(&header),
        )
    };
    let first = read()?;
    let second = read()?;
    let state = |body: &str| if api.ready(body) { "ready" } else { "invalid" };
    let observed = state(&first);
    let verdict = verification::readback(observed, Some(state(&second)), || observed == "ready");
    if verdict != verification::Verdict::Pass {
        return Err(Error::Chat("diagnostic_unverified"));
    }
    let report = serde_json::json!({"verdict":verdict});
    writeln!(std::io::stdout().lock(), "{report}").map_err(|_| Error::OutputFailed)
}

fn systemd(deadline: Instant, inventory: Inventory, ssh: Option<&OsString>) -> Result<(), Error> {
    let id = inventory.invocation;
    if inventory.unit != UNIT || id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(DENIED);
    }
    let read = |operation: &str, program: &str, args: &[&str]| {
        let Some(root) = ssh else {
            return query(deadline, program, args, None);
        };
        let dir = root.to_str().ok_or(DENIED)?;
        if !dir.starts_with('/')
            || !dir
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/-_.".contains(&b))
        {
            return Err(DENIED);
        }
        query(
            deadline,
            "/usr/bin/ssh",
            &[
                "-F",
                "/dev/null",
                "-T",
                "-oBatchMode=yes",
                "-oIdentitiesOnly=yes",
                "-oStrictHostKeyChecking=yes",
                "-oGlobalKnownHostsFile=/dev/null",
                &format!("-oUserKnownHostsFile={dir}/known_hosts"),
                "-i",
                &format!("{dir}/client"),
                "-p",
                "18222",
                "jarvisprobe@127.0.0.1",
                operation,
            ],
            None,
        )
    };
    let snapshot = || {
        read(
            "status",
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
    let journal = read(
        "logs",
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
