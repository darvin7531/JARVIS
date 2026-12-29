//! Public, in-process read histories. No alternative admission path for queued claims.
use super::{
    claim_authorized, effective_mock_binding, mock_resume_snapshot, SqliteStore, StorageError,
};
use crate::tool_policy::{DataClass, ToolRequest};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

// Legacy checkpoints have NULL, 32- or 64-byte proofs and retain their original evidence.
pub(super) fn discard(db: &Connection, task: &str, revision: i64) -> Result<(), StorageError> {
    db.execute(
        "UPDATE mock_observation_checkpoint SET value='', live_token=NULL, authorized=0, consumed=1
         WHERE task_id=?1 AND revision=?2 AND length(live_token) IN (1,33)
           AND substr(live_token,1,1)=X'01'",
        params![task, revision],
    )?;
    Ok(())
}

// A new ledger entry would invalidate a live inference-bound checkpoint.
pub(super) fn side_busy(db: &Connection) -> Result<bool, StorageError> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM agent_runtime WHERE pending=1 AND terminal=0 AND closed=0)
         OR EXISTS(SELECT 1 FROM task_queue WHERE state='running' OR (foreground=1 AND state='queued'))
         OR EXISTS(SELECT 1 FROM task_queue q JOIN tool_proposals p ON p.id=q.wait_key
                   AND p.task_id=q.task_id AND p.revision=q.revision
                   WHERE q.state IN ('waiting_approval','paused','queued')
                   AND p.status IN ('pending','approved') AND p.expires>unixepoch())",
        [],
        |r| r.get(0),
    )?)
}

impl SqliteStore {
    /// Once the terminal claim is available, no later decision needs the read bodies.
    pub fn release_read_history(&self, task: &str, revision: i64) -> Result<(), StorageError> {
        if self.db.execute(
            "UPDATE mock_observation_checkpoint SET value='', live_token=NULL WHERE task_id=?1 AND revision=?2
             AND consumed=1 AND authorized=0 AND live_token=X'01'",
            params![task, revision],
        )? != 1 {
            return Err(StorageError::OperationFailed);
        }
        Ok(())
    }

    pub fn side_busy(&self) -> Result<bool, StorageError> {
        side_busy(&self.db)
    }

