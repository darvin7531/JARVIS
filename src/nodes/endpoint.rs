use super::{
    database, now, profile, Capability, Request, Response, Result, DENIED, STORAGE, TIMEOUT,
};
use rusqlite::{OptionalExtension, TransactionBehavior};
use std::{
    io::{self, Read, Write},
    path::Path,
    sync::mpsc,
    thread,
    time::Duration,
};

const MAX_FRAME: usize = 4096;
const UNAVAILABLE: &str = "node_unavailable";

fn authorize(root: &Path, request: &Request) -> Result<()> {
    let local = profile(root)?;
    let at = now()?;
    if request.version != local.version
        || request.id != local.id
        || request.role != local.role
        || !local.capabilities.contains(&request.capability)
        || request.expires_ms <= at
        || request.expires_ms > at.saturating_add(60_000)
    {
        return Err(DENIED);
    }
    Ok(())
}

pub(super) fn handle(root: &Path, request: &[u8]) -> Result<Vec<u8>> {
    if request.len() > MAX_FRAME
        || request.contains(&b'\n')
        || !request.trim_ascii_start().starts_with(b"{")
    {
        return Err(DENIED);
    }
    let request: Request = serde_json::from_slice(request).map_err(|_| DENIED)?;
    if request.sequence <= 0
        || request.nonce.len() != 32
        || !request
            .nonce
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(DENIED);
    }
    authorize(root, &request)?;
    let mut db = database(root, "endpoint.sqlite3")?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORAGE)?;
    authorize(root, &request)?;
    // The response contains the full request; one slot orders both transports across restarts.
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS latest (
            id INTEGER PRIMARY KEY CHECK(id=1), response BLOB NOT NULL);",
    )
    .map_err(|_| STORAGE)?;
    let stored: Option<Vec<u8>> = tx
        .query_row("SELECT response FROM latest WHERE id=1", [], |r| r.get(0))
        .optional()
        .map_err(|_| STORAGE)?;
    if let Some(bytes) = stored {
        let last: Response = serde_json::from_slice(&bytes).map_err(|_| STORAGE)?;
        if last.request == request {
            tx.commit().map_err(|_| STORAGE)?;
            authorize(root, &request)?;
            return Ok(bytes);
        }
        if request.sequence <= last.request.sequence {
            return Err(DENIED);
        }
    }
    let value = match request.capability {
        Capability::Heartbeat => 1,
        Capability::MemoryAvailableKib => crate::world::available_kib().ok_or(UNAVAILABLE)?,
    };
    let response = Response {
        request,
        value,
        observed_ms: now()?,
    };
    let bytes = serde_json::to_vec(&response).map_err(|_| STORAGE)?;
    tx.execute("INSERT OR REPLACE INTO latest VALUES(1,?)", [&bytes])
        .map_err(|_| STORAGE)?;
    authorize(root, &response.request)?;
    tx.commit().map_err(|_| STORAGE)?;
    authorize(root, &response.request)?;
    Ok(bytes)
}

fn read_frame() -> Result<Vec<u8>> {
    let mut input = io::stdin().lock();
    let mut frame = [0; MAX_FRAME + 1];
    let mut used = 0;
    while used < frame.len() {
        let size = input.read(&mut frame[used..]).map_err(|_| UNAVAILABLE)?;
        if size == 0 {
            break;
        }
        let end = used + size;
        if frame[used..end].contains(&b'\n') {
            return frame[..end]
                .strip_suffix(b"\n")
                .map(<[u8]>::to_vec)
                .ok_or(DENIED);
        }
        used = end;
    }
    Err(DENIED)
}

pub(super) fn stdio(root: &Path) -> Result<()> {
    // Only the one-shot CLI reads stdin. A stalled reader cannot dispatch after timeout.
    let (send, receive) = mpsc::channel();
    thread::Builder::new()
        .spawn(move || {
            let _ = send.send(read_frame());
        })
        .map_err(|_| UNAVAILABLE)?;
    let frame = receive
        .recv_timeout(Duration::from_secs(2))
        .map_err(|_| TIMEOUT)??;
    let mut response = handle(root, &frame)?;
    response.push(b'\n');
    io::stdout().write_all(&response).map_err(|_| UNAVAILABLE)
}
