use jarvis::storage::{SqliteStore, ToolProposal, PROPOSAL_TRANSPORT_MAX_BYTES};
use serde::{Deserialize, Serialize};
use std::{
    ffi::{OsStr, OsString},
    io::{Read, Write},
    os::unix::{
        fs::{MetadataExt, PermissionsExt},
        io::AsRawFd,
        net::{UnixListener, UnixStream},
        process::CommandExt,
    },
    path::Path,
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::{Duration, Instant},
};

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    command: String,
    task: String,
    resource: String,
    #[serde(default)]
    revision: Option<i64>,
}

fn exchange(stream: &mut UnixStream, request: &Request) -> Result<String, &'static str> {
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .map_err(|_| "socket_io")?;
    stream
        .set_write_timeout(Some(Duration::from_secs(1)))
        .map_err(|_| "socket_io")?;
    let encoded = serde_json::to_vec(request).map_err(|_| "socket_io")?;
    if encoded.len() > PROPOSAL_TRANSPORT_MAX_BYTES {
        return Err("daemon_request_failed");
    }
    stream.write_all(&encoded).map_err(|_| "socket_io")?;
    stream
        .shutdown(std::net::Shutdown::Write)
        .map_err(|_| "socket_io")?;
    let mut response = String::new();
    stream
        .take((PROPOSAL_TRANSPORT_MAX_BYTES + 1) as u64)
        .read_to_string(&mut response)
        .map_err(|_| "socket_io")?;
    if response == "error" || response.len() > PROPOSAL_TRANSPORT_MAX_BYTES {
        Err("daemon_request_failed")
    } else {
        Ok(response)
    }
}

fn proposal_request(
    path: &OsStr,
    command: &str,
    task: &str,
    resource: &str,
) -> Result<String, &'static str> {
    let mut stream = UnixStream::connect(path).map_err(|_| "socket_io")?;
    // Same-UID credentials constrain transport, not owner identity.
    if !peer_is_owner(&stream) {
        return Err("socket_io");
    }
    exchange(
        &mut stream,
        &Request {
            command: command.into(),
            task: task.into(),
            resource: resource.into(),
            revision: None,
        },
    )
}

pub fn get_proposal(path: &OsStr, id: &str) -> Result<ToolProposal, &'static str> {
    let response = proposal_request(path, "proposal_get", id, "")?;
    serde_json::from_str(&response).map_err(|_| "daemon_request_failed")
}

pub fn decide_proposal(
    path: &OsStr,
    proposal: &ToolProposal,
    approved: bool,
) -> Result<(), &'static str> {
    let snapshot = serde_json::to_string(proposal).map_err(|_| "agent_input")?;
    let response = proposal_request(
        path,
        if approved {
            "proposal_approve"
        } else {
            "proposal_deny"
        },
        &proposal.id,
        &snapshot,
    )
    .map_err(|_| "decision_unknown")?;
    if response == "ok" {
        Ok(())
    } else {
        Err("decision_unknown")
    }
}

// Same UID is a transport check only; it cannot authenticate the trusted owner.
pub(crate) fn peer_is_owner(stream: &UnixStream) -> bool {
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut cred as *mut _ as *mut _,
            &mut len,
        ) == 0
            && len as usize == std::mem::size_of::<libc::ucred>()
            && cred.uid == libc::geteuid()
    }
}

