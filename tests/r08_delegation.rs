#![cfg(all(target_os = "linux", target_arch = "x86_64"))]

use serde_json::{json, Value};
use std::fs;
use std::io::Read;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// Stop the real sandbox at its result write. No pause switch in the production binary.
struct Run {
    owner: Child,
    worker: i32,
}

impl Drop for Run {
    fn drop(&mut self) {
        let _ = self.owner.kill();
        if self.worker > 0 {
            unsafe {
                libc::kill(self.worker, libc::SIGKILL);
                libc::waitpid(self.worker, std::ptr::null_mut(), libc::__WALL);
            }
        }
        let _ = self.owner.wait();
    }
}

fn trace(pid: i32, request: libc::c_uint, data: usize) {
    // SAFETY: only our own traced subprocesses; output pointers outlive ptrace.
    let result = unsafe { libc::ptrace(request, pid, 0_usize, data) };
    if result != 0 {
        panic!("ptrace {request}: {}", std::io::Error::last_os_error());
    }
}

fn event(pid: i32, until: Instant) -> i32 {
    loop {
        let mut status = 0;
        let got = unsafe { libc::waitpid(pid, &mut status, libc::__WALL | libc::WNOHANG) };
        assert!(Instant::now() < until, "no timely process event for {pid}");
        if got == pid {
            return status;
        }
        assert_eq!(got, 0, "waitpid: {}", std::io::Error::last_os_error());
        std::thread::yield_now();
    }
}

