//! FIFO per identity. No transaction spans a transport call; sequence and generation
//! fence late completions after cancellation, expiry, or owner revocation.
use super::*;
use rusqlite::{params, OptionalExtension, TransactionBehavior};

fn open(root: &Path) -> Result<Connection> {
    let db = database(root, "nodes.sqlite3")?;
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS nodes(
           id TEXT PRIMARY KEY, generation INTEGER NOT NULL, binding TEXT NOT NULL,
           revoked INTEGER NOT NULL, seen INTEGER, error TEXT);
         CREATE TABLE IF NOT EXISTS commands(
           seq INTEGER PRIMARY KEY AUTOINCREMENT, node TEXT NOT NULL REFERENCES nodes(id),
           generation INTEGER NOT NULL, capability TEXT NOT NULL, nonce TEXT NOT NULL,
           queued INTEGER NOT NULL, expires INTEGER NOT NULL, state TEXT NOT NULL,
           observed INTEGER, value INTEGER);
         CREATE INDEX IF NOT EXISTS fifo ON commands(node,generation,seq);",
    )
    .map_err(|_| STORAGE)?;
    Ok(db)
}

fn authorized(db: &Connection, root: &Path, id: &str) -> Result<(Enrollment, i64)> {
    let policy = enrollment(root, id)?;
    let binding = serde_json::to_string(&policy).map_err(|_| DENIED)?;
    let generation = db
        .query_row(
            "SELECT generation FROM nodes WHERE id=? AND revoked=0 AND binding=?",
            params![id, binding],
            |r| r.get(0),
        )
        .map_err(|_| DENIED)?;
    Ok((policy, generation))
}

fn expire(db: &Connection, id: &str, at: i64) -> Result<()> {
    db.execute(
        "UPDATE commands SET state='expired' WHERE node=? AND state='queued' AND expires<=?",
        params![id, at],
    )
    .map_err(|_| STORAGE)?;
    Ok(())
}

