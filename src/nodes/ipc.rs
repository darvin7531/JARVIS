use super::{endpoint, Result, DENIED, TIMEOUT};
use crate::daemon::peer_is_owner;
use std::{
    fs,
    io::{self, ErrorKind, Read, Write},
    net::Shutdown,
    os::unix::{
        ffi::OsStrExt,
        fs::{FileTypeExt, MetadataExt},
        io::FromRawFd,
        net::{UnixListener, UnixStream},
    },
    path::Path,
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

const OFFLINE: &str = "node_offline";
const MAX_FRAME: usize = 4096;

fn owner(path: &Path) -> Result<fs::Metadata> {
    let meta = path.symlink_metadata().map_err(|e| match e.kind() {
        ErrorKind::NotFound => OFFLINE,
        _ => DENIED,
    })?;
    if meta.uid() != unsafe { libc::geteuid() } {
        return Err(DENIED);
    }
    Ok(meta)
}

fn directory(root: &Path) -> Result<()> {
    let meta = owner(root)?;
    if !meta.is_dir() || meta.mode() & 0o7777 != 0o700 {
        return Err(DENIED);
    }
    Ok(())
}

fn private_socket(path: &Path) -> Result<(u64, u64)> {
    directory(path.parent().ok_or(DENIED)?)?;
    let meta = owner(path)?;
    if !meta.file_type().is_socket() || meta.mode() & 0o7777 != 0o600 {
        return Err(DENIED);
    }
    Ok((meta.dev(), meta.ino()))
}

fn until<T>(deadline: Instant, mut operation: impl FnMut() -> io::Result<T>) -> Result<T> {
    while Instant::now() < deadline {
        match operation() {
            Ok(value) => return Ok(value),
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == ErrorKind::WouldBlock => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                thread::sleep(Duration::from_millis(5).min(remaining));
            }
            Err(_) => return Err(OFFLINE),
        }
    }
    Err(TIMEOUT)
}

fn connect(path: &Path, deadline: Instant) -> Result<UnixStream> {
    let bytes = path.as_os_str().as_bytes();
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.is_empty() || bytes.len() >= addr.sun_path.len() || bytes.contains(&0) {
        return Err(DENIED);
    }
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (dst, src) in addr.sun_path.iter_mut().zip(bytes) {
        *dst = *src as libc::c_char;
    }
    // Linux AF_UNIX returns EAGAIN on a full backlog, not a pending connect.
    until(deadline, || {
        let flags = libc::SOCK_STREAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK;
        let fd = unsafe { libc::socket(libc::AF_UNIX, flags, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let stream = unsafe { UnixStream::from_raw_fd(fd) };
        let len = std::mem::size_of_val(&addr) as libc::socklen_t;
        if unsafe { libc::connect(fd, std::ptr::addr_of!(addr).cast(), len) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(stream)
    })
}

fn send(mut stream: &UnixStream, body: &[u8], deadline: Instant) -> Result<()> {
    if body.is_empty() || body.len() > MAX_FRAME || body.contains(&b'\n') {
        return Err(DENIED);
    }
    let mut frame = body.to_vec();
    frame.push(b'\n');
    let mut pending = frame.as_slice();
    while !pending.is_empty() {
        let n = until(deadline, || stream.write(pending))?;
        if n == 0 {
            return Err(OFFLINE);
        }
        pending = &pending[n..];
    }
    stream.shutdown(Shutdown::Write).map_err(|_| OFFLINE)
}

fn receive(mut stream: &UnixStream, deadline: Instant) -> Result<Vec<u8>> {
    let mut frame = [0; MAX_FRAME + 2];
    let mut used = 0;
    while used <= MAX_FRAME {
        let n = until(deadline, || stream.read(&mut frame[used..]))?;
        if n == 0 {
            return Err(DENIED);
        }
        let end = used + n;
        if let Some(pos) = frame[used..end].iter().position(|&b| b == b'\n') {
            let len = used + pos;
            if len == 0 || len > MAX_FRAME || len + 1 != end {
                return Err(DENIED);
            }
            return Ok(frame[..len].to_vec());
        }
        used = end;
    }
    Err(DENIED)
}

pub(super) fn exchange(
    path: &Path,
    request: &[u8],
    deadline: Instant,
    before_send: impl FnOnce() -> Result<()>,
) -> Result<Vec<u8>> {
    let original = private_socket(path)?;
    let stream = connect(path, deadline)?;
    if !peer_is_owner(&stream) || private_socket(path)? != original {
        return Err(DENIED);
    }
    // The listener backlog may have held us past an owner cancellation.
    before_send()?;
    send(&stream, request, deadline)?;
    receive(&stream, deadline)
}

pub(super) fn serve(root: &Path) -> Result<()> {
    directory(root)?;
    let path = root.join("node.sock");
    // The single-threaded serve-once CLI must publish the socket already private.
    let mask = unsafe { libc::umask(0o177) };
    let listener = UnixListener::bind(&path);
    unsafe { libc::umask(mask) };
    let listener = listener.map_err(|_| OFFLINE)?;
    let bound = owner(&path)?;
    if !bound.file_type().is_socket() {
        return Err(DENIED);
    }
    let original = (bound.dev(), bound.ino());
    let result = (|| {
        if bound.mode() & 0o7777 != 0o600 {
            return Err(DENIED);
        }
        listener.set_nonblocking(true).map_err(|_| OFFLINE)?;
        let accept_by = Instant::now() + Duration::from_secs(5);
        let (stream, _) = until(accept_by, || listener.accept())?;
        let deadline = Instant::now() + Duration::from_secs(2);
        if !peer_is_owner(&stream) {
            return Err(DENIED);
        }
        stream.set_nonblocking(true).map_err(|_| OFFLINE)?;
        let request = receive(&stream, deadline)?;
        if private_socket(&path)? != original {
            return Err(DENIED);
        }
        // Keep the socket here: a blocked endpoint must never send a late response.
        let (tx, rx) = mpsc::channel();
        let root = root.to_owned();
        thread::Builder::new()
            .spawn(move || {
                if Instant::now() < deadline {
                    let _ = tx.send(endpoint::handle(&root, &request));
                }
            })
            .map_err(|_| OFFLINE)?;
        let response = rx
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| TIMEOUT)??;
        send(&stream, &response, deadline)
    })();
    if owner(&path).is_ok_and(|m| m.file_type().is_socket() && (m.dev(), m.ino()) == original) {
        fs::remove_file(path).map_err(|_| OFFLINE)?;
    }
    result
}
