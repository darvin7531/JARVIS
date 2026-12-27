use super::{file, Result, Ssh, DENIED, TIMEOUT};
use std::{
    fs::File,
    io::{self, Read, Write},
    net::Shutdown,
    os::{
        fd::{AsRawFd, OwnedFd},
        unix::{fs::OpenOptionsExt, net::UnixStream, process::CommandExt},
    },
    path::Path,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

const OFFLINE: &str = "node_offline";
const MAX_FRAME: usize = 4096;

pub(super) fn exchange(
    root: &Path,
    node: &str,
    target: &Ssh,
    request: &[u8],
    deadline: Instant,
    before_send: impl FnOnce() -> Result<()>,
) -> Result<Vec<u8>> {
    if request.is_empty() || request.len() > MAX_FRAME || request.contains(&b'\n') {
        return Err(DENIED);
    }
    let key = file(&root.join(format!("{node}.key")))?;
    let mut hosts = File::options()
        .write(true)
        .custom_flags(libc::O_TMPFILE)
        .mode(0o600)
        .open(root)
        .map_err(|_| DENIED)?;
    let address = target.address.to_string();
    let host = if target.port == 22 {
        address.clone()
    } else {
        format!("[{address}]:{}", target.port)
    };
    writeln!(hosts, "{host} {}", target.host_key).map_err(|_| DENIED)?;

    // ssh closes inherited fds. Reopen the checked files by parent fd, not by mutable name.
    let parent = std::process::id();
    let path = |file: &File| format!("/proc/{parent}/fd/{}", file.as_raw_fd());
    let (mut stream, peer) = UnixStream::pair().map_err(|_| OFFLINE)?;
    stream.set_nonblocking(true).map_err(|_| OFFLINE)?;
    let mut command = Command::new("/usr/bin/ssh");
    command
        .env_clear()
        .args([
            "-F",
            "/dev/null",
            "-T",
            "-a",
            "-x",
            "-S",
            "none",
            "-oBatchMode=yes",
            "-oPreferredAuthentications=publickey",
            "-oPasswordAuthentication=no",
            "-oKbdInteractiveAuthentication=no",
            "-oIdentitiesOnly=yes",
            "-oIdentityAgent=none",
            "-oIdentityFile=none",
            "-oCertificateFile=none",
            "-oClearAllForwardings=yes",
            "-oProxyCommand=none",
            "-oControlMaster=no",
            "-oStrictHostKeyChecking=yes",
            "-oHostKeyAlgorithms=ssh-ed25519",
            "-oUpdateHostKeys=no",
            "-oGlobalKnownHostsFile=/dev/null",
            &format!("-oUserKnownHostsFile={}", path(&hosts)),
            "-i",
            &path(&key),
            "-p",
            &target.port.to_string(),
            "-l",
            &target.user,
            &address,
            "jarvis-node-v1",
        ])
        .stdin(OwnedFd::from(peer.try_clone().map_err(|_| OFFLINE)?))
        .stdout(OwnedFd::from(peer))
        .stderr(Stdio::null());
    // SAFETY: only raw syscalls between fork and exec. Do not outlive the Core worker.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0
                || libc::getppid() != parent as libc::pid_t
            {
                return Err(io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
    if Instant::now() >= deadline {
        return Err(TIMEOUT);
    }
    let mut child = command.spawn().map_err(|_| OFFLINE)?;
    drop(command);
    let result = before_send().and_then(|_| transfer(&mut child, &mut stream, request, deadline));
    if result.is_err() {
        let _ = child.kill();
        child.wait().map_err(|_| OFFLINE)?;
    }
    result
}

fn transfer(
    child: &mut Child,
    stream: &mut UnixStream,
    request: &[u8],
    deadline: Instant,
) -> Result<Vec<u8>> {
    if Instant::now() >= deadline {
        return Err(TIMEOUT);
    }
    stream.write_all(request).map_err(|_| OFFLINE)?;
    stream.write_all(b"\n").map_err(|_| OFFLINE)?;
    stream.shutdown(Shutdown::Write).map_err(|_| OFFLINE)?;
    let mut frame = [0; MAX_FRAME + 2];
    let mut used = 0;
    loop {
        if Instant::now() >= deadline {
            return Err(TIMEOUT);
        }
        match stream.read(&mut frame[used..]) {
            Ok(0) => {
                if let Some(status) = child.try_wait().map_err(|_| OFFLINE)? {
                    if !status.success() {
                        return Err(OFFLINE);
                    }
                    let line = frame[..used].strip_suffix(b"\n").ok_or(DENIED)?;
                    if line.is_empty() || line.contains(&b'\n') {
                        return Err(DENIED);
                    }
                    return Ok(line.to_vec());
                }
            }
            Ok(n) => {
                used += n;
                if used == frame.len() {
                    return Err(DENIED);
                }
                continue;
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(_) => return Err(OFFLINE),
        }
        let left = deadline.saturating_duration_since(Instant::now());
        std::thread::sleep(Duration::from_millis(2).min(left));
    }
}