fn stop_at_result(mut command: Command) -> Run {
    unsafe {
        command.pre_exec(|| {
            // Deliberately pass a non-CLOEXEC descriptor through the CLI.
            if libc::dup2(2, 42) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::ptrace(libc::PTRACE_TRACEME, 0, 0_usize, 0_usize) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let mut run = Run {
        owner: command.stdout(Stdio::piped()).spawn().unwrap(),
        worker: 0,
    };
    let owner = run.owner.id() as i32;
    let until = Instant::now() + Duration::from_secs(5);
    assert!(libc::WIFSTOPPED(event(owner, until)));
    let flags = libc::PTRACE_O_TRACEFORK | libc::PTRACE_O_TRACEVFORK;
    trace(owner, libc::PTRACE_SETOPTIONS, flags as usize);
    trace(owner, libc::PTRACE_CONT, 0);
    assert!(matches!(
        event(owner, until) >> 16,
        libc::PTRACE_EVENT_FORK | libc::PTRACE_EVENT_VFORK
    ));
    let mut pid = 0_usize;
    let dest = std::ptr::addr_of_mut!(pid) as usize;
    trace(owner, libc::PTRACE_GETEVENTMSG, dest);
    run.worker = pid as i32;
    trace(owner, libc::PTRACE_DETACH, 0);
    assert!(libc::WIFSTOPPED(event(run.worker, until)));
    let flags = libc::PTRACE_O_TRACESYSGOOD as usize;
    trace(run.worker, libc::PTRACE_SETOPTIONS, flags);
    loop {
        trace(run.worker, libc::PTRACE_SYSCALL, 0);
        let status = event(run.worker, until);
        assert!(libc::WIFSTOPPED(status), "worker exited: {status}");
        if libc::WSTOPSIG(status) != (libc::SIGTRAP | 0x80) {
            continue;
        }
        let mut regs = std::mem::MaybeUninit::<libc::user_regs_struct>::uninit();
        trace(run.worker, libc::PTRACE_GETREGS, regs.as_mut_ptr() as usize);
        // SAFETY: successful GETREGS filled the x86-64 register set.
        let regs = unsafe { regs.assume_init() };
        if regs.orig_rax == libc::SYS_write as u64 && regs.rdi == 1 {
            assert_eq!(regs.rax as i64, -i64::from(libc::ENOSYS));
            assert_eq!(regs.rdx, 8);
            return run;
        }
    }
}

#[test]
fn revocation_and_deadline_kill_running_workers_without_refunds() {
    let root = std::env::temp_dir().join(format!("jarvis-revoke-{}", std::process::id()));
    let command = |action: &str, args: &[&str]| {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_jarvis"));
        cmd.args(["memory", action]).arg(&root).args(args);
        cmd
    };
    let call = |action: &str, args: &[&str]| {
        let out = command(action, args).output().unwrap();
        assert!(out.status.success(), "{action} {args:?} {out:?}");
        if out.stdout.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&out.stdout).unwrap()
        }
    };
    call("init", &[]);
    call("alias", &["alpha", "lab"]);
    let file = root.join("public.json");
    let path = file.to_str().unwrap();
    let manifest = json!({"plugin":"formula-v1",
        "SKILL.md":"---\nname: ticks\ndescription: Count seconds\n---\nx 3 mul"});
    fs::write(path, manifest.to_string()).unwrap();
    let draft = call("draft", &["lab", path]);
    let hash = draft["digest"].as_str().unwrap();
    fs::write(path, "[[0,0],[4,12]]").unwrap();
    call("test", &["lab", hash, path]);
    call("approve", &["lab", hash]);
    call("activate", &["lab", hash]);
    let grant = ["lab", "grant", hash, "delegate-public"];
    call("delegate", &grant);
    let now = || SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let db = rusqlite::Connection::open(root.join("memory.sqlite3")).unwrap();
    for id in [
        "job", "plan", "deadline", "busy", "crash", "ungrant", "revoke",
    ] {
        let deadline = if id == "deadline" {
            // Start near a whole second so the real deadline precedes the 2s watchdog.
            let phase = now().subsec_millis();
            if phase > 100 {
                std::thread::sleep(Duration::from_millis(1000 - u64::from(phase)));
            }
            now().as_secs() + 1
        } else {
            now().as_secs() + 60
        };
        let plan = json!({"id":id,"digest":hash,"calls":2,"deadline":deadline,
            "jobs":{"a":[3,9],"b":[4,12]}});
        fs::write(path, plan.to_string()).unwrap();
        call("delegate", &["lab", "plan", path]);
        let args = ["lab", "run", id, "a"];
        let start = Instant::now();
        let mut run = stop_at_result(command("delegate", &args));
        let pending = call("delegate", &["lab", "show", id]);
        assert_eq!(pending["charged"], 1);
        assert_eq!(pending["jobs"][0]["state"], "pending");
        let pid = run.worker;
        let files = fs::read_dir(format!("/proc/{pid}/fd")).unwrap();
        assert_eq!(files.count(), 3);
        let limits = fs::read_to_string(format!("/proc/{pid}/limits")).unwrap();
        for (resource, cap) in [("Max cpu time", "2"), ("Max address space", "67108864")] {
            let line = limits.lines().find(|l| l.starts_with(resource)).unwrap();
            let mut fields = line[resource.len()..].split_whitespace();
            assert_eq!(fields.next(), Some(cap));
            assert_eq!(fields.next(), Some(cap));
        }
        match id {
            "busy" => db.execute_batch("BEGIN EXCLUSIVE").unwrap(),
            "crash" => run.owner.kill().unwrap(),
            "job" => {
                call("delegate", &["lab", "cancel", id, "a"]);
            }
            "plan" => {
                call("delegate", &["lab", "cancel", id]);
            }
            "ungrant" => {
                call("delegate", &["lab", "ungrant", hash, "delegate-public"]);
            }
            "revoke" => {
                call("revoke", &["lab", hash]);
            }
            "deadline" => (),
            _ => unreachable!(),
        }
        let status = event(pid, start + Duration::from_millis(1750));
        assert!(libc::WIFSIGNALED(status));
        run.worker = 0;
        assert_eq!(libc::WTERMSIG(status), libc::SIGKILL);
        if id == "deadline" {
            assert!(now().as_secs() >= deadline);
        } else if id == "busy" {
            db.execute_batch("ROLLBACK").unwrap();
        }
        assert!(!run.owner.wait().unwrap().success());
        let mut output = Vec::new();
        let mut stdout = run.owner.stdout.take().unwrap();
        stdout.read_to_end(&mut output).unwrap();
        assert!(output.is_empty());
        if id != "crash" {
            assert!(!std::path::Path::new(&format!("/proc/{pid}")).exists());
        }
        if id == "ungrant" {
            call("delegate", &grant);
        }
        let state = match id {
            "deadline" => "BLOCKED",
            "crash" | "busy" => "pending",
            _ => "cancelled",
        };
        // Inspect before `show`, which also settles expired claims.
        let saved: String = db
            .query_row(
                "SELECT state FROM delegated_job WHERE parent=? AND job='a' AND result IS NULL",
                [id],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(saved, state);
        let report = call("delegate", &["lab", "show", id]);
        assert_eq!(report["jobs"][0]["state"], state);
        assert!(report["jobs"][0]["value"].is_null());
        assert_eq!(report["charged"], 1);
        assert!(!command("delegate", &args)
            .output()
            .unwrap()
            .status
            .success());
        if state == "pending" {
            call("delegate", &["lab", "cancel", id]);
        } else if id == "job" {
            let sibling = call("delegate", &["lab", "run", id, "b"]);
            assert_eq!(sibling["verdict"], "PASS");
        } else {
            assert_eq!(report["jobs"][1]["state"], state);
        }
    }
    drop(db);
    fs::remove_dir_all(root).unwrap();
}