fn status(db: &Connection, id: &str, at: i64) -> Result<Value> {
    let (generation, revoked, seen, error): (i64, bool, Option<i64>, Option<String>) = db
        .query_row(
            "SELECT generation,revoked,seen,error FROM nodes WHERE id=?",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .map_err(|_| DENIED)?;
    let connected =
        !revoked && error.is_none() && seen.is_some_and(|t| (0..60_000).contains(&(at - t)));
    let mut statement = db
        .prepare(
            "SELECT seq,capability,state,queued,expires,observed,value FROM commands
         WHERE node=? AND generation=? ORDER BY seq",
        )
        .map_err(|_| STORAGE)?;
    let rows = statement
        .query_map(params![id, generation], |r| {
            Ok(
                json!({"sequence":r.get::<_,i64>(0)?,"capability":r.get::<_,String>(1)?,
            "state":r.get::<_,String>(2)?,"queued_ms":r.get::<_,i64>(3)?,
            "expires_ms":r.get::<_,i64>(4)?,"observed_ms":r.get::<_,Option<i64>>(5)?,
            "value":r.get::<_,Option<i64>>(6)?}),
            )
        })
        .map_err(|_| STORAGE)?;
    let commands = rows
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(|_| STORAGE)?;
    Ok(
        json!({"id":id,"generation":generation,"revoked":revoked,"connected":connected,
        "last_seen_ms":seen,"error":error,"commands":commands}),
    )
}

fn capability(s: &str) -> Result<Capability> {
    match s {
        "heartbeat" => Ok(Capability::Heartbeat),
        "memory_available_kib" => Ok(Capability::MemoryAvailableKib),
        _ => Err(DENIED),
    }
}

// World reads the latest admitted sample. Polling the view never contacts a node
// and must not extend the lifetime of a cached observation.
pub(crate) fn observation(root: &Path, id: &str, cap: Capability) -> Result<Option<(u64, u64)>> {
    if !valid_id(id) {
        return Err(DENIED);
    }
    let path = root.join("nodes.sqlite3");
    file(&path)?;
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| STORAGE)?;
    db.execute_batch("PRAGMA trusted_schema=OFF;")
        .map_err(|_| STORAGE)?;
    let (target, generation) = authorized(&db, root, id)?;
    if !target.capabilities.contains(&cap) {
        return Err(DENIED);
    }
    let name = match cap {
        Capability::Heartbeat => "heartbeat",
        Capability::MemoryAvailableKib => "memory_available_kib",
    };
    let value: Option<(i64, i64)> = db
        .query_row(
            "SELECT c.observed,c.value FROM commands c JOIN nodes n ON c.node=n.id
         WHERE n.id=? AND n.revoked=0 AND c.generation=n.generation AND n.generation=?
         AND n.error IS NULL AND c.capability=? AND c.state='done' ORDER BY c.seq DESC LIMIT 1",
            params![id, generation, name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()
        .map_err(|_| STORAGE)?;
    Ok(value.map(|(at, metric)| (at as u64, metric as u64)))
}

fn queue(db: &Connection, root: &Path, id: &str, name: &str, ttl: &str, at: i64) -> Result<i64> {
    let (target, generation) = authorized(db, root, id)?;
    if !target.capabilities.contains(&capability(name)?) {
        return Err(DENIED);
    }
    let ttl: i64 = ttl.parse().map_err(|_| DENIED)?;
    if !(1..=60_000).contains(&ttl) {
        return Err(DENIED);
    }
    let changed = db
        .execute(
            "INSERT INTO commands(node,generation,capability,nonce,queued,expires,state)
         SELECT ?,?,?,lower(hex(randomblob(16))),?,?,'queued'
         WHERE (SELECT count(*) FROM commands WHERE node=? AND state='queued')<16",
            params![id, generation, name, at, at + ttl, id],
        )
        .map_err(|_| STORAGE)?;
    if changed == 0 {
        return Err("node_queue_full");
    }
    let sequence = db.last_insert_rowid();
    db.execute(
        "DELETE FROM commands WHERE node=? AND state!='queued' AND seq NOT IN
         (SELECT seq FROM commands WHERE node=? ORDER BY seq DESC LIMIT 64)",
        [id, id],
    )
    .map_err(|_| STORAGE)?;
    Ok(sequence)
}

fn pending(db: &Connection, root: &Path, id: &str, generation: i64, sequence: i64) -> Result<()> {
    if authorized(db, root, id)?.1 != generation {
        return Err(DENIED);
    }
    let active: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM commands WHERE seq=? AND state='queued')",
            [sequence],
            |r| r.get(0),
        )
        .map_err(|_| STORAGE)?;
    active.then_some(()).ok_or(DENIED)
}

pub(crate) fn panel_read(root: &Path, id: &str, name: &str) -> Result<Value> {
    if !valid_id(id) {
        return Err(DENIED);
    }
    sync(&mut open(root)?, root, id, Some(name))
}

