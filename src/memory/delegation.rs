//! One-level, public, stateless analysis. A child receives one scalar, never the plan.
use super::*;
use rusqlite::TransactionBehavior::Immediate;
use std::collections::BTreeMap;
use std::time::Duration;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    id: String,
    digest: String,
    deadline: i64,
    calls: u8,
    #[serde(default = "public")]
    data_class: Classification,
    #[serde(default = "analyst")]
    role: String,
    jobs: BTreeMap<String, (i64, i64)>,
}

fn public() -> Classification {
    Classification::Public
}

fn analyst() -> String {
    "analyst-v1".into()
}

fn valid(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

// Only unclaimed jobs compete for quota. An in-flight job already paid for its slot.
fn settle(db: &Connection, host: &str, id: &str) -> Result<()> {
    db.execute(
        "UPDATE delegated_job SET state='BLOCKED' WHERE host=?1 AND parent=?2
         AND state IN ('ready','pending') AND EXISTS (
           SELECT 1 FROM delegation WHERE host=?1 AND id=?2 AND
           (deadline<=unixepoch() OR (delegated_job.state='ready' AND charged>=calls)))",
        params![host, id],
    )?;
    Ok(())
}

pub(super) fn manage(db: &mut Connection, alias: &str, args: &[&str]) -> Result<Value> {
    let tx = db.transaction_with_behavior(Immediate)?;
    let host = canonical(&tx, alias)?;
    let upgrading: bool = tx.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='delegation_grant')",
        [],
        |r| r.get(0),
    )?;
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS delegation(
           host TEXT, id TEXT, digest TEXT, deadline INTEGER, calls INTEGER,
           charged INTEGER DEFAULT 0, cancelled INTEGER DEFAULT 0, PRIMARY KEY(host,id));
         CREATE TABLE IF NOT EXISTS delegated_job(
           host TEXT, parent TEXT, job TEXT, input INTEGER, expected INTEGER,
           state TEXT DEFAULT 'ready', result INTEGER, PRIMARY KEY(host,parent,job));
         CREATE TABLE IF NOT EXISTS delegation_grant(
           host TEXT, digest TEXT, checks TEXT NOT NULL, PRIMARY KEY(host,digest));
         CREATE TRIGGER IF NOT EXISTS retire_grant AFTER UPDATE OF state ON bundles
         WHEN OLD.state='active' AND NEW.state!='active' BEGIN
           DELETE FROM delegation_grant WHERE host=OLD.host AND digest=OLD.digest;
         END;
         CREATE TRIGGER IF NOT EXISTS cancel_grant AFTER DELETE ON delegation_grant BEGIN
           UPDATE delegation SET cancelled=1 WHERE host=OLD.host AND digest=OLD.digest;
           UPDATE delegated_job SET state='cancelled' WHERE host=OLD.host
             AND parent IN (SELECT id FROM delegation WHERE host=OLD.host AND digest=OLD.digest)
             AND state IN ('ready','pending');
         END;",
    )?;
    if tx.prepare("SELECT role FROM delegation").is_err() {
        tx.execute_batch(
            "ALTER TABLE delegation ADD COLUMN role TEXT NOT NULL DEFAULT 'analyst-v1';
             ALTER TABLE delegation ADD COLUMN checks TEXT;",
        )?;
    }
    if upgrading {
        tx.execute_batch(
            "UPDATE delegation SET cancelled=1 WHERE EXISTS (
               SELECT 1 FROM delegated_job WHERE host=delegation.host AND parent=delegation.id
               AND state IN ('ready','pending'));
             UPDATE delegated_job SET state='cancelled' WHERE state IN ('ready','pending');
             DROP TRIGGER IF EXISTS retire_delegations;",
        )?;
    }
    let result = match args {
        ["grant", hash, "delegate-public"] => {
            skills::active(&tx, &host, hash)?.source()?;
            if tx.execute(
                "INSERT INTO delegation_grant SELECT ?,digest,evidence FROM formula_checks WHERE digest=?",
                params![host, hash],
            )? != 1
            {
                return Err(DENIED);
            }
            json!({"digest":hash,"granted":"delegate-public"})
        }
        ["ungrant", hash, "delegate-public"] => {
            if tx.execute(
                "DELETE FROM delegation_grant WHERE host=? AND digest=?",
                params![host, hash],
            )? != 1
            {
                return Err(DENIED);
            }
            json!({"digest":hash,"removed":"delegate-public"})
        }
        ["plan", path] => {
            let plan: Plan = input(Path::new(path))?;
            if plan.data_class != Classification::Public
                || !valid(&plan.id)
                || plan.deadline <= now(&tx)?
                || plan.calls == 0
                || !matches!(plan.role.as_str(), "analyst-v1" | "verifier-v1")
                || (plan.role == "verifier-v1" && plan.calls != 1)
                || usize::from(plan.calls) > plan.jobs.len()
                || plan.jobs.len() > 64
                || !plan.jobs.keys().all(|id| valid(id))
            {
                return Err(DENIED);
            }
            skills::active(&tx, &host, &plan.digest)?.source()?;
            let checks: String = tx.query_row(
                "SELECT checks FROM delegation_grant WHERE host=? AND digest=?",
                params![host, plan.digest],
                |r| r.get(0),
            )?;
            tx.execute(
                "INSERT INTO delegation(host,id,digest,deadline,calls,role,checks)
                 VALUES(?,?,?,?,?,?,?)",
                params![
                    host,
                    plan.id,
                    plan.digest,
                    plan.deadline,
                    plan.calls,
                    plan.role,
                    checks
                ],
            )?;
            for (id, (x, expected)) in plan.jobs {
                tx.execute(
                    "INSERT INTO delegated_job(host,parent,job,input,expected) VALUES(?,?,?,?,?)",
                    params![host, plan.id, id, x, expected],
                )?;
            }
            json!({"parent":plan.id,"calls":plan.calls,"digest":plan.digest,
                "role":plan.role,"checks_sha256":checks})
        }
        ["cancel", id, job] => {
            settle(&tx, &host, id)?;
            if tx.execute(
                "UPDATE delegated_job SET state='cancelled' WHERE host=? AND parent=? AND job=?
                 AND state IN ('ready','pending')",
                params![host, id, job],
            )? != 1
            {
                return Err(DENIED);
            }
            json!({"parent":id,"job":job,"cancelled":true})
        }
        ["cancel", id] => {
            settle(&tx, &host, id)?;
            if tx.execute(
                "UPDATE delegation SET cancelled=1 WHERE host=? AND id=?",
                params![host, id],
            )? != 1
            {
                return Err(DENIED);
            }
            tx.execute(
                "UPDATE delegated_job SET state='cancelled' WHERE host=? AND parent=?
                 AND state IN ('ready','pending')",
                params![host, id],
            )?;
            json!({"cancelled":true})
        }
        ["show", id] => {
            settle(&tx, &host, id)?;
            let mut view = tx.query_row(
                "SELECT digest,calls,charged,cancelled,deadline,role,checks FROM delegation WHERE host=? AND id=?",
                params![host, id],
                |r| Ok(json!({"digest":r.get::<_,String>(0)?,"calls":r.get::<_,i64>(1)?,
                    "charged":r.get::<_,i64>(2)?,"cancelled":r.get::<_,bool>(3)?,
                    "deadline":r.get::<_,i64>(4)?,"role":r.get::<_,String>(5)?,
                    "checks_sha256":r.get::<_,Option<String>>(6)?})),
            )?;
            let mut stmt = tx.prepare(
                "SELECT job,state,result FROM delegated_job WHERE host=? AND parent=? ORDER BY job",
            )?;
            let jobs = stmt.query_map(params![host, id], |r| {
                Ok(
                    json!({"job":r.get::<_,String>(0)?,"state":r.get::<_,String>(1)?,
                    "value":r.get::<_,Option<i64>>(2)?}),
                )
            })?;
            view["jobs"] = json!(jobs.collect::<rusqlite::Result<Vec<_>>>()?);
            view
        }
        ["run", id, job] => {
            let claim = tx.query_row(
                "SELECT d.digest,j.input,j.expected,d.role,d.checks FROM delegation d JOIN delegated_job j
                 ON d.host=j.host AND d.id=j.parent JOIN delegation_grant g
                 ON g.host=d.host AND g.digest=d.digest AND g.checks=d.checks
                 WHERE d.host=? AND d.id=? AND j.job=?
                 AND (d.role='analyst-v1' OR (d.role='verifier-v1' AND d.calls=1))
                 AND j.state='ready' AND d.cancelled=0 AND d.deadline>unixepoch() AND d.charged<d.calls",
                params![host, id, job],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            );
            let (hash, x, expected, role, checks): (String, i64, i64, String, Option<String>) =
                claim.optional()?.ok_or(DENIED)?;
            let bundle = skills::active(&tx, &host, &hash)?;
            let source = bundle.source()?;
            tx.execute(
                "UPDATE delegation SET charged=charged+1 WHERE host=? AND id=?",
                params![host, id],
            )?;
            tx.execute(
                "UPDATE delegated_job SET state='pending' WHERE host=? AND parent=? AND job=?",
                params![host, id, job],
            )?;
            settle(&tx, &host, id)?;
            if !tx.query_row(
                "SELECT state='pending' FROM delegated_job WHERE host=? AND parent=? AND job=?",
                params![host, id, job],
                |r| r.get::<_, bool>(0),
            )? {
                tx.commit()?;
                return Err(DENIED);
            }
            tx.commit()?;
            // End each read before polling again: the revoker needs to commit between polls.
            let mut watch = db.prepare(
                "SELECT 1 FROM delegated_job j JOIN delegation d ON d.host=j.host AND d.id=j.parent
                 JOIN delegation_grant g ON g.host=d.host AND g.digest=d.digest AND g.checks=d.checks
                 JOIN bundles b ON b.host=d.host AND b.digest=d.digest
                 WHERE j.host=? AND j.parent=? AND j.job=? AND j.state='pending'
                 AND d.digest=? AND d.checks=? AND d.cancelled=0 AND d.deadline>unixepoch()
                 AND b.state='active'",
            )?;
            let busy_ms: u32 = db.query_row("PRAGMA busy_timeout", [], |r| r.get(0))?;
            db.busy_timeout(Duration::from_millis(25))?;
            let execution = formula::run_cancellable(source, x, || {
                if watch.exists(params![host, id, job, hash, checks])? {
                    Ok(())
                } else {
                    Err(DENIED)
                }
            });
            drop(watch);
            db.busy_timeout(Duration::from_millis(busy_ms.into()))?;
            let crashed = matches!(execution, Err(Error::Chat("formula_worker_failed")));
            let tx = db.transaction_with_behavior(Immediate)?;
            let value = match execution {
                Ok(n) => Some(n),
                Err(Error::Chat("formula_worker_failed" | "formula_input")) => None,
                Err(error) => {
                    settle(&tx, &host, id)?;
                    tx.commit()?;
                    return Err(error);
                }
            };
            let verdict = match value {
                Some(n) if n == expected => "PASS",
                Some(_) => "REWORK",
                None => "INCONCLUSIVE",
            };
            let value = value.filter(|_| role == "analyst-v1");
            if tx.execute(
                "UPDATE delegated_job SET state=?,result=? WHERE host=? AND parent=? AND job=?
                 AND state='pending' AND EXISTS(SELECT 1 FROM delegation d JOIN bundles b
                 ON b.host=d.host AND b.digest=d.digest JOIN delegation_grant g
                 ON g.host=d.host AND g.digest=d.digest AND g.checks=d.checks
                 WHERE d.host=? AND d.id=? AND d.digest=? AND d.checks=? AND d.cancelled=0
                 AND d.deadline>unixepoch() AND b.state='active')",
                params![verdict, value, host, id, job, host, id, hash, checks],
            )? != 1
            {
                settle(&tx, &host, id)?;
                tx.commit()?;
                return Err(DENIED);
            }
            if crashed || verdict == "REWORK" {
                formula::quarantine(&tx, &host, &hash)?;
            }
            tx.commit()?;
            return Ok(
                json!({"parent":id,"job":job,"digest":hash,"verdict":verdict,
                "role":role,"checks_sha256":checks,"value":value,"calls":1,"untrusted":true}),
            );
        }
        _ => return Err(Error::InvalidArguments),
    };
    tx.commit()?;
    Ok(result)
}
