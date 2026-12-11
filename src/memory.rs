use crate::{open_config, Error, MAX_CONFIG_BYTES};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use std::ffi::OsString;
use std::io::{self, Read, Write};

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Note {
    host: String,
    classification: String,
    source: String,
    observed_at: i64,
    expires_at: i64,
    text: String,
}

pub fn run(args: impl Iterator<Item = OsString>) -> Result<(), Error> {
    let args: Vec<_> = args.collect();
    let [action, path, host, query] = args.as_slice() else {
        return Err(Error::InvalidArguments);
    };
    let host = host.to_str().ok_or(Error::InvalidArguments)?;
    let query = query.to_str().ok_or(Error::InvalidArguments)?.trim();
    if action != "search" || host.trim().is_empty() || query.is_empty() || query.len() > 256 {
        return Err(Error::InvalidArguments);
    }
    let mut bytes = Vec::new();
    open_config(path)
        .and_then(|file| file.take(MAX_CONFIG_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|_| Error::InvalidConfig)?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(Error::InvalidConfig);
    }
    let notes: Vec<Note> = serde_json::from_slice(&bytes).map_err(|_| Error::InvalidConfig)?;
    let hits = search(&notes, host, query).map_err(|_| Error::Chat("memory_search_failed"))?;
    serde_json::to_writer(io::stdout(), &hits).map_err(|_| Error::OutputFailed)?;
    writeln!(io::stdout()).map_err(|_| Error::OutputFailed)
}

fn search<'a>(notes: &'a [Note], host: &str, query: &str) -> rusqlite::Result<Vec<&'a Note>> {
    // ponytail: rebuild for bounded owner files; persist only if the workspace outgrows them.
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE VIRTUAL TABLE notes USING fts5(text)")?;
    let now: i64 = db.query_row("SELECT unixepoch()", [], |row| row.get(0))?;
    for (id, note) in notes.iter().enumerate() {
        if note.host == host
            && note.classification == "public"
            && !note.source.trim().is_empty()
            && note.observed_at > 0
            && note.observed_at <= now
            && now < note.expires_at
        {
            db.execute(
                "INSERT INTO notes(rowid,text) VALUES (?1,?2)",
                params![id as i64, note.text],
            )?;
        }
    }
    let phrase = format!("\"{}\"", query.replace('"', "\"\""));
    let mut stmt =
        db.prepare("SELECT rowid FROM notes WHERE notes MATCH ? ORDER BY rank,rowid LIMIT 8")?;
    let rows = stmt.query_map([phrase], |row| Ok(&notes[row.get::<_, i64>(0)? as usize]))?;
    rows.collect()
}
