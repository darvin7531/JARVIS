use super::{stream, Result, Settings, Turn, FAILED, INVALID};
use serde_json::{json, Value};
use std::io::{self, BufReader, Read, Write};
use std::net::{IpAddr, ToSocketAddrs};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::Duration;

pub(super) fn endpoint<'a>(kind: &str, base_url: &'a str) -> Result<&'a str> {
    if kind == "local" {
        let authority = base_url
            .strip_prefix("http://")
            .and_then(|s| s.strip_suffix("/v1"))
            .ok_or(INVALID)?;
        let (host, port) = authority.rsplit_once(':').ok_or(INVALID)?;
        let n = port.parse::<u16>().map_err(|_| INVALID)?;
        let loopback = matches!(host, "127.0.0.1" | "localhost" | "[::1]");
        if !loopback || n == 0 || port != n.to_string() {
            return Err(INVALID);
        }
        return Ok(host);
    }
    let base = base_url.strip_prefix("https://").ok_or(INVALID)?;
    let (host, path) = base.split_once('/').ok_or(INVALID)?;
    let tld = host.rsplit('.').next().ok_or(INVALID)?;
    if !matches!(kind, "openai" | "anthropic")
        || host.len() > 253
        || !host.contains('.')
        || host.ends_with(".localhost")
        || tld.len() < 2
        || !tld.bytes().all(|b| b.is_ascii_lowercase())
        || host.split('.').any(|label| {
            label.is_empty()
                || label.len() > 63
                || label.starts_with('-')
                || label.ends_with('-')
                || !label
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
        || path.len() > 192
        || path.split('/').any(|part| {
            part.is_empty()
                || !part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
    {
        return Err(INVALID);
    }
    Ok(host)
}

pub(super) fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let [a, b, c, _] = v.octets();
            a < 224
                && !matches!(a, 0 | 10 | 127)
                && !v.is_private()
                && !v.is_link_local()
                && !v.is_documentation()
                && !matches!(
                    (a, b, c),
                    (100, 64..=127, _) | (192, 0, 0) | (192, 88, 99) | (198, 18..=19, _)
                )
        }
        IpAddr::V6(v) => {
            let [a, b, ..] = v.segments();
            // Currently allocated global unicast only; exclude transition and special-use ranges.
            (0x2000..=0x3fff).contains(&a)
                && !matches!(
                    (a, b),
                    (0x2001, 0..=0x1ff | 0xdb8) | (0x2002, _) | (0x3fff, 0..=0xfff)
                )
        }
    }
}

fn pin(host: &str) -> Result<String> {
    let (tx, rx) = mpsc::channel();
    let name = format!("{host}.");
    std::thread::spawn(move || {
        let result = (name.as_str(), 443).to_socket_addrs().map(|addresses| {
            let mut first = None;
            for address in addresses {
                if !public(address.ip()) {
                    return None;
                }
                first.get_or_insert(address.ip());
            }
            first
        });
        let _ = tx.send(result);
    });
    let ip = rx
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| FAILED)?
        .map_err(|_| FAILED)?
        .ok_or(INVALID)?;
    Ok(match ip {
        IpAddr::V4(ip) => format!("{host}:443:{ip}"),
        IpAddr::V6(ip) => format!("{host}:443:[{ip}]"),
    })
}

pub(super) fn prepare(kind: &str, base_url: &str) -> Result<Option<String>> {
    let host = endpoint(kind, base_url)?;
    (kind != "local").then(|| pin(host)).transpose()
}