    /// Only task progress is visible to an independent question, never its contents.
    pub fn side_snapshot(&self, task: &str, revision: i64) -> Result<Value, StorageError> {
        let (steps, terminal, pending): (i64, bool, bool) = self.db.query_row(
            "SELECT coalesce(r.steps,0),coalesce(r.terminal,0),coalesce(r.pending,0) FROM tasks t
             LEFT JOIN agent_runtime r ON r.task_id=t.id AND r.revision=t.version
             WHERE t.id=?1 AND t.version=?2 AND NOT EXISTS
               (SELECT 1 FROM task_restore_quarantine WHERE task_id=t.id)",
            params![task, revision],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        Ok(json!({"revision":revision,"steps":steps,"terminal":terminal,"pending":pending}))
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct History {
    pub values: Vec<String>,
    pub outcomes: Vec<i64>,
    pub tool_version: String,
    pub guide: Option<String>,
}

/// Supplied only by Core from the validated owner and current model configuration.
pub struct Reads<'a> {
    pub task: &'a str,
    pub revision: i64,
    pub resource: &'a str,
    pub approvals: Vec<&'a str>,
    pub verify: &'a str,
    pub binding: &'a [u8; 32],
    pub expires: SystemTime,
    pub cancelled: &'a AtomicBool,
}

type ResultOf<T> = Result<T, StorageError>;

impl Reads<'_> {
    fn current(&self, db: &Connection) -> ResultOf<bool> {
        Ok(!self.cancelled.load(Ordering::Relaxed)
            && SystemTime::now() < self.expires
            && super::flat_mock(self.resource)
            && super::mock_locks_safe(db)?
            && claim_authorized(db, self.task, self.revision, None)?
            && db.query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_runtime r JOIN tasks t ON t.id=r.task_id
                 JOIN tool_budget b ON b.id=1 WHERE r.task_id=?1 AND r.revision=?2
                 AND t.version=r.revision AND r.pending=1 AND r.terminal=0 AND r.closed=0
                 AND r.steps BETWEEN 1 AND 31 AND r.steps<r.max_steps
                 AND r.failures<r.max_failures AND b.used<b.call_limit)
                 AND EXISTS(SELECT 1 FROM mock_state WHERE resource=?3 AND data_class='public')
                 AND NOT EXISTS(SELECT 1 FROM task_resource_locks WHERE resource=?3)
                 AND NOT EXISTS(SELECT 1 FROM task_queue WHERE resource=?3 AND state NOT IN ('cancelled','closed'))
                 AND NOT EXISTS(SELECT 1 FROM tool_executions WHERE pending=1)
                 AND NOT EXISTS(SELECT 1 FROM inference_budget WHERE pending=1)",
                params![self.task, self.revision, self.resource],
                |r| r.get::<_, bool>(0),
            )?)
    }

    /// Resolve actual successful events in order, not a model's summary of its work.
    fn outcomes(&self, db: &Connection, count: usize) -> ResultOf<Vec<i64>> {
        let request = ToolRequest {
            tool: "read".into(),
            action: "read".into(),
            resource: self.resource.to_owned(),
            data_class: DataClass::Public,
            arguments: json!({"text":""}),
        };
        let canonical =
            serde_json::to_string(&request).map_err(|_| StorageError::OperationFailed)?;
        let mut stmt = db.prepare(
            "SELECT e.id,a.id,a.request FROM events e JOIN tool_approvals a ON a.id=
               json_extract(CASE WHEN json_valid(e.event) THEN e.event END,'$.approval_id')
             JOIN tool_executions x ON x.approval_id=a.id
             WHERE e.task_id=?1 AND e.revision=?2 AND a.task_id=?1 AND a.revision=?2
               AND a.consumed=1 AND x.pending=0 AND CASE WHEN json_valid(e.event) THEN
                 json_extract(e.event,'$.type')='tool_execution_outcome'
                 AND json_extract(e.event,'$.outcome')='succeeded' END
               AND e.id > (SELECT max(id) FROM events WHERE task_id=?1 AND revision=?2
                 AND CASE WHEN json_valid(event) THEN json_extract(event,'$.type')='checkpoint'
                 AND json_extract(event,'$.status')='thinking' END)
             ORDER BY e.id LIMIT 32",
        )?;
        let mut rows = stmt.query(params![self.task, self.revision])?;
        let mut ids = Vec::new();
        while let Some(row) = rows.next()? {
            let id: String = row.get(1)?;
            if self.approvals.get(ids.len()).copied() != Some(id.as_str())
                || row.get::<_, String>(2)? != canonical
            {
                return Err(StorageError::OperationFailed);
            }
            ids.push(row.get(0)?);
        }
        if !(1..=31).contains(&count) || ids.len() != count || !db.query_row(
            "SELECT EXISTS(SELECT 1 FROM tool_approvals WHERE id=?1 AND task_id=?2 AND revision=?3
               AND request=?4 AND consumed=0 AND expires>unixepoch()
               AND NOT EXISTS(SELECT 1 FROM tool_executions WHERE approval_id=?1))",
            params![self.verify, self.task, self.revision, canonical],
            |r| r.get::<_, bool>(0),
        )? {
            return Err(StorageError::OperationFailed);
        }
        Ok(ids)
    }

    fn bound(&self, db: &Connection, base: &[u8; 32], raw: &str) -> ResultOf<[u8; 32]> {
        // Bind metadata locally. Neither evidence text nor approval IDs belong in model input.
        let state: String = db.query_row(
            "SELECT json_array(r.max_steps,r.max_failures,r.failures,
              (SELECT json_group_array(json_array(reference,provenance,observed_at,classification))
               FROM (SELECT * FROM evidence WHERE task_id=?1 ORDER BY rowid)),
              (SELECT json_group_array(json_array(id,request,expires,consumed))
               FROM (SELECT * FROM tool_approvals WHERE task_id=?1 AND revision=?2 ORDER BY id)))
             FROM agent_runtime r WHERE r.task_id=?1 AND r.revision=?2",
            params![self.task, self.revision],
            |r| r.get(0),
        )?;
        let mut hash = Sha256::new();
        hash.update(b"jarvis public read history v1\0");
        hash.update(base);
        hash.update(state.as_bytes());
        hash.update(raw.as_bytes());
        effective_mock_binding(db, &hash.finalize().into(), true)
    }

    pub fn save(
        &self,
        store: &mut SqliteStore,
        history: &mut History,
        value: &str,
    ) -> ResultOf<[u8; 32]> {
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if !self.current(&tx)? || value.len() > 16384 {
            return Err(StorageError::OperationFailed);
        }
        let count = history.values.len() + 1;
        // Never reconstruct a removed or replaced predecessor from the process cache.
        if count > 1 {
            let previous =
                serde_json::to_string(history).map_err(|_| StorageError::OperationFailed)?;
            if !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM mock_observation_checkpoint WHERE task_id=?1
                 AND revision=?2 AND consumed=1 AND live_token=X'01' AND value=?3)",
                params![self.task, self.revision, previous],
                |r| r.get::<_, bool>(0),
            )? {
                return Err(StorageError::OperationFailed);
            }
        }
        let outcomes = self.outcomes(&tx, count)?;
        if &outcomes[..count - 1] != history.outcomes.as_slice() {
            return Err(StorageError::OperationFailed);
        }
        history.values.push(value.to_owned());
        history.outcomes = outcomes;
        let raw = serde_json::to_string(history).map_err(|_| StorageError::OperationFailed)?;
        let binding = self.bound(&tx, self.binding, &raw)?;
        use std::io::Read;
        let mut nonce = [0u8; 32];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut source| source.read_exact(&mut nonce))
            .map_err(|_| StorageError::OperationFailed)?;
        let proof = Self::proof(nonce);
        let changed = tx.execute(
            "INSERT INTO mock_observation_checkpoint(task_id,revision,binding,value,live_token)
             SELECT ?1,?2,?3,?4,?5 WHERE EXISTS(SELECT 1 FROM agent_runtime WHERE task_id=?1
               AND revision=?2 AND steps=?6) AND EXISTS(SELECT 1 FROM mock_state
               WHERE resource=?7 AND data_class='public' AND value=?8)
             ON CONFLICT(task_id,revision) DO UPDATE SET binding=excluded.binding,
               value=excluded.value, live_token=?5, consumed=0, authorized=0,
               budget_used=NULL,budget_limit=NULL,budget_event=NULL
             WHERE consumed=1 AND live_token=X'01' AND ?6>1",
            params![
                self.task,
                self.revision,
                &binding[..],
                raw,
                &proof[..],
                count as i64,
                self.resource,
                value
            ],
        )?;
        if changed != 1 || !self.current(&tx)? {
            return Err(StorageError::OperationFailed);
        }
        tx.commit()?;
        Ok(nonce)
    }

    fn proof(nonce: [u8; 32]) -> Vec<u8> {
        let mut proof = vec![1];
        proof.extend_from_slice(&Sha256::digest(nonce));
        proof
    }

    fn snapshot(&self, db: &Connection) -> ResultOf<Option<Value>> {
        if !self.current(db)? {
            return Ok(None);
        }
        let raw: Option<String> = db
            .query_row(
                "SELECT value FROM mock_observation_checkpoint WHERE task_id=?1 AND revision=?2
             AND consumed=0 AND length(CAST(value AS BLOB))<=3145728",
                params![self.task, self.revision],
                |r| r.get(0),
            )
            .optional()?;
        let Some(raw) = raw else { return Ok(None) };
        let binding = self.bound(db, self.binding, &raw)?;
        let Some(mut view) = mock_resume_snapshot(db, self.task, self.revision, &binding)? else {
            return Ok(None);
        };
        let steps = view["steps"]
            .as_u64()
            .ok_or(StorageError::OperationFailed)? as usize;
        let ids = self.outcomes(db, steps)?;
        let history: History =
            serde_json::from_str(&raw).map_err(|_| StorageError::OperationFailed)?;
        if history.values.len() != steps || history.outcomes != ids {
            return Ok(None);
        }
        view["outcomes"] = json!(ids);
        Ok(Some(view))
    }

    pub fn inspect(&self, store: &mut SqliteStore) -> ResultOf<Option<Value>> {
        let tx = store.db.transaction()?;
        self.snapshot(&tx)
    }

    /// Compare the displayed checkpoint and replace the model binding in the same commit.
    pub fn authorize(
        &self,
        store: &mut SqliteStore,
        expected: &Value,
        target: &[u8; 32],
    ) -> ResultOf<bool> {
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if self.snapshot(&tx)?.as_ref() != Some(expected) {
            return Ok(false);
        }
        let raw = expected["value"]
            .as_str()
            .ok_or(StorageError::OperationFailed)?;
        let binding = self.bound(&tx, target, raw)?;
        let changed = tx.execute(
            "UPDATE mock_observation_checkpoint SET binding=?3, live_token = X'01', authorized=1,
             budget_used=(SELECT used FROM tool_budget WHERE id=1),
             budget_limit=(SELECT call_limit FROM tool_budget WHERE id=1),
             budget_event=(SELECT coalesce(max(id),0) FROM budget_audit WHERE kind='tool')
             WHERE task_id=?1 AND revision=?2 AND consumed=0 AND (authorized=0
               OR budget_used IS NOT (SELECT used FROM tool_budget WHERE id=1)
               OR budget_limit IS NOT (SELECT call_limit FROM tool_budget WHERE id=1)
               OR budget_event IS NOT (SELECT coalesce(max(id),0) FROM budget_audit WHERE kind='tool'))",
            params![self.task, self.revision, &binding[..]],
        )?;
        if changed != 1 {
            return Ok(false);
        }
        let event = json!({"type":"checkpoint_resume_authorized","model_switch":self.binding!=target,
            "step":expected["steps"],"outcomes":expected["outcomes"]});
        tx.execute("INSERT INTO events(task_id,event,revision,occurred_at) VALUES (?1,?2,?3,strftime('%Y-%m-%dT%H:%M:%fZ','now'))",
            params![self.task, event.to_string(), self.revision])?;
        if !self.current(&tx)? {
            return Ok(false);
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn take(
        &self,
        store: &mut SqliteStore,
        nonce: Option<[u8; 32]>,
    ) -> ResultOf<Option<History>> {
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let Some(view) = self.snapshot(&tx)? else {
            return Ok(None);
        };
        let proof = nonce.map(Self::proof);
        let changed = tx.execute(
            "UPDATE mock_observation_checkpoint SET consumed=1, authorized=0, live_token = X'01'
             WHERE task_id=?1 AND revision=?2 AND consumed=0 AND (
               (?3 IS NOT NULL AND live_token=?3 AND authorized=0) OR
               (?3 IS NULL AND authorized=1 AND live_token=X'01' AND budget_used=(SELECT used FROM tool_budget WHERE id=1)
                AND budget_limit=(SELECT call_limit FROM tool_budget WHERE id=1)
                AND budget_event=(SELECT coalesce(max(id),0) FROM budget_audit WHERE kind='tool')))",
            params![self.task, self.revision, proof],
        )?;
        if changed != 1 || !self.current(&tx)? {
            return Ok(None);
        }
        let raw = view["value"]
            .as_str()
            .ok_or(StorageError::OperationFailed)?;
        let history = serde_json::from_str(raw).map_err(|_| StorageError::OperationFailed)?;
        tx.commit()?;
        Ok(Some(history))
    }
}
