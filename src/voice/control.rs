use super::*;
use std::io::Write;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::net::{UnixListener, UnixStream};

fn owner(stream: &UnixStream) -> Result<()> {
    if !crate::daemon::peer_is_owner(stream) {
        return Err(DENIED);
    }
    let bound = Some(Duration::from_millis(100));
    stream.set_read_timeout(bound).map_err(|_| IO)?;
    stream.set_write_timeout(bound).map_err(|_| IO)
}

pub(super) fn send(root: &Path, action: &str, args: &[OsString]) -> Result<()> {
    let expected = match args {
        [] => "",
        [id] if id.len() == 16 => id.to_str().ok_or(DENIED)?,
        _ => return Err("invalid_arguments"),
    };
    let mut stream = UnixStream::connect(root.join("voice.sock")).map_err(|_| "voice_idle")?;
    owner(&stream)?;
    write!(stream, "{action} {expected}").map_err(|_| IO)?;
    stream.shutdown(std::net::Shutdown::Write).map_err(|_| IO)?;
    let mut answer = String::new();
    stream
        .take(257)
        .read_to_string(&mut answer)
        .map_err(|_| IO)?;
    if answer.is_empty() || answer.len() > 256 {
        return Err("voice_stale");
    }
    let response: serde_json::Value = serde_json::from_str(&answer).map_err(|_| IO)?;
    writeln!(std::io::stdout().lock(), "{response}").map_err(|_| IO)
}

fn apply(turn: &Turn<'_>, mut stream: UnixStream) -> Result<()> {
    owner(&stream)?;
    let mut command = String::new();
    (&stream)
        .take(32)
        .read_to_string(&mut command)
        .map_err(|_| IO)?;
    let (action, expected) = command.split_once(' ').ok_or(DENIED)?;
    if !expected.is_empty() && expected != turn.id {
        return Err(DENIED);
    }
    match action {
        "cancel" => turn.cancelled.store(true, Ordering::Release),
        "release" => turn.released.store(true, Ordering::Release),
        "pause" => turn.paused.store(true, Ordering::Release),
        "resume" => turn.paused.store(false, Ordering::Release),
        "status" => (),
        _ => return Err(DENIED),
    }
    let status = json!({"turn_id":turn.id,"paused":turn.paused.load(Ordering::Acquire),
        "released":turn.released.load(Ordering::Acquire),"cancelled":turn.cancelled.load(Ordering::Acquire)});
    writeln!(stream, "{status}").map_err(|_| IO)
}

pub(super) fn with_socket(turn: &Turn<'_>, run: impl FnOnce() -> Result<()>) -> Result<()> {
    let path = turn.root.join("voice.sock");
    // The exclusive foreground lease is already held, so only a crash can leave this socket.
    if let Ok(meta) = path.symlink_metadata() {
        if !meta.file_type().is_socket() || meta.uid() != unsafe { libc::geteuid() } {
            return Err(DENIED);
        }
        std::fs::remove_file(&path).map_err(|_| IO)?;
    }
    let mask = unsafe { libc::umask(0o177) };
    let listener = UnixListener::bind(&path);
    unsafe { libc::umask(mask) };
    let listener = listener.map_err(|_| IO)?;
    let bound = path.symlink_metadata().map_err(|_| IO)?;
    listener.set_nonblocking(true).map_err(|_| IO)?;
    let result = std::thread::scope(|scope| {
        scope.spawn(|| {
            while !turn.done.load(Ordering::Acquire) {
                if turn.start.elapsed() >= Duration::from_secs(180) {
                    turn.cancelled.store(true, Ordering::Release);
                }
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = apply(turn, stream);
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(10));
                    }
                    Err(_) => {
                        turn.cancelled.store(true, Ordering::Release);
                        break;
                    }
                }
            }
        });
        let result = run();
        turn.done.store(true, Ordering::Release);
        result
    });
    if path
        .symlink_metadata()
        .is_ok_and(|m| (m.dev(), m.ino()) == (bound.dev(), bound.ino()))
    {
        std::fs::remove_file(path).map_err(|_| IO)?;
    }
    result
}