fn command(pin: Option<&str>) -> Command {
    let mut cmd = Command::new("/usr/bin/curl");
    cmd.env_clear().args([
        "--disable",
        "--silent",
        "--fail",
        "--globoff",
        "--no-buffer",
        "--noproxy",
        "*",
        "--http1.1",
        "--connect-timeout",
        "5",
        "--max-time",
        "60",
        "--max-filesize",
        "4194304",
        "--header",
        "Content-Type: application/json",
        "--header",
        "Expect:",
    ]);
    if let Some(address) = pin {
        cmd.args(["--proto", "=https", "--resolve", address]);
    }
    let parent = std::process::id() as libc::pid_t;
    // Kill the provider process if the panel worker is cancelled.
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 || libc::getppid() != parent
            {
                return Err(io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
    cmd.args(["--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    cmd
}

struct Curl(Child);

impl Drop for Curl {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn headers(anthropic: bool, key: Option<&[u8]>) -> Vec<u8> {
    let mut config = Vec::new();
    if let Some(key) = key {
        if anthropic {
            config.extend_from_slice(b"header = \"anthropic-version: 2023-06-01\"\n");
            config.extend_from_slice(b"header = \"x-api-key: ");
        } else {
            config.extend_from_slice(b"header = \"Authorization: Bearer ");
        }
        config.extend_from_slice(key);
        config.extend_from_slice(b"\"\n");
    }
    config
}

fn launch(mut cmd: Command, mut config: Vec<u8>) -> Result<Curl> {
    let mut curl = Curl(cmd.spawn().map_err(|_| FAILED)?);
    let sent = curl.0.stdin.take().ok_or(FAILED)?.write_all(&config);
    config.fill(0);
    sent.map_err(|_| FAILED)?;
    Ok(curl)
}

pub(super) fn catalog(
    kind: &str,
    base: &str,
    pin: Option<&str>,
    key: Option<&[u8]>,
) -> Result<Value> {
    let mut config = headers(kind == "anthropic", key);
    let base = base.replace("http://localhost:", "http://127.0.0.1:");
    writeln!(config, "url = \"{base}/models\"").map_err(|_| FAILED)?;
    let mut cmd = command(pin);
    cmd.args([
        "--max-time",
        "12",
        "--header",
        "Accept: application/json",
        "--write-out",
        "\n%{http_code}",
    ]);
    let mut curl = launch(cmd, config)?;
    let mut bytes = Vec::new();
    curl.0
        .stdout
        .take()
        .ok_or(FAILED)?
        .take(4 * 1024 * 1024 + 5)
        .read_to_end(&mut bytes)
        .map_err(|_| FAILED)?;
    if bytes.len() > 4 * 1024 * 1024 + 4 || !curl.0.wait().map_err(|_| FAILED)?.success() {
        return Err(FAILED);
    }
    let body = bytes.strip_suffix(b"\n200").ok_or(FAILED)?;
    let response: Value = serde_json::from_slice(body).map_err(|_| FAILED)?;
    if !response["error"].is_null() {
        return Err(FAILED);
    }
    let mut ids = std::collections::BTreeSet::new();
    let key = key.and_then(|k| std::str::from_utf8(k).ok());
    for row in response["data"].as_array().ok_or(FAILED)? {
        if let Some(id) = row["id"].as_str() {
            if super::valid_model(id) && !key.is_some_and(|k| id.contains(k)) {
                ids.insert(id);
            }
        }
        if ids.len() > 4096 {
            return Err(FAILED);
        }
    }
    Ok(json!(ids))
}

pub(super) fn send(
    c: &Settings,
    pin: Option<&str>,
    key: Option<&[u8]>,
    turn: &Turn<'_>,
    batch: bool,
) -> Result<stream::Reply> {
    let anthropic = c.kind == "anthropic";
    let mut config = headers(anthropic, key);
    let path = if anthropic {
        "messages"
    } else {
        "chat/completions"
    };
    let base = c.base_url.replace("http://localhost:", "http://127.0.0.1:");
    writeln!(config, "data-binary = {}", json!(turn.body)).map_err(|_| FAILED)?;
    writeln!(config, "url = \"{base}/{path}\"").map_err(|_| FAILED)?;
    let mut cmd = command(pin);
    cmd.args(["--include", "--header", "Accept: text/event-stream"]);
    let mut curl = launch(cmd, config)?;
    let output = curl.0.stdout.take().ok_or(FAILED)?;
    let reader = BufReader::new(output.take(4 * 1024 * 1024 + 1));
    let result = stream::read(reader, &turn.model, anthropic, key, &turn.names, batch)?;
    if !curl.0.wait().map_err(|_| FAILED)?.success() {
        return Err(FAILED);
    }
    Ok(result)
}
