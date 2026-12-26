use super::*;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const FAILED: Error = Error::Chat("formula_worker_failed");

// Linux x86-64 seccomp_data: nr, arch, fd, low and high halves of write's count.
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
fn restrict() -> bool {
    let op = |code, jt, jf, k| libc::sock_filter { code, jt, jf, k };
    let load = |k| op(0x20, 0, 0, k);
    let eq = |k, jt, jf| op(0x15, jt, jf, k);
    let ret = |k| op(0x06, 0, 0, k);
    let mut rules = [
        load(4),
        eq(0xc000003e, 0, 10),
        load(0),
        eq(libc::SYS_exit_group as u32, 9, 0),
        eq(libc::SYS_exit as u32, 8, 0),
        eq(libc::SYS_write as u32, 0, 6),
        load(16),
        eq(1, 0, 4),
        load(32),
        eq(8, 0, 2),
        load(36),
        eq(0, 1, 0),
        ret(libc::SECCOMP_RET_KILL_PROCESS),
        ret(libc::SECCOMP_RET_ALLOW),
    ];
    let filter = libc::sock_fprog {
        len: rules.len() as u16,
        filter: rules.as_mut_ptr(),
    };
    // SAFETY: the kernel copies each limit and the live filter before returning.
    unsafe {
        for (resource, cap) in [
            (libc::RLIMIT_CPU, 2),
            (libc::RLIMIT_AS, 64 * 1024 * 1024),
            (libc::RLIMIT_CORE, 0),
        ] {
            let mut limit = libc::rlimit {
                rlim_cur: 0,
                rlim_max: 0,
            };
            if libc::getrlimit(resource, &mut limit) != 0 {
                return false;
            }
            limit.rlim_cur = limit.rlim_cur.min(cap);
            limit.rlim_max = limit.rlim_cur;
            if libc::setrlimit(resource, &limit) != 0 {
                return false;
            }
        }
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0
            && libc::prctl(libc::PR_SET_SECCOMP, libc::SECCOMP_MODE_FILTER, &filter) == 0
    }
}

#[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
fn restrict() -> bool {
    false
}

pub(crate) fn worker() -> ! {
    let mut buf = [0; 1033];
    let mut len = 0;
    while len < buf.len() {
        match io::stdin().read(&mut buf[len..]) {
            Ok(0) => break,
            Ok(n) => len += n,
            Err(_) => std::process::exit(1),
        }
    }
    if !(9..=1032).contains(&len) || !restrict() {
        std::process::exit(1);
    }
    let x = i64::from_le_bytes(buf[..8].try_into().unwrap());
    let value = std::str::from_utf8(&buf[8..len])
        .ok()
        .and_then(|code| evaluate(code, x).ok());
    // SAFETY: write only the fixed result; no allocator, destructors or stdio after lockdown.
    unsafe {
        if let Some(n) = value {
            if libc::write(1, n.to_le_bytes().as_ptr().cast(), 8) == 8 {
                libc::_exit(0);
            }
            libc::_exit(1);
        }
        libc::_exit(2);
    }
}

pub(super) fn run(source: &str, x: i64) -> Result<i64> {
    run_cancellable(source, x, || Ok(()))
}

