//! One owner-initiated local exchange. Only the marker is untrusted client input.
mod desktop;
mod geometry;
#[cfg(test)]
mod tests;

use desktop::Desktop;
use geometry::{Highlight, Scene};
use serde_json::json;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, &'static str>;
const TTL: Duration = Duration::from_secs(12);
const STALE: &str = "screen_stale";
const INVALID: &str = "screen_invalid";
const OFFLINE: &str = "screen_unavailable";
const PIPE: &str = "screen_pipe_required";

fn pipe(fd: u8) -> Result<File> {
    let path = format!("/proc/self/fd/{fd}");
    let target = fs::read_link(&path).map_err(|_| PIPE)?;
    let bytes = target.as_os_str().as_encoded_bytes();
    if !bytes.starts_with(b"pipe:[") {
        return Err(PIPE);
    }
    // Reopen rather than changing status flags shared with the caller.
    File::options()
        .read(fd == 0)
        .write(fd == 1)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| PIPE)
}

fn transfer(
    start: Instant,
    fd: i32,
    events: i16,
    mut operation: impl FnMut() -> io::Result<usize>,
) -> Result<usize> {
    let mut poll = libc::pollfd {
        fd,
        events,
        revents: 0,
    };
    while start.elapsed() < TTL {
        match operation() {
            Ok(n) => return Ok(n),
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                // A fixed delay per pipe buffer would consume the TTL on large frames.
                if unsafe { libc::poll(&mut poll, 1, 100) } < 0 {
                    return Err("screen_io");
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err("screen_io"),
        }
    }
    Err(STALE)
}

fn send(out: &mut File, mut bytes: &[u8], start: Instant) -> Result<()> {
    while !bytes.is_empty() {
        let n = transfer(start, out.as_raw_fd(), libc::POLLOUT, || out.write(bytes))?;
        if n == 0 {
            return Err("screen_io");
        }
        bytes = &bytes[n..];
    }
    Ok(())
}

fn receive(mut input: File, start: Instant) -> Result<Highlight> {
    let mut buffer = [0; 1025];
    let mut used = 0;
    while used < buffer.len() {
        let n = transfer(start, input.as_raw_fd(), libc::POLLIN, || {
            input.read(&mut buffer[used..])
        })?;
        if n == 0 {
            let data = &buffer[..used];
            if !data.trim_ascii_start().starts_with(b"{") {
                return Err(INVALID);
            }
            return serde_json::from_slice(data).map_err(|_| INVALID);
        }
        used += n;
    }
    Err(INVALID)
}

pub(crate) fn run(args: Vec<OsString>) -> Result<()> {
    let [op, allow, rest @ ..] = args.as_slice() else {
        return Err("screen_denied");
    };
    if op != "once" || allow != "--allow-capture" {
        return Err("screen_denied");
    }
    let input = match rest {
        [] => None,
        [show] if show == "--allow-highlight" => Some(pipe(0)?),
        _ => return Err("screen_denied"),
    };
    let mut out = pipe(1)?;
    if unsafe { libc::prctl(libc::PR_SET_DUMPABLE, 0) } != 0 {
        return Err(OFFLINE);
    }
    let desktop = Desktop::open()?;
    let scene = desktop.scene()?;
    let mut layer = desktop.layer(&scene)?;
    layer.notice()?;
    let start = Instant::now();
    let png = desktop.capture(&scene, start)?;
    let mut random = [0; 16];
    File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut random))
        .map_err(|_| OFFLINE)?;
    let id = format!("{:032x}", u128::from_le_bytes(random));
    let header = json!({
        "frame_id":id,"monitor_id":scene.window.monitor,"scale":scene.output().scale,
        "transform":scene.output().transform,"origin":scene.window.at,
        "width":scene.window.size[0],"height":scene.window.size[1],
        "cursor":scene.cursor_in_frame(),"png_bytes":png.len()
    });
    send(&mut out, format!("{header}\n").as_bytes(), start)?;
    send(&mut out, &png, start)?;
    if let Some(input) = input {
        let mark = receive(input, start)?;
        let rect = scene.place(&mark, &id)?;
        scene.check(&desktop.scene()?, start.elapsed())?;
        layer.notice()?;
        let check = desktop.capture(&scene, start)?;
        if check != png || start.elapsed() + Duration::from_secs(2) >= TTL {
            return Err(STALE);
        }
        drop(check);
        drop(png);
        layer.show(&desktop, &scene, rect, &mark.label, start)?;
    }
    Ok(())
}