fn serve(mut stream: UnixStream, store: &mut SqliteStore) {
    if !peer_is_owner(&stream) {
        return;
    }
    let _ = stream.set_write_timeout(Some(Duration::from_millis(250)));
    let mut data = Vec::new();
    let deadline = Instant::now() + Duration::from_millis(250);
    let read = loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            break false;
        };
        if remaining.is_zero() || stream.set_read_timeout(Some(remaining)).is_err() {
            break false;
        }
        let mut buf = [0; 16 * 1024];
        match stream.read(&mut buf) {
            Ok(0) => break true,
            Ok(n) => {
                data.extend_from_slice(&buf[..n]);
                if data.len() > PROPOSAL_TRANSPORT_MAX_BYTES {
                    break false;
                }
            }
            Err(_) => break false,
        }
    };
    let response = if read && data.len() <= PROPOSAL_TRANSPORT_MAX_BYTES {
        serde_json::from_slice::<Request>(&data)
            .ok()
            .and_then(|r| match r.command.as_str() {
                "ping" if r.task.is_empty() && r.resource.is_empty() => Some("ok".into()),
                "status" if r.task.is_empty() && r.resource.is_empty() => store
                    .queue_status()
                    .ok()
                    .and_then(|status| serde_json::to_string(&status).ok()),
                "diagnose" if !r.task.is_empty() && r.resource.is_empty() => store
                    .queue_diagnose(&r.task)
                    .ok()
                    .flatten()
                    .and_then(|state| serde_json::to_string(&state).ok()),
                "inspect" if !r.task.is_empty() && r.resource.is_empty() => store
                    .queue_inspect(&r.task)
                    .ok()
                    .flatten()
                    .and_then(|state| serde_json::to_string(&state).ok()),
                "pause" | "resume" | "cancel" | "event" | "wait" if !r.task.is_empty() => {
                    r.revision.and_then(|revision| {
                        let result = match r.command.as_str() {
                            "pause" => store.queue_pause(&r.task, revision, &r.resource),
                            "resume" if r.resource.is_empty() => {
                                store.queue_resume(&r.task, revision)
                            }
                            "cancel" if r.resource.is_empty() => {
                                store.queue_cancel(&r.task, revision)
                            }
                            "wait" if !r.resource.is_empty() => {
                                store.queue_wait(&r.task, revision, &r.resource, None)
                            }
                            "event" if !r.resource.is_empty() => {
                                store.queue_signal(&r.task, revision, &r.resource)
                            }
                            _ => return None,
                        };
                        result.is_ok().then(|| "ok".into())
                    })
                }
                "enqueue" => (!r.task.is_empty()
                    && !r.resource.is_empty()
                    && store.enqueue_task(&r.task, &r.resource).is_ok())
                .then(|| "ok".into()),
                "proposal_get" if !r.task.is_empty() && r.resource.is_empty() => store
                    .tool_proposal(&r.task)
                    .ok()
                    .flatten()
                    .and_then(|p| serde_json::to_string(&p).ok()),
                "proposal_approve" | "proposal_deny" => {
                    serde_json::from_str::<ToolProposal>(&r.resource)
                        .ok()
                        .and_then(|p| {
                            (p.id == r.task
                                && store
                                    .decide_tool_proposal(&p, r.command == "proposal_approve")
                                    .is_ok())
                            .then(|| "ok".into())
                        })
                }
                _ => None,
            })
            .unwrap_or_else(|| "error".into())
    } else {
        "error".into()
    };
    let _ = stream.write_all(response.as_bytes());
}

