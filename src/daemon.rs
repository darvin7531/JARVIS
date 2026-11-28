use jarvis::storage::SqliteStore;
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsString,
    io::{Read, Write},
    os::unix::{
        fs::{MetadataExt, PermissionsExt},
        io::AsRawFd,
        net::{UnixListener, UnixStream},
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
}

fn exchange(stream: &mut UnixStream, request: &Request) -> Result<(), &'static str> {
    stream
        .set_read_timeout(Some(Duration::from_secs(1)))
        .map_err(|_| "socket_io")?;
    stream
        .set_write_timeout(Some(Duration::from_secs(1)))
        .map_err(|_| "socket_io")?;
    serde_json::to_writer(&mut *stream, request).map_err(|_| "socket_io")?;
    stream
        .shutdown(std::net::Shutdown::Write)
        .map_err(|_| "socket_io")?;
    let mut response = String::new();
    stream
        .take(128)
        .read_to_string(&mut response)
        .map_err(|_| "socket_io")?;
    if response == "ok" {
        Ok(())
    } else {
        Err("daemon_request_failed")
    }
}

fn peer_is_owner(stream: &UnixStream) -> bool {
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
        let mut buf = [0; 1024];
        match stream.read(&mut buf) {
            Ok(0) => break true,
            Ok(n) => {
                data.extend_from_slice(&buf[..n]);
                if data.len() > 4096 {
                    break false;
                }
            }
            Err(_) => break false,
        }
    };
    let ok = read
        && data.len() <= 4096
        && serde_json::from_slice::<Request>(&data).is_ok_and(|r| match r.command.as_str() {
            "ping" => r.task.is_empty() && r.resource.is_empty(),
            "enqueue" => {
                !r.task.is_empty()
                    && !r.resource.is_empty()
                    && store.enqueue_task(&r.task, &r.resource).is_ok()
            }
            _ => false,
        });
    let _ = stream.write_all(if ok { b"ok" } else { b"error" });
}

pub fn run(args: Vec<OsString>) -> Result<(), &'static str> {
    if args.len() >= 4 && args[0] == "client" && args[1] == "--socket" {
        let mut stream = UnixStream::connect(&args[2]).map_err(|_| "socket_io")?;
        let command = args[3].to_str().ok_or("invalid_arguments")?;
        let (task, resource) = match (command, args.len()) {
            ("ping", 4) => ("", ""),
            ("enqueue", 6) => (
                args[4].to_str().ok_or("invalid_arguments")?,
                args[5].to_str().ok_or("invalid_arguments")?,
            ),
            _ => return Err("invalid_arguments"),
        };
        return exchange(
            &mut stream,
            &Request {
                command: command.into(),
                task: task.into(),
                resource: resource.into(),
            },
        );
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
        let mut child: Option<std::process::Child> = None;
        let mut next = Instant::now();
        let loop_result = (|| {
            while !stopped.load(Ordering::Relaxed) {
                if let Some(worker) = child.as_mut() {
                    if worker.try_wait().map_err(|_| "worker_failed")?.is_some() {
                        child = None;
                        next = Instant::now() + Duration::from_millis(500);
                    }
                }
                if child.is_none() && Instant::now() >= next {
                    child = Some(
                        Command::new(std::env::current_exe().map_err(|_| "worker_failed")?)
                            .args(["worker", "--once", "--config"])
                            .arg(&args[2])
                            .stdin(Stdio::null())
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .spawn()
                            .map_err(|_| "worker_failed")?,
                    );
                }
                match listener.accept() {
                    Ok((stream, _)) => serve(stream, &mut store),
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(20))
                    }
                    Err(_) => return Err("socket_io"),
                }
            }
            Ok(())
        })();
        if let Some(mut worker) = child {
            unsafe {
                libc::kill(worker.id() as i32, libc::SIGTERM);
            }
            let deadline = Instant::now() + Duration::from_secs(2);
            while worker.try_wait().map_err(|_| "worker_failed")?.is_none()
                && Instant::now() < deadline
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            if worker.try_wait().map_err(|_| "worker_failed")?.is_none() {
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
