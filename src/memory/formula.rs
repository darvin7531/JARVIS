//! Stateless integer programs. No host calls, branches, dynamic allocation or ambient input.
use super::*;

mod isolation;
pub(crate) use isolation::worker;

pub(super) fn run(source: &str, x: i64) -> Result<i64> {
    isolation::run(source, x).map_err(|error| match error {
        Error::Chat("formula_input") => DENIED,
        _ => Error::Chat("formula_worker_failed"),
    })
}

pub(super) fn quarantine(db: &Connection, host: &str, hash: &str) -> Result<()> {
    if db.execute(
        "UPDATE bundles SET state='quarantined' WHERE host=? AND digest=? AND state='active'",
        params![host, hash],
    )? != 1
    {
        return Err(DENIED);
    }
    audit_failure(db, host, &format!("quarantined:{hash}"))
}

fn evaluate(source: &str, x: i64) -> Result<i64> {
    if source.len() > 1024 {
        return Err(DENIED);
    }
    let mut stack = [0_i64; 16];
    let mut depth = 0;
    for (pc, token) in source.split_ascii_whitespace().enumerate() {
        if pc >= 64 {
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

pub(super) fn verify(db: &Connection, hash: &str, source: &str, tests: &str) -> Result<Value> {
    let cases: Vec<(i64, i64)> = input(Path::new(tests))?;
    if !(2..=64).contains(&cases.len()) || cases.iter().all(|c| c.0 == cases[0].0) {
        return Err(DENIED);
    }
    for &(x, expected) in &cases {
        if run(source, x)? != expected {
            return Err(DENIED);
        }
    }
    let evidence = digest(serde_json::to_vec(&cases).map_err(|_| DENIED)?);
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS formula_checks(digest TEXT PRIMARY KEY, evidence TEXT NOT NULL)",
    )?;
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
