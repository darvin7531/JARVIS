//! Stateless integer programs. No host calls, branches, dynamic allocation or ambient input.
use super::*;

pub(super) mod delegated;
mod isolation;
pub(super) mod manifest;
pub(super) use isolation::run_cancellable;
pub(crate) use isolation::worker;

const MAX_BYTES: usize = 1024;
const MAX_INSTRUCTIONS: usize = 64;
const STACK: usize = 16;

pub(crate) fn sandbox_available() -> bool {
    matches!(run("x 1 add", 1), Ok(2))
}

pub(super) fn run(source: &str, x: i64) -> Result<i64> {
    isolation::run(source, x).map_err(|error| match error {
        Error::Chat("formula_input") => DENIED,
        _ => Error::Chat("formula_worker_failed"),
    })
}

// This postprocessor sees one independently verified public integer, not a broker handle.
pub(crate) fn measure(
    root: &Path,
    host: &str,
    hash: &str,
    reading: &str,
    expected: i64,
    cancelled: &std::sync::atomic::AtomicBool,
    expires: std::time::SystemTime,
) -> Result<Option<i64>> {
    let x = reading.parse().map_err(|_| DENIED)?;
    let mut db = open(root, false)?;
    let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let bundle = skills::active(&tx, host, hash)?;
    if bundle.manifest.is_none() {
        return Err(DENIED);
    }
    let result = run_cancellable(bundle.source()?, x, || {
        if cancelled.load(std::sync::atomic::Ordering::Relaxed)
            || std::time::SystemTime::now() >= expires
        {
            return Err(DENIED);
        }
        Ok(())
    });
    let value = match result {
        Ok(n) if n == expected => Some(n),
        Ok(_) | Err(Error::Chat("formula_worker_failed")) => {
            quarantine(&tx, host, hash)?;
            None
        }
        Err(error) => return Err(error),
    };
    tx.commit()?;
    Ok(value)
}

pub(super) fn quarantine(db: &Connection, host: &str, hash: &str) -> Result<()> {
    if db.execute(
        "UPDATE bundles SET state='quarantined' WHERE host=? AND digest=? AND state='active'",
        params![host, hash],
    )? != 1
    {
        return Err(DENIED);
    }
    Ok(())
}

fn evaluate(source: &str, x: i64) -> Result<i64> {
    if source.len() > MAX_BYTES {
        return Err(DENIED);
    }
    let mut stack = [0_i64; STACK];
    let mut depth = 0;
    for (pc, token) in source.split_ascii_whitespace().enumerate() {
        if pc >= MAX_INSTRUCTIONS {
            return Err(DENIED);
        }
        match token {
            "add" | "sub" | "mul" if depth >= 2 => {
                depth -= 1;
                let (a, b) = (stack[depth - 1], stack[depth]);
                stack[depth - 1] = match token {
                    "add" => a.checked_add(b),
                    "sub" => a.checked_sub(b),
                    _ => a.checked_mul(b),
                }
                .ok_or(DENIED)?;
            }
            _ if depth < stack.len() => {
                stack[depth] = if token == "x" {
                    x
                } else {
                    token.parse().map_err(|_| DENIED)?
                };
                depth += 1;
            }
            _ => return Err(DENIED),
        }
    }
    (depth == 1).then_some(stack[0]).ok_or(DENIED)
}

pub(super) fn verify(
    db: &Connection,
    hash: &str,
    bundle: &skills::Bundle,
    cases: &[(i64, i64)],
) -> Result<Value> {
    let source = bundle.source()?;
    if !(2..=64).contains(&cases.len()) || cases.iter().all(|c| c.0 == cases[0].0) {
        return Err(DENIED);
    }
    for &(x, expected) in cases {
        if run(source, x)? != expected {
            return Err(DENIED);
        }
    }
    let vectors = serde_json::to_string(cases).map_err(|_| DENIED)?;
    let evidence = digest(&vectors);
    if let Some(binding) = bundle.manifest.as_ref().and_then(|m| m.delegated.as_ref()) {
        if binding.checks_sha256 != evidence {
            return Err(DENIED);
        }
    }
    // A legacy draft may predate the checks table.
    manifest::init(db)?;
    if bundle.manifest.is_some() {
        manifest::record(db, hash, &vectors)?;
    }
    db.execute(
        "INSERT INTO formula_checks VALUES(?,?) ON CONFLICT(digest) DO UPDATE SET evidence=excluded.evidence",
        params![hash, evidence],
    )?;
    if db.execute(
        "UPDATE bundles SET state='tested' WHERE digest=? AND state IN ('draft','quarantined')",
        [hash],
    )? != 1
    {
        return Err(DENIED);
    }
    Ok(json!({"state":"tested","digest":hash,"checks_sha256":evidence}))
}