pub fn run(args: Vec<OsString>) -> Result<(), &'static str> {
    if args.len() >= 4 && args[0] == "client" && args[1] == "--socket" {
        let mut stream = UnixStream::connect(&args[2]).map_err(|_| "socket_io")?;
        if !peer_is_owner(&stream) {
            return Err("socket_io");
        }
        let command = args[3].to_str().ok_or("invalid_arguments")?;
        let revision = if matches!(command, "pause" | "resume" | "cancel" | "event" | "wait") {
            Some(
                args.get(5)
                    .and_then(|v| v.to_str())
                    .ok_or("invalid_arguments")?
                    .parse::<i64>()
                    .map_err(|_| "invalid_arguments")?,
            )
        } else {
            None
        };
        let (task, resource) = match (command, args.len()) {
            ("ping", 4) => ("", ""),
            ("status", 4) => ("", ""),
            ("inspect" | "diagnose", 5) => (args[4].to_str().ok_or("invalid_arguments")?, ""),
            ("resume" | "cancel", 6) => (args[4].to_str().ok_or("invalid_arguments")?, ""),
            ("pause" | "event" | "wait", 7) => (
                args[4].to_str().ok_or("invalid_arguments")?,
                args[6].to_str().ok_or("invalid_arguments")?,
            ),
            ("enqueue", 6) => (
                args[4].to_str().ok_or("invalid_arguments")?,
                args[5].to_str().ok_or("invalid_arguments")?,
            ),
            _ => return Err("invalid_arguments"),
        };
        let response = exchange(
            &mut stream,
            &Request {
                command: command.into(),
                task: task.into(),
                resource: resource.into(),
                revision,
            },
        )?;
        if matches!(command, "status" | "inspect" | "diagnose") {
            println!("{response}");
            return Ok(());
        }
        return if response == "ok" {
            Ok(())
        } else {
            Err("daemon_request_failed")
        };
    }
    if args.len() != 5 || args[0] != "daemon" || args[1] != "--config" || args[3] != "--socket" {
        return Err("invalid_arguments");
    }
    let config = crate::worker::config(&args[2])?;
    let mut store = SqliteStore::open(&config.store).map_err(|_| "agent_storage")?;
    let path = Path::new(&args[4]);
    let parent = path.parent().ok_or("socket_directory")?;
    let metadata = std::fs::symlink_metadata(parent).map_err(|_| "socket_directory")?;
    if !metadata.is_dir()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
    {
        return Err("socket_directory");
    }
    let stopped = Arc::new(AtomicBool::new(false));
    signal_hook::flag::register(libc::SIGTERM, Arc::clone(&stopped)).map_err(|_| "agent_signal")?;
    signal_hook::flag::register(libc::SIGINT, Arc::clone(&stopped)).map_err(|_| "agent_signal")?;
    // Never unlink an existing path: an operator must inspect a stale socket after a crash.
    let listener = UnixListener::bind(path).map_err(|_| "socket_bind")?;
    let result = (|| {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .map_err(|_| "socket_bind")?;
        listener.set_nonblocking(true).map_err(|_| "socket_bind")?;
        let mut children: Vec<(
            std::process::Child,
            std::os::unix::net::UnixDatagram,
            Option<jarvis::storage::WorkerClaim>,
        )> = Vec::new();
        let mut next = Instant::now();
        let mut next_idle = next;
        let mut retry_after = Instant::now();
        let mut previous_queued = 0;
        let loop_result = (|| {
            while !stopped.load(Ordering::Relaxed) {
                let mut i = 0;
                while i < children.len() {
                    if children[i]
                        .0
                        .try_wait()
                        .map_err(|_| "worker_failed")?
                        .is_some()
                    {
                        if children[i].2.is_none() {
                            let mut message = [0; 65536];
                            if let Ok(n) = children[i].1.recv(&mut message) {
                                children[i].2 = serde_json::from_slice(&message[..n]).ok();
                            }
                        }
                        if children[i].2.is_none() {
                            // ponytail: global retry delay caps churn; use per-entry scheduling if throughput matters.
                            retry_after = Instant::now() + Duration::from_secs(2);
                        }
                        if let Some(claim) = &children[i].2 {
                            match store.recover_exited_worker(claim) {
                                Err(jarvis::storage::StorageError::Busy) => {
                                    i += 1;
                                    continue;
                                }
                                Err(_) => return Err("agent_storage"),
                                Ok(_) => {}
                            }
                        }
                        children.swap_remove(i);
                    } else {
                        i += 1;
                    }
                }
                if Instant::now() >= next {
                    let scheduling = (|| {
                        let capacity = store.task_capacity()?;
                        let queued = store
                            .queue_status()?
                            .into_iter()
                            .find(|(state, _)| state == "queued")
                            .map_or(0, |(_, count)| count as usize);
                        Ok::<_, jarvis::storage::StorageError>((capacity, queued))
                    })();
                    let (capacity, queued) = match scheduling {
                        Ok(values) => values,
                        Err(jarvis::storage::StorageError::Busy) => {
                            next = Instant::now() + Duration::from_millis(500);
                            continue;
                        }
                        Err(_) => return Err("agent_storage"),
                    };
                    if queued > previous_queued {
                        retry_after = Instant::now();
                    }
                    previous_queued = queued;
                    // ponytail: at most 16 starts per poll; raise if measured ramp-up is too slow.
                    let target = if config.proactive
                        && children.is_empty()
                        && queued == 0
                        && Instant::now() >= next_idle
                    {
                        next_idle = Instant::now() + Duration::from_secs(15);
                        capacity.min(1)
                    } else if Instant::now() >= retry_after {
                        capacity.min(children.len() + queued.min(16))
                    } else {
                        children.len()
                    };
                    while children.len() < target && !stopped.load(Ordering::Relaxed) {
                        use std::os::fd::AsRawFd;
                        let (receiver, sender) = std::os::unix::net::UnixDatagram::pair()
                            .map_err(|_| "worker_failed")?;
                        receiver
                            .set_nonblocking(true)
                            .map_err(|_| "worker_failed")?;
                        let fd = sender.as_raw_fd();
                        let parent = std::process::id();
                        let mut command =
                            Command::new(std::env::current_exe().map_err(|_| "worker_failed")?);
                        // A killed daemon cannot reap children; prevent orphaned workers.
                        unsafe {
                            command.pre_exec(move || {
                                if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                                    return Err(std::io::Error::last_os_error());
                                }
                                if libc::getppid() != parent as libc::pid_t {
                                    return Err(std::io::Error::other("daemon exited"));
                                }
                                if libc::fcntl(fd, libc::F_SETFD, 0) < 0 {
                                    return Err(std::io::Error::last_os_error());
                                }
                                Ok(())
                            });
                        }
                        let child = command
                            .args(["worker", "--once", "--config"])
                            .arg(&args[2])
                            .arg("--supervised")
                            .env("JARVIS_CLAIM_FD", fd.to_string())
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            // ponytail: repeated invalid entries log each poll; add rate limiting if noisy.
                            .stderr(Stdio::inherit())
                            .spawn()
                            .map_err(|_| "worker_failed")?;
                        children.push((child, receiver, None));
                    }
                    next = Instant::now() + Duration::from_millis(500);
                }
                match listener.accept() {
                    Ok((stream, _)) => serve(stream, &mut store),
                    Err(e)
                        if matches!(
                            e.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::Interrupted
                        ) =>
                    {
                        std::thread::sleep(Duration::from_millis(20))
                    }
                    Err(_) => return Err("socket_io"),
                }
            }
            Ok(())
        })();
        for (worker, _, _) in &mut children {
            if matches!(worker.try_wait(), Ok(None)) {
                unsafe {
                    libc::kill(worker.id() as i32, libc::SIGTERM);
                }
            }
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        for (mut worker, _, _) in children {
            while matches!(worker.try_wait(), Ok(None)) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(20));
            }
            if !matches!(worker.try_wait(), Ok(Some(_))) {
                let _ = worker.kill();
                let _ = worker.wait();
            }
        }
        loop_result
    })();
    drop(listener);
    let _ = std::fs::remove_file(path);
    result
}