pub(in crate::memory) fn run_cancellable(
    source: &str,
    x: i64,
    mut check: impl FnMut() -> Result<()>,
) -> Result<i64> {
    if source.len() > 1024 {
        return Err(FAILED);
    }
    let until = Instant::now() + Duration::from_secs(2);
    check()?;
    let parent = std::process::id() as libc::pid_t;
    let mut command = Command::new("/proc/self/exe");
    // SAFETY: only raw syscalls between fork and exec. Keep Rust's exec-error pipe until exec.
    unsafe {
        command.pre_exec(move || {
            let flags = libc::CLOSE_RANGE_CLOEXEC;
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0
                || libc::syscall(libc::SYS_close_range, 3_u32, u32::MAX, flags) != 0
            {
                return Err(io::Error::last_os_error());
            }
            if libc::getppid() != parent {
                return Err(io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
    let mut child = command
        .arg("--formula-worker")
        .env_clear()
        .current_dir("/")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| FAILED)?;
    supervise(&mut child, source, x, until, check)
}

fn supervise(
    child: &mut std::process::Child,
    source: &str,
    x: i64,
    until: Instant,
    mut check: impl FnMut() -> Result<()>,
) -> Result<i64> {
    let result = (|| {
        check()?;
        if Instant::now() >= until {
            return Err(FAILED);
        }
        let mut input = child.stdin.take().ok_or(FAILED)?;
        input.write_all(&x.to_le_bytes()).map_err(|_| FAILED)?;
        input.write_all(source.as_bytes()).map_err(|_| FAILED)?;
        drop(input);
        loop {
            check()?;
            if Instant::now() >= until {
                return Err(FAILED);
            }
            if let Some(status) = child.try_wait().map_err(|_| FAILED)? {
                if status.code() == Some(2) {
                    return Err(Error::Chat("formula_input"));
                }
                if !status.success() {
                    return Err(FAILED);
                }
                let mut bytes = [0];
                let mut stdout = child.stdout.take().ok_or(FAILED)?;
                let mut value = [0; 8];
                stdout.read_exact(&mut value).map_err(|_| FAILED)?;
                if stdout.read(&mut bytes).map_err(|_| FAILED)? != 0 {
                    return Err(FAILED);
                }
                return Ok(i64::from_le_bytes(value));
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    })();
    if result.is_err() {
        let _ = child.kill();
        child.wait().map_err(|_| FAILED)?;
    }
    result
}

#[cfg(test)]
#[test]
fn crashed_and_stalled_workers_never_return_a_value() {
    use std::os::unix::process::ExitStatusExt;
    for (script, signal) in [
        ("read -r _; kill -TERM $$", libc::SIGTERM),
        ("exec sleep 30", libc::SIGKILL),
    ] {
        let mut child = Command::new("/bin/sh")
            .args(["-c", script])
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let until = Instant::now() + Duration::from_millis(500);
        assert!(supervise(&mut child, "x", 1, until, || Ok(())).is_err());
        assert_eq!(child.try_wait().unwrap().unwrap().signal(), Some(signal));
    }
}

#[cfg(test)]
#[test]
fn forbidden_syscalls_kill_the_worker() {
    use std::os::unix::process::ExitStatusExt;
    if let Ok(probe) = std::env::var("JARVIS_TEST_FORMULA_PROBE") {
        assert!(restrict());
        // SAFETY: these probes use a nonexistent path and never connect to a peer.
        unsafe {
            match probe.as_str() {
                "ipc" => libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0),
                "signal" => libc::kill(0, 0),
                "stderr" => libc::write(2, [0_u8; 8].as_ptr().cast(), 8) as i32,
                "oversize" => libc::write(1, [0_u8; 9].as_ptr().cast(), 9) as i32,
                "memory" => libc::syscall(libc::SYS_brk, 0) as i32,
                "exec" => {
                    let argv = [c"/absent-fixture".as_ptr(), std::ptr::null()];
                    libc::execv(argv[0], argv.as_ptr())
                }
                "network" => libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0),
                "read" => libc::open(c"/absent-fixture".as_ptr(), libc::O_RDONLY),
                _ => libc::open(c"/absent-fixture".as_ptr(), libc::O_WRONLY),
            };
            libc::_exit(1);
        }
    }
    for probe in [
        "read", "write", "network", "ipc", "signal", "stderr", "oversize", "memory", "exec",
    ] {
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "memory::formula::isolation::forbidden_syscalls_kill_the_worker",
            ])
            .env("JARVIS_TEST_FORMULA_PROBE", probe)
            .status()
            .unwrap();
        assert_eq!(status.signal(), Some(libc::SIGSYS));
    }
}
