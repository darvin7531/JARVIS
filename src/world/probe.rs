use super::{Reading, State};
use std::{
    fs::File,
    io::{ErrorKind, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    time::{Duration, Instant},
};

fn available_kb(info: &str) -> Option<u64> {
    let mut fields = info
        .lines()
        .find_map(|line| line.strip_prefix("MemAvailable:"))?
        .split_ascii_whitespace();
    let value = fields.next()?.parse().ok()?;
    (fields.next() == Some("kB") && fields.next().is_none()).then_some(value)
}

pub(super) fn linux() -> Reading {
    let mut info = String::new();
    let metric = File::open("/proc/meminfo")
        .and_then(|file| file.take(16384).read_to_string(&mut info))
        .ok()
        .and_then(|_| available_kb(&info));
    Reading {
        state: if metric.is_some() {
            State::Up
        } else {
            State::Unknown
        },
        metric,
    }
}

pub(super) fn http(port: u16) -> Reading {
    // Leave room for the kernel to round socket timeouts up to a clock tick.
    let deadline = Instant::now() + Duration::from_millis(450);
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let remaining = deadline.saturating_duration_since(Instant::now());
    let (state, metric) = match TcpStream::connect_timeout(&addr, remaining) {
        Ok(mut socket) => {
            let metric = health_status(&mut socket, addr, deadline);
            let state = match metric {
                Some(200) => State::Up,
                Some(500..=599) => State::Down,
                _ => State::Unknown,
            };
            (state, metric)
        }
        Err(e) if e.kind() == ErrorKind::ConnectionRefused => (State::Down, None),
        Err(_) => (State::Unknown, None),
    };
    Reading { state, metric }
}

fn health_status(socket: &mut TcpStream, addr: SocketAddr, deadline: Instant) -> Option<u64> {
    let request = format!("GET /health HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n");
    let mut pending = request.as_bytes();
    while !pending.is_empty() {
        socket
            .set_write_timeout(Some(deadline.checked_duration_since(Instant::now())?))
            .ok()?;
        let written = socket.write(pending).ok()?;
        if written == 0 {
            return None;
        }
        pending = &pending[written..];
    }

    let mut buf = [0; 8192];
    let mut used: usize = 0;
    while used < buf.len() {
        socket
            .set_read_timeout(Some(deadline.checked_duration_since(Instant::now())?))
            .ok()?;
        let read = socket.read(&mut buf[used..]).ok()?;
        if read == 0 || Instant::now() >= deadline {
            return None;
        }
        let start = used.saturating_sub(3);
        used += read;
        if let Some(end) = buf[start..used].windows(4).position(|w| w == b"\r\n\r\n") {
            return parse_status(&buf[..start + end]);
        }
    }
    None
}

fn parse_status(head: &[u8]) -> Option<u64> {
    let mut lines = std::str::from_utf8(head).ok()?.split("\r\n");
    let mut status = lines.next()?.splitn(3, ' ');
    if !matches!(status.next()?, "HTTP/1.0" | "HTTP/1.1") {
        return None;
    }
    let code = status.next()?;
    if code.len() != 3 || !valid_text(status.next()?) {
        return None;
    }
    let code = code.parse().ok()?;
    let mut framed = false;
    for line in lines {
        let (name, value) = line.split_once(':')?;
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
            || !valid_text(value)
        {
            return None;
        }
        let length = name.eq_ignore_ascii_case("content-length");
        if length || name.eq_ignore_ascii_case("transfer-encoding") {
            let value = value.trim_matches([' ', '\t']);
            let invalid_length = length && !value.bytes().all(|b| b.is_ascii_digit());
            if framed || value.is_empty() || invalid_length {
                return None;
            }
            framed = true;
        }
    }
    (100..=599).contains(&code).then_some(code)
}

fn valid_text(value: &str) -> bool {
    value.bytes().all(|b| b == b'\t' || !b.is_ascii_control())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn available_memory_requires_the_exact_field_and_unit() {
        let info = "MemFree: 12 kB\nMemAvailable:    345 kB\nCached: 456 kB\n";
        assert_eq!(available_kb(info), Some(345));
        assert_eq!(available_kb("MemAvailable: 0 kB\n"), Some(0));
        for bad in [
            "MemFree: 123 kB\n",
            "MemAvailable: 123 MB\n",
            "MemAvailable: 123 kB extra\n",
            "MemAvailable: -5 kB\n",
            "MemAvailable: 18446744073709551616 kB\n",
        ] {
            assert_eq!(available_kb(bad), None);
        }
    }
}