fn sync(db: &mut Connection, root: &Path, id: &str, read: Option<&str>) -> Result<Value> {
    let (target, generation) = authorized(db, root, id)?;
    let lock = create(&root.join(format!("{id}.sync.lock")))?;
    lock.try_lock().map_err(|_| "node_busy")?;
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORAGE)?;
    let at = now()? as i64;
    expire(&tx, id, at)?;
    // Admission and FIFO selection share one write transaction. Never drain an older read.
    let expected = if let Some(name) = read {
        if !matches!(target.transport, Transport::Ssh(_)) {
            return Err(DENIED);
        }
        Some(queue(&tx, root, id, name, "30000", at)?)
    } else {
        None
    };
    let row = tx
        .query_row(
            "SELECT seq,capability,nonce,queued,expires FROM commands
         WHERE node=? AND generation=? AND state='queued' ORDER BY seq LIMIT 1",
            params![id, generation],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            },
        )
        .optional()
        .map_err(|_| STORAGE)?;
    let Some((sequence, name, nonce, queued, expires)) = row else {
        if read.is_some() {
            return Err(DENIED);
        }
        tx.commit().map_err(|_| STORAGE)?;
        return Err("node_empty");
    };
    if expected.is_some_and(|seq| seq != sequence) {
        return Err("node_busy");
    }
    let capability = capability(&name)?;
    if !target.capabilities.contains(&capability) || authorized(&tx, root, id)?.1 != generation {
        return Err(DENIED);
    }
    let request = Request {
        version: target.version,
        id: id.into(),
        role: target.role,
        capability,
        sequence,
        expires_ms: expires as u64,
        nonce,
    };
    if read.is_some() {
        crate::panel::node_allowed(root)?;
    }
    tx.commit().map_err(|_| STORAGE)?;
    let result = exchange(root, &target, &request, || {
        pending(db, root, id, generation, sequence)
    });
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORAGE)?;
    pending(&tx, root, id, generation, sequence)?;
    let at = now()? as i64;
    let result = match result {
        _ if at >= expires => Err(TIMEOUT),
        Ok(r) if r.observed_ms < queued as u64 => Err(DENIED),
        other => other,
    };
    let report = match result {
        Ok(response) => {
            tx.execute(
                "UPDATE commands SET state='done',observed=?,value=? WHERE seq=?",
                params![response.observed_ms as i64, response.value as i64, sequence],
            )
            .map_err(|_| STORAGE)?;
            tx.execute(
                "UPDATE nodes SET seen=?,error=NULL WHERE id=?",
                params![at, id],
            )
            .map_err(|_| STORAGE)?;
            if read.is_some() {
                Ok(json!({"id":id,"capability":name,"value":response.value}))
            } else {
                Ok(json!({"sequence":sequence,"state":"done"}))
            }
        }
        Err(error) => {
            expire(&tx, id, at)?;
            tx.execute("UPDATE nodes SET error=? WHERE id=?", [error, id])
                .map_err(|_| STORAGE)?;
            Err(error)
        }
    };
    tx.commit().map_err(|_| STORAGE)?;
    report
}

pub(super) fn command(root: &Path, op: &str, id: &str, args: &[&str]) -> Result<Value> {
    let mut db = open(root)?;
    if op == "sync" && args.is_empty() {
        return sync(&mut db, root, id, None);
    }
    let tx = db
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(|_| STORAGE)?;
    let at = now()? as i64;
    expire(&tx, id, at)?;
    let reply = match (op, args) {
        ("enroll", []) => {
            let target = enrollment(root, id)?;
            let binding = serde_json::to_string(&target).map_err(|_| DENIED)?;
            let changed = tx.execute(
                "INSERT INTO nodes(id,generation,binding,revoked)
                 SELECT ?1,1,?2,0 WHERE (SELECT count(*) FROM nodes)<64 OR EXISTS(SELECT 1 FROM nodes WHERE id=?1)
                 ON CONFLICT(id) DO UPDATE SET generation=generation+1,binding=excluded.binding,
                 revoked=0,seen=NULL,error=NULL WHERE revoked=1",
                params![id,binding],
            ).map_err(|_| STORAGE)?;
            if changed != 1 {
                return Err(DENIED);
            }
            json!({"enrolled":id})
        }
        ("revoke", []) => {
            let changed = tx
                .execute("UPDATE nodes SET revoked=1,seen=NULL WHERE id=?", [id])
                .map_err(|_| STORAGE)?;
            if changed != 1 {
                return Err(DENIED);
            }
            tx.execute(
                "UPDATE commands SET state='revoked' WHERE node=? AND state='queued'",
                [id],
            )
            .map_err(|_| STORAGE)?;
            json!({"revoked":id})
        }
        ("queue", [name, ttl]) => {
            let sequence = queue(&tx, root, id, name, ttl, at)?;
            json!({"sequence":sequence,"state":"queued"})
        }
        ("cancel", [seq]) => {
            let seq: i64 = seq.parse().map_err(|_| DENIED)?;
            let changed = tx.execute(
                "UPDATE commands SET state='cancelled' WHERE node=? AND seq=? AND state='queued'",
                params![id, seq],
            ).map_err(|_| STORAGE)?;
            if changed != 1 {
                return Err(DENIED);
            }
            json!({"cancelled":seq})
        }
        ("status", []) => status(&tx, id, at)?,
        _ => return Err("invalid_arguments"),
    };
    tx.commit().map_err(|_| STORAGE)?;
    Ok(reply)
}
