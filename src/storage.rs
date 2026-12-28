mod center;
pub mod context;
mod foreground;
pub use foreground::VoiceLease;

pub const SCHEMA_VERSION: i64 = 35;

use rusqlite::{params, Connection, OptionalExtension};
use std::{fmt, path::Path};

#[derive(serde::Serialize)]
pub struct QueueDiagnosis {
    state: String,
    revision: Option<i64>,
    paused_from: Option<String>,
    has_checkpoint: bool,
    has_wait: bool,
    has_resource_lock: bool,
    deadline: Option<i64>,
    retry_limit: i64,
    claim_generation: i64,
}

#[derive(Debug, PartialEq)]
pub struct Task {
    pub id: String,
    pub version: i64,
    pub title: String,
}

#[derive(Debug, PartialEq)]
pub struct Evidence {
    pub reference: String,
    pub provenance: Option<String>,
    pub observed_at: Option<String>,
    pub classification: Option<String>,
}

#[derive(Debug, PartialEq)]
pub struct AuditEvent {
    pub event: String,
    pub revision: Option<i64>,
    pub occurred_at: Option<String>,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReconciliationOutcome {
    Succeeded,
    Failed,
    NotExecuted,
    Unknown,
}

#[derive(Clone, Copy, Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryOutcome {
    Succeeded,
    Failed,
    Cancelled,
    NotExecuted,
    Unknown,
}

const PROPOSAL_SCHEMA: &str = "CREATE TABLE tool_proposals (id TEXT PRIMARY KEY NOT NULL, task_id TEXT NOT NULL REFERENCES tasks(id), revision INTEGER NOT NULL, request TEXT NOT NULL, contract TEXT NOT NULL, expires INTEGER NOT NULL, status TEXT NOT NULL CHECK(status IN ('pending', 'approved', 'denied')));";
const BUDGET_AUDIT_SCHEMA: &str = "CREATE TABLE budget_audit (id INTEGER PRIMARY KEY, kind TEXT NOT NULL, old_limit INTEGER NOT NULL, new_limit INTEGER NOT NULL, accounted INTEGER NOT NULL, occurred_at TEXT NOT NULL);";
const DIAGNOSTIC_GRANT_SCHEMA: &str = "CREATE TABLE diagnostic_grants (id TEXT PRIMARY KEY NOT NULL, task_id TEXT NOT NULL, revision INTEGER NOT NULL, request TEXT NOT NULL, expires INTEGER NOT NULL, remaining INTEGER NOT NULL CHECK(remaining BETWEEN 0 AND 100));";
const RESTORE_QUARANTINE_SCHEMA: &str = "CREATE TABLE task_restore_quarantine (task_id TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id));";
const AGENT_ADMISSION_GUARD_SCHEMA: &str = "CREATE TABLE agent_admission_guard (task_id TEXT NOT NULL REFERENCES tasks(id), revision INTEGER NOT NULL, PRIMARY KEY(task_id, revision));";
const MIGRATE_AGENT_GUARD: &str = "ALTER TABLE agent_admission_guard ADD COLUMN closed INTEGER NOT NULL DEFAULT 0 CHECK(closed IN (0, 1));";
const MIGRATE_RESTORE_ACCOUNTING: &str = "CREATE TABLE new_tool_budget (id INTEGER PRIMARY KEY CHECK(id = 1), call_limit INTEGER NOT NULL CHECK(call_limit >= 0), used INTEGER NOT NULL DEFAULT 0 CHECK(used >= 0)); INSERT INTO new_tool_budget SELECT * FROM tool_budget; DROP TABLE tool_budget; ALTER TABLE new_tool_budget RENAME TO tool_budget; ALTER TABLE task_restore_quarantine ADD COLUMN closed INTEGER NOT NULL DEFAULT 0 CHECK(closed IN (0, 1));";

const MIGRATE_QUEUE_CLOSED: &str = "CREATE TEMP TABLE saved_queue AS SELECT * FROM task_queue; CREATE TEMP TABLE saved_locks AS SELECT * FROM task_resource_locks; DROP TABLE task_resource_locks; DROP TABLE task_queue; CREATE TABLE task_queue (task_id TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id), state TEXT NOT NULL CHECK(state IN ('queued', 'running', 'waiting_approval', 'waiting_event', 'paused', 'cancelled', 'closed')), resource TEXT NOT NULL CHECK(length(resource) > 0), revision INTEGER, wait_key TEXT, wait_request TEXT, checkpoint TEXT, paused_from TEXT, claim_budget_id INTEGER, deadline INTEGER, foreground INTEGER NOT NULL DEFAULT 0 CHECK(foreground IN (0, 1)), retry_limit INTEGER NOT NULL DEFAULT 3 CHECK(retry_limit >= 0 AND retry_limit <= 100), claim_generation INTEGER NOT NULL DEFAULT 0, claim_token BLOB); INSERT INTO task_queue SELECT * FROM saved_queue; CREATE TABLE task_resource_locks (resource TEXT PRIMARY KEY NOT NULL, task_id TEXT NOT NULL UNIQUE REFERENCES task_queue(task_id)); INSERT INTO task_resource_locks SELECT * FROM saved_locks; DROP TABLE saved_locks; DROP TABLE saved_queue; UPDATE task_queue SET state='closed' WHERE state='cancelled' AND EXISTS (SELECT 1 FROM events e WHERE e.task_id=task_queue.task_id AND CASE WHEN json_valid(e.event) THEN json_extract(e.event, '$.type')='task_recovery_closed' ELSE 0 END);";

#[derive(Debug)]
pub enum StorageError {
    OperationFailed,
    Busy,
    Cancelled,
    Expired,
    UnsupportedSchema,
    ReconciliationRequired,
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::OperationFailed => "storage operation failed",
            Self::Busy => "storage busy",
            Self::Cancelled => "cancelled",
            Self::Expired => "expired",
            Self::UnsupportedSchema => "unsupported schema version",
            Self::ReconciliationRequired => "reconciliation required",
        })
    }
}

impl std::error::Error for StorageError {}

impl From<rusqlite::Error> for StorageError {
    fn from(error: rusqlite::Error) -> Self {
        match error {
            rusqlite::Error::SqliteFailure(error, _)
                if matches!(
                    error.code,
                    rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked
                ) =>
            {
                Self::Busy
            }
            _ => Self::OperationFailed,
        }
    }
}

#[cfg(test)]
#[test]
fn sqlite_contention_is_distinct_and_sanitized() {
    for code in [rusqlite::ffi::SQLITE_BUSY, rusqlite::ffi::SQLITE_LOCKED] {
        let error =
            rusqlite::Error::SqliteFailure(rusqlite::ffi::Error::new(code), Some("secret".into()));
        assert_eq!(StorageError::from(error).to_string(), "storage busy");
    }
    let error = rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_IOERR),
        Some("secret".into()),
    );
    assert_eq!(
        StorageError::from(error).to_string(),
        "storage operation failed"
    );
}

fn validate_schema(db: &Connection, version: i64) -> Result<(), StorageError> {
    let expected = Connection::open_in_memory()?;
    expected.execute_batch("CREATE TABLE tasks (id TEXT PRIMARY KEY, version INTEGER NOT NULL, title TEXT NOT NULL); CREATE TABLE events (id INTEGER PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(id), event TEXT NOT NULL); CREATE TABLE evidence (task_id TEXT NOT NULL REFERENCES tasks(id), reference TEXT NOT NULL);")?;
    if version >= 2 {
        expected.execute_batch("CREATE INDEX events_task_id ON events(task_id, id); CREATE INDEX evidence_task_id ON evidence(task_id);")?;
    }
    if version >= 3 {
        expected.execute_batch("ALTER TABLE events ADD COLUMN revision INTEGER; ALTER TABLE events ADD COLUMN occurred_at TEXT;")?;
    }
    if version >= 4 {
        expected.execute_batch("ALTER TABLE evidence ADD COLUMN provenance TEXT; ALTER TABLE evidence ADD COLUMN observed_at TEXT; ALTER TABLE evidence ADD COLUMN classification TEXT;")?;
    }
    if version >= 5 {
        expected.execute_batch("CREATE TABLE inference_budget (id INTEGER PRIMARY KEY, tokens INTEGER NOT NULL CHECK(tokens >= 0));")?;
    }
    if version >= 6 {
        expected.execute_batch("CREATE TABLE inference_budget_limit (id INTEGER PRIMARY KEY CHECK(id = 1), tokens INTEGER CHECK(tokens >= 0));")?;
    }
    if version >= 7 {
        expected.execute_batch("ALTER TABLE inference_budget ADD COLUMN pending INTEGER NOT NULL DEFAULT 1 CHECK(pending IN (0, 1));")?;
    }
    if version >= 8 {
        expected.execute_batch("CREATE TABLE tool_approvals (id TEXT PRIMARY KEY NOT NULL, task_id TEXT NOT NULL, revision INTEGER NOT NULL, request TEXT NOT NULL, expires INTEGER NOT NULL, consumed INTEGER NOT NULL DEFAULT 0 CHECK(consumed IN (0, 1)));")?;
    }
    if version >= 9 {
        expected.execute_batch("CREATE TABLE tool_budget (id INTEGER PRIMARY KEY CHECK(id = 1), call_limit INTEGER NOT NULL CHECK(call_limit >= 0), used INTEGER NOT NULL DEFAULT 0 CHECK(used >= 0 AND used <= call_limit));")?;
    }
    if version >= 10 {
        expected.execute_batch("CREATE TABLE tool_executions (approval_id TEXT PRIMARY KEY NOT NULL REFERENCES tool_approvals(id), pending INTEGER NOT NULL CHECK(pending IN (0, 1))); ")?;
    }
    if version >= 11 {
        expected.execute_batch(
            "CREATE TABLE mock_state (resource TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL);",
        )?;
    }
    if version >= 12 {
        expected.execute_batch("ALTER TABLE mock_state ADD COLUMN data_class TEXT CHECK(data_class IN ('public', 'sensitive'));")?;
    }
    if version >= 13 {
        expected.execute_batch("CREATE TABLE agent_runtime (task_id TEXT NOT NULL REFERENCES tasks(id), revision INTEGER NOT NULL, max_steps INTEGER NOT NULL, max_failures INTEGER NOT NULL, steps INTEGER NOT NULL, failures INTEGER NOT NULL, pending INTEGER NOT NULL, terminal INTEGER NOT NULL, PRIMARY KEY(task_id, revision));")?;
    }
    if version >= 14 {
        expected.execute_batch("ALTER TABLE agent_runtime ADD COLUMN closed INTEGER NOT NULL DEFAULT 0 CHECK(closed IN (0, 1));")?;
    }
    if version >= 15 {
        expected.execute_batch("CREATE TABLE task_queue (task_id TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id), state TEXT NOT NULL CHECK(state IN ('queued', 'running')), resource TEXT NOT NULL CHECK(length(resource) > 0)); CREATE TABLE task_resource_locks (resource TEXT PRIMARY KEY NOT NULL, task_id TEXT NOT NULL UNIQUE REFERENCES task_queue(task_id));")?;
    }
    if version >= 16 {
        expected.execute_batch("CREATE TEMP TABLE saved_locks AS SELECT resource, task_id FROM task_resource_locks; DROP TABLE task_resource_locks; ALTER TABLE task_queue RENAME TO old_task_queue; CREATE TABLE task_queue (task_id TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id), state TEXT NOT NULL CHECK(state IN ('queued', 'running', 'waiting_approval', 'waiting_event', 'paused', 'cancelled')), resource TEXT NOT NULL CHECK(length(resource) > 0), revision INTEGER, wait_key TEXT, wait_request TEXT, checkpoint TEXT, paused_from TEXT); INSERT INTO task_queue (task_id, state, resource) SELECT task_id, state, resource FROM old_task_queue; DROP TABLE old_task_queue; CREATE TABLE task_resource_locks (resource TEXT PRIMARY KEY NOT NULL, task_id TEXT NOT NULL UNIQUE REFERENCES task_queue(task_id)); INSERT INTO task_resource_locks SELECT resource, task_id FROM saved_locks; DROP TABLE saved_locks;")?;
    }
    if version >= 17 {
        expected.execute_batch("ALTER TABLE task_queue ADD COLUMN claim_budget_id INTEGER;")?;
    }
    if version >= 18 {
        expected.execute_batch("ALTER TABLE task_queue ADD COLUMN deadline INTEGER; ALTER TABLE task_queue ADD COLUMN foreground INTEGER NOT NULL DEFAULT 0 CHECK(foreground IN (0, 1)); ALTER TABLE task_queue ADD COLUMN retry_limit INTEGER NOT NULL DEFAULT 3 CHECK(retry_limit >= 0 AND retry_limit <= 100); CREATE TABLE task_capacity (id INTEGER PRIMARY KEY CHECK(id = 1), max_running INTEGER NOT NULL CHECK(max_running BETWEEN 1 AND 1024));")?;
    }
    if version >= 19 {
        expected.execute_batch("ALTER TABLE task_queue ADD COLUMN claim_generation INTEGER NOT NULL DEFAULT 0; ALTER TABLE task_queue ADD COLUMN claim_token BLOB;")?;
    }
    if version >= 21 {
        expected.execute_batch(MIGRATE_QUEUE_CLOSED)?;
    }
    if version >= 22 {
        expected.execute_batch("ALTER TABLE inference_budget ADD COLUMN task_id TEXT; ALTER TABLE inference_budget ADD COLUMN revision INTEGER CHECK((task_id IS NULL AND revision IS NULL) OR (task_id IS NOT NULL AND length(task_id) > 0 AND revision IS NOT NULL AND revision >= 0));")?;
    }
    if version >= 23 {
        expected.execute_batch(PROPOSAL_SCHEMA)?;
    }
    if version >= 24 {
        expected.execute_batch(BUDGET_AUDIT_SCHEMA)?;
    }
    if version >= 25 {
        expected.execute_batch("ALTER TABLE tool_proposals ADD COLUMN approval_id TEXT;")?;
    }
    if version >= 26 {
        expected.execute_batch(RESTORE_QUARANTINE_SCHEMA)?;
    }
    if version >= 27 {
        expected.execute_batch(MIGRATE_RESTORE_ACCOUNTING)?;
    }
    if version >= 28 {
        expected.execute_batch(AGENT_ADMISSION_GUARD_SCHEMA)?;
    }
    if version >= 29 {
        expected.execute_batch(MIGRATE_AGENT_GUARD)?;
    }
    if version >= 30 {
        expected.execute_batch(DIAGNOSTIC_GRANT_SCHEMA)?;
    }
    if version >= 31 {
        expected.execute_batch(MOCK_CHECKPOINT_SCHEMA)?;
    }
    if version >= 32 {
        expected.execute_batch(MOCK_RESUME_MIGRATION)?;
    }
    if version >= 33 {
        expected.execute_batch(
            "ALTER TABLE mock_observation_checkpoint ADD COLUMN budget_event INTEGER;",
        )?;
    }
    if version >= 34 {
        expected.execute_batch("ALTER TABLE mock_observation_checkpoint ADD COLUMN consumed INTEGER NOT NULL DEFAULT 0 CHECK(consumed IN (0,1));")?;
    }
    if version >= 35 {
        expected.execute_batch(MOCK_CHECKPOINT_PER_REVISION)?;
    }
    fn definitions(db: &Connection) -> Result<Vec<(String, String)>, StorageError> {
        let mut query = db.prepare(
            "SELECT name, sql FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*' ORDER BY name",
        )?;
        let definitions = query
            .query_map([], |row| {
                let sql: String = row.get(1)?;
                Ok((
                    row.get(0)?,
                    sql.split_whitespace().collect::<String>().to_lowercase(),
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(definitions)
    }
    if definitions(db)? != definitions(&expected)? {
        return Err(StorageError::UnsupportedSchema);
    }
    Ok(())
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct WorkerClaim {
    task: String,
    generation: i64,
    token: Vec<u8>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AgentResult {
    Verified,
    Unverified,
}

// The two 64 KiB JSON strings can each quadruple across two escaping layers.
// Even with 1024-byte IDs escaped at each layer, their envelope fits in 1 MiB.
pub const PROPOSAL_TASK_MAX_BYTES: usize = 1024;
pub const PROPOSAL_TRANSPORT_MAX_BYTES: usize = 1024 * 1024;

#[derive(Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ToolProposal {
    pub id: String,
    pub task: String,
    pub revision: i64,
    pub request: String,
    pub contract: String,
    pub expires: i64,
    pub status: String,
}

const MOCK_CHECKPOINT_SCHEMA: &str = "CREATE TABLE mock_observation_checkpoint (task_id TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id), revision INTEGER NOT NULL, binding BLOB NOT NULL, value TEXT NOT NULL);";
const MOCK_RESUME_MIGRATION: &str = "ALTER TABLE mock_observation_checkpoint ADD COLUMN live_token BLOB; ALTER TABLE mock_observation_checkpoint ADD COLUMN authorized INTEGER NOT NULL DEFAULT 0 CHECK(authorized IN (0,1)); ALTER TABLE mock_observation_checkpoint ADD COLUMN budget_used INTEGER; ALTER TABLE mock_observation_checkpoint ADD COLUMN budget_limit INTEGER;";
const MOCK_CHECKPOINT_PER_REVISION: &str = "ALTER TABLE mock_observation_checkpoint RENAME TO old_mock_checkpoint; CREATE TABLE mock_observation_checkpoint (task_id TEXT NOT NULL REFERENCES tasks(id), revision INTEGER NOT NULL, binding BLOB NOT NULL, value TEXT NOT NULL, live_token BLOB, authorized INTEGER NOT NULL DEFAULT 0 CHECK(authorized IN (0,1)), budget_used INTEGER, budget_limit INTEGER, budget_event INTEGER, consumed INTEGER NOT NULL DEFAULT 0 CHECK(consumed IN (0,1)), PRIMARY KEY(task_id,revision)); INSERT INTO mock_observation_checkpoint SELECT task_id,revision,binding,value,NULL,0,budget_used,budget_limit,budget_event,consumed FROM old_mock_checkpoint; DROP TABLE old_mock_checkpoint;";

pub struct SqliteStore {
    db: Connection,
}

fn claim_authorized(
    db: &Connection,
    task: &str,
    revision: i64,
    claim: Option<&WorkerClaim>,
) -> Result<bool, StorageError> {
    if db.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_restore_quarantine WHERE task_id=?1) OR EXISTS(SELECT 1 FROM agent_admission_guard g WHERE g.task_id=?1 AND g.revision=?2 AND (g.closed=1 OR NOT EXISTS(SELECT 1 FROM agent_runtime r WHERE r.task_id=g.task_id AND r.revision=g.revision AND r.closed=0 AND r.terminal=0)))",
        params![task, revision],
        |r| r.get(0),
    )? {
        return Ok(false);
    }
    let queued: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_queue WHERE task_id = ?1)",
        [task],
        |r| r.get(0),
    )?;
    if !queued {
        return Ok(claim.is_none());
    }
    let Some(claim) = claim else {
        return Ok(false);
    };
    if claim.task != task {
        return Ok(false);
    }
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM task_queue q JOIN task_resource_locks l ON l.task_id=q.task_id AND l.resource=q.resource WHERE q.task_id=?1 AND q.state='running' AND q.revision=?2 AND q.claim_generation=?3 AND q.claim_token=?4 AND (q.deadline IS NULL OR q.deadline > CAST(strftime('%s','now') AS INTEGER)))", params![task, revision, claim.generation, claim.token], |r| r.get(0))?)
}

// ponytail: unrelated event activity invalidates a prompt; use per-resource generations if contention matters.
fn effective_mock_binding(
    db: &Connection,
    binding: &[u8; 32],
    inference_bound: bool,
) -> Result<[u8; 32], StorageError> {
    if !inference_bound {
        return Ok(*binding);
    }
    use sha2::{Digest, Sha256};
    let state: String = db.query_row("SELECT json_object('limit',(SELECT tokens FROM inference_budget_limit WHERE id=1),'rows',(SELECT json_group_array(json_object('id',id,'tokens',tokens,'pending',pending,'task',task_id,'revision',revision)) FROM (SELECT id,tokens,pending,task_id,revision FROM inference_budget ORDER BY id)),'audit',(SELECT coalesce(max(id),0) FROM budget_audit WHERE kind='inference'))", [], |r| r.get(0))?;
    let mut hash = Sha256::new();
    hash.update(b"jarvis model checkpoint inference state v1\0");
    hash.update(binding);
    hash.update(state.as_bytes());
    Ok(hash.finalize().into())
}

fn mock_resume_snapshot(
    db: &Connection,
    task: &str,
    revision: i64,
    binding: &[u8; 32],
) -> Result<Option<serde_json::Value>, StorageError> {
    let raw: Option<String> = db.query_row("SELECT json_object('value',c.value,'binding',hex(c.binding),'live_token_hash',hex(c.live_token),'authorized',c.authorized,'consumed',c.consumed,'saved_budget_used',c.budget_used,'saved_budget_limit',c.budget_limit,'saved_budget_event',c.budget_event,'task_version',t.version,'steps',r.steps,'max_steps',r.max_steps,'failures',r.failures,'max_failures',r.max_failures,'pending',r.pending,'terminal',r.terminal,'closed',r.closed,'budget_used',b.used,'budget_limit',b.call_limit,'budget_event',(SELECT coalesce(max(id),0) FROM budget_audit WHERE kind='tool'),'pending_tools',(SELECT count(*) FROM tool_executions WHERE pending=1),'pending_inference',(SELECT count(*) FROM inference_budget WHERE pending=1),'inference_tokens',(SELECT coalesce(sum(tokens),0) FROM inference_budget WHERE id>=0),'inference_limit',(SELECT tokens FROM inference_budget_limit WHERE id=1),'inference_audit',(SELECT coalesce(max(id),0) FROM budget_audit WHERE kind='inference'),'inference_generation',(SELECT coalesce(max(id),0) FROM inference_budget WHERE id>0),'event_generation',(SELECT coalesce(max(id),0) FROM events),'execution_generation',(SELECT coalesce(max(rowid),0) FROM tool_executions)) FROM mock_observation_checkpoint c JOIN tasks t ON t.id=c.task_id JOIN agent_runtime r ON r.task_id=c.task_id AND r.revision=c.revision JOIN tool_budget b ON b.id=1 WHERE c.task_id=?1 AND c.revision=?2 AND c.binding=?3 AND c.consumed=0", params![task,revision,binding.as_slice()], |r| r.get(0)).optional()?;
    let mut snapshot = raw
        .map(|s| {
            serde_json::from_str::<serde_json::Value>(&s).map_err(|_| StorageError::OperationFailed)
        })
        .transpose()?;
    if let Some(snapshot) = snapshot.as_mut() {
        use sha2::{Digest, Sha256};
        type QueueSnapshot = (String, i64, Option<Vec<u8>>, Option<i64>, String, bool);
        let queue: Option<QueueSnapshot> = db.query_row("SELECT state, claim_generation, claim_token, deadline, resource, EXISTS(SELECT 1 FROM task_resource_locks l WHERE l.task_id=q.task_id AND l.resource=q.resource) FROM task_queue q WHERE task_id=?1", [task], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?))).optional()?;
        snapshot["queue"] = match queue {
            Some((state, generation, token, deadline, resource, locked)) => {
                serde_json::json!({"state":state,"generation":generation,"token_hash":token.map(|t| format!("{:x}", Sha256::digest(t))),"deadline":deadline,"resource":resource,"locked":locked})
            }
            None => serde_json::Value::Null,
        };
    }
    Ok(snapshot)
}

fn mock_class(class: crate::tool_policy::DataClass) -> &'static str {
    match class {
        crate::tool_policy::DataClass::Public => "public",
        crate::tool_policy::DataClass::Sensitive => "sensitive",
    }
}

// ponytail: flat mock keys only; add dependency tracking before real resources.
pub fn flat_mock(resource: &str) -> bool {
    resource.len() <= 128
        && resource.strip_prefix("mock/").is_some_and(|key| {
            !key.is_empty()
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
}

// ponytail: scan legacy locks conservatively; migrate identities before supporting other backends.
fn mock_locks_safe(db: &Connection) -> Result<bool, StorageError> {
    let mut locks = db.prepare("SELECT resource FROM task_resource_locks")?;
    let resources = locks.query_map([], |row| row.get::<_, String>(0))?;
    for locked in resources {
        let locked = locked?;
        if locked.starts_with("mock/") && !flat_mock(&locked) {
            return Ok(false);
        }
    }
    Ok(true)
}

// Claim and pre-dispatch retry must agree on which other runtimes cannot run.
const PARKED_RUNTIME: &str = "r.pending=0 AND r.terminal=0 AND EXISTS (
    SELECT 1 FROM task_queue q JOIN tool_proposals p ON p.id=q.wait_key
    AND p.task_id=q.task_id AND p.revision=q.revision AND p.request=q.wait_request
    WHERE q.task_id=r.task_id AND q.revision=r.revision AND (
        q.state IN ('waiting_approval','paused','cancelled') OR (
            q.state='queued' AND q.claim_token IS NULL AND p.status='approved'
            AND EXISTS (SELECT 1 FROM tool_approvals a WHERE a.id=p.approval_id
                AND a.task_id=p.task_id AND a.revision=p.revision AND a.request=p.request
                AND a.expires=p.expires AND a.consumed=0)
            AND (p.expires<=unixepoch() OR EXISTS (SELECT 1 FROM inference_budget b
                WHERE b.id>q.claim_budget_id AND b.pending=0))
        )
    )
)";

fn budget_within_limit(db: &Connection) -> Result<bool, StorageError> {
    Ok(db.query_row("SELECT NOT EXISTS(SELECT 1 FROM inference_budget WHERE pending=1) OR coalesce((SELECT sum(tokens) <= (SELECT tokens FROM inference_budget_limit WHERE id=1) FROM inference_budget), 0)", [], |r| r.get(0))?)
}

fn agent_has_unresolved_execution(db: &Connection, task: &str) -> Result<bool, StorageError> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM tool_executions e LEFT JOIN tool_approvals a ON a.id=e.approval_id WHERE e.pending=1 AND (a.task_id=?1 OR a.task_id IS NULL)) OR EXISTS(SELECT 1 FROM inference_budget WHERE pending=1 AND id>=0 AND (task_id=?1 OR task_id IS NULL))", [task], |r| r.get(0))?)
}

fn independent_pending(db: &Connection, task: &str, resource: &str) -> Result<bool, StorageError> {
    if !budget_within_limit(db)? {
        return Ok(false);
    }
    let mut stmt = db.prepare("SELECT a.task_id, a.request, q.resource, l.resource FROM tool_executions e LEFT JOIN tool_approvals a ON a.id=e.approval_id LEFT JOIN task_queue q ON q.task_id=a.task_id AND q.state IN ('running','cancelled') LEFT JOIN task_resource_locks l ON l.task_id=q.task_id AND l.resource=q.resource WHERE e.pending=1")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, Option<String>>(0)?,
            r.get::<_, Option<String>>(1)?,
            r.get::<_, Option<String>>(2)?,
            r.get::<_, Option<String>>(3)?,
        ))
    })?;
    for row in rows {
        let (owner, request, queued, locked) = row?;
        let parsed =
            request.and_then(|s| serde_json::from_str::<crate::tool_policy::ToolRequest>(&s).ok());
        if !flat_mock(resource)
            || owner.as_deref() == Some(task)
            || !parsed.as_ref().is_some_and(|r| {
                matches!(r.tool.as_str(), "read" | "write")
                    && crate::tool_policy::valid_action(&r.tool, &r.action)
                    && flat_mock(&r.resource)
                    && r.resource != resource
                    && queued.as_deref() == Some(r.resource.as_str())
                    && locked.as_deref() == Some(r.resource.as_str())
            })
        {
            return Ok(false);
        }
    }
    // ponytail: only locked, flat mock resources prove isolation; other backends
    // need their own durable resource attribution before relaxing this check.
    let mut stmt = db.prepare("SELECT b.task_id, b.revision, q.revision, q.resource, l.resource, t.version FROM inference_budget b LEFT JOIN task_queue q ON q.task_id=b.task_id AND q.state IN ('running','cancelled') LEFT JOIN task_resource_locks l ON l.task_id=q.task_id AND l.resource=q.resource LEFT JOIN tasks t ON t.id=b.task_id WHERE b.pending=1")?;
    let rows = stmt.query_map([], |r| {
        Ok((
            r.get::<_, Option<String>>(0)?,
            r.get::<_, Option<i64>>(1)?,
            r.get::<_, Option<i64>>(2)?,
            r.get::<_, Option<String>>(3)?,
            r.get::<_, Option<String>>(4)?,
            r.get::<_, Option<i64>>(5)?,
        ))
    })?;
    for row in rows {
        let (owner, revision, queued_revision, queued, locked, current_revision) = row?;
        if !flat_mock(resource)
            || owner.is_none()
            || owner.as_deref() == Some(task)
            || revision.is_none()
            || revision != queued_revision
            || revision != current_revision
            || !queued
                .as_deref()
                .is_some_and(|r| flat_mock(r) && r != resource)
            || queued != locked
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn independent_tool_pending(db: &Connection, task: &str) -> Result<bool, StorageError> {
    let pending: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM tool_executions WHERE pending=1)",
        [],
        |row| row.get(0),
    )?;
    if !pending {
        return Ok(true);
    }
    let resource: Option<String> = db
        .query_row(
            "SELECT resource FROM task_queue WHERE task_id=?1",
            [task],
            |row| row.get(0),
        )
        .optional()?;
    match resource {
        Some(resource) => independent_pending(db, task, &resource),
        None => Ok(false),
    }
}

impl SqliteStore {
    pub fn foreground_pending(&self) -> Result<bool, StorageError> {
        foreground::pending(&self.db)
    }

    /// Aggregate queue state without exposing task content or credentials.
    pub fn queue_status(&self) -> Result<Vec<(String, i64)>, StorageError> {
        let mut statement = self
            .db
            .prepare("SELECT state, count(*) FROM task_queue GROUP BY state ORDER BY state")?;
        let rows = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// Inspect only state and revision; do not return checkpoints or requests.
    pub fn queue_inspect(&self, task: &str) -> Result<Option<(String, Option<i64>)>, StorageError> {
        Ok(self
            .db
            .query_row(
                "SELECT state, revision FROM task_queue WHERE task_id=?1",
                [task],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }
    /// Expose scheduling metadata, never checkpoint contents or approval requests.
    pub fn queue_diagnose(&self, task: &str) -> Result<Option<QueueDiagnosis>, StorageError> {
        Ok(self.db.query_row(
            "SELECT q.state, q.revision, q.paused_from, q.checkpoint IS NOT NULL, q.wait_key IS NOT NULL, EXISTS(SELECT 1 FROM task_resource_locks l WHERE l.task_id=q.task_id), q.deadline, q.retry_limit, q.claim_generation FROM task_queue q WHERE q.task_id=?1",
            [task],
            |row| Ok(QueueDiagnosis {
                state: row.get(0)?,
                revision: row.get(1)?,
                paused_from: row.get(2)?,
                has_checkpoint: row.get(3)?,
                has_wait: row.get(4)?,
                has_resource_lock: row.get(5)?,
                deadline: row.get(6)?,
                retry_limit: row.get(7)?,
                claim_generation: row.get(8)?,
            }),
        ).optional()?)
    }

    /// Explicit owner reconciliation; old approvals and histories are never rewritten.
    pub fn migrate_legacy_mock(
        &mut self,
        task: &str,
        from: &str,
        to: &str,
        data_class: Option<crate::tool_policy::DataClass>,
    ) -> Result<(), StorageError> {
        if from.is_empty() || (flat_mock(from) && from != to) || !flat_mock(to) {
            return Err(StorageError::OperationFailed);
        }
        let class = data_class.map(|class| match class {
            crate::tool_policy::DataClass::Public => "public",
            crate::tool_policy::DataClass::Sensitive => "sensitive",
        });
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        // ponytail: require a globally quiescent workspace; per-resource proofs can relax this.
        let busy: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM task_resource_locks) OR EXISTS(SELECT 1 FROM task_queue WHERE state NOT IN ('closed','cancelled')) OR EXISTS(SELECT 1 FROM tool_approvals WHERE consumed=0 AND expires>CAST(strftime('%s','now') AS INTEGER)) OR EXISTS(SELECT 1 FROM tool_executions WHERE pending=1) OR EXISTS(SELECT 1 FROM diagnostic_grants WHERE remaining>0 AND expires>CAST(strftime('%s','now') AS INTEGER)) OR EXISTS(SELECT 1 FROM tool_proposals WHERE status IN ('pending','approved') AND expires>CAST(strftime('%s','now') AS INTEGER)) OR EXISTS(SELECT 1 FROM inference_budget WHERE pending=1) OR EXISTS(SELECT 1 FROM agent_runtime WHERE closed=0) OR EXISTS(SELECT 1 FROM task_restore_quarantine WHERE closed=0)", [], |row| row.get(0))?;
        if busy {
            return Err(StorageError::OperationFailed);
        }
        let changed = tx.execute("UPDATE mock_state SET resource=?2, data_class=COALESCE(data_class, ?3) WHERE resource=?1 AND (resource=?2 OR NOT EXISTS(SELECT 1 FROM mock_state WHERE resource=?2)) AND ((data_class IS NULL AND ?3 IS NOT NULL) OR (data_class IS NOT NULL AND ?3 IS NULL AND resource<>?2))", params![from, to, class])?;
        if changed != 1 {
            return Err(StorageError::OperationFailed);
        }
        let event =
            serde_json::json!({"type":"legacy_mock_migrated","from":from,"to":to,"attested_data_class":class}).to_string();
        let audited = tx.execute("INSERT INTO events(task_id,event,revision,occurred_at) SELECT id,?2,version,strftime('%Y-%m-%dT%H:%M:%fZ','now') FROM tasks WHERE id=?1", params![task,event])?;
        if audited != 1 {
            return Err(StorageError::OperationFailed);
        }
        tx.commit()?;
        Ok(())
    }

    /// Enqueue only a fresh task. Historical executions require a new task ID;
    /// this avoids silently replaying a reconciled or partially completed run.
    pub fn enqueue_task(&mut self, task: &str, resource: &str) -> Result<(), StorageError> {
        self.enqueue_revision(task, resource, None)
    }

    pub fn enqueue_revision(
        &mut self,
        task: &str,
        resource: &str,
        revision: Option<i64>,
    ) -> Result<(), StorageError> {
        if resource.starts_with("mock/") && !flat_mock(resource) {
            return Err(StorageError::OperationFailed);
        }
        let changed = self.db.execute("INSERT INTO task_queue (task_id, state, resource, revision) SELECT id, 'queued', ?2, version FROM tasks WHERE id = ?1 AND (?3 IS NULL OR version=?3) AND length(?2) > 0 AND NOT EXISTS (SELECT 1 FROM task_restore_quarantine WHERE task_id = ?1) AND NOT EXISTS (SELECT 1 FROM agent_runtime WHERE task_id = ?1) AND NOT EXISTS (SELECT 1 FROM tool_approvals a JOIN tool_executions e ON e.approval_id = a.id WHERE a.task_id = ?1)", params![task, resource, revision])?;
        if changed != 1 {
            return Err(StorageError::OperationFailed);
        }
        Ok(())
    }

    pub fn worker_claim_matches(
        &self,
        task: &str,
        revision: i64,
        resource: &str,
        claim: &WorkerClaim,
    ) -> Result<bool, StorageError> {
        Ok(claim_authorized(&self.db, task, revision, Some(claim))?
            && self.db.query_row(
                "SELECT EXISTS(SELECT 1 FROM task_queue q JOIN tasks t ON t.id=q.task_id WHERE q.task_id=?1 AND q.revision=?2 AND t.version=?2 AND q.resource=?3)",
                params![task, revision, resource],
                |row| row.get(0),
            )?)
    }

    /// Owner-controlled admission policy, only while the task is queued.
    pub fn set_task_policy(
        &mut self,
        task: &str,
        deadline_unix: Option<i64>,
        foreground: bool,
        retry_limit: i64,
    ) -> Result<(), StorageError> {
        if deadline_unix.is_some_and(|d| d <= 0) || !(0..=100).contains(&retry_limit) {
            return Err(StorageError::OperationFailed);
        }
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let changed = tx.execute("UPDATE task_queue SET deadline=?2, foreground=?3, retry_limit=?4 WHERE task_id=?1 AND state='queued' AND NOT EXISTS (SELECT 1 FROM task_resource_locks WHERE task_id=?1)", params![task, deadline_unix, foreground, retry_limit])?;
        if changed != 1 {
            return Err(StorageError::OperationFailed);
        }
        let event = serde_json::json!({"type":"task_policy_updated", "deadline":deadline_unix, "foreground":foreground, "retry_limit":retry_limit}).to_string();
        tx.execute("INSERT INTO events (task_id, event, revision, occurred_at) SELECT task_id, ?2, revision, strftime('%Y-%m-%dT%H:%M:%fZ', 'now') FROM task_queue WHERE task_id=?1", params![task, event])?;
        tx.commit()?;
        Ok(())
    }

    /// Owner controls the shared workspace capacity; running claims are never revoked.
    pub fn set_task_capacity(&mut self, capacity: i64) -> Result<(), StorageError> {
        if !(1..=1024).contains(&capacity) {
            return Err(StorageError::OperationFailed);
        }
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let old: i64 = tx.query_row(
            "SELECT max_running FROM task_capacity WHERE id=1",
            [],
            |r| r.get(0),
        )?;
        tx.execute(
            "UPDATE task_capacity SET max_running=?1 WHERE id=1",
            [capacity],
        )?;
        tx.execute("INSERT INTO budget_audit (kind, old_limit, new_limit, accounted, occurred_at) SELECT 'task_capacity', ?1, ?2, count(*), strftime('%Y-%m-%dT%H:%M:%fZ', 'now') FROM task_resource_locks", params![old, capacity])?;
        tx.commit()?;
        Ok(())
    }

    pub fn task_capacity(&self) -> Result<usize, StorageError> {
        let capacity: i64 = self.db.query_row(
            "SELECT max_running FROM task_capacity WHERE id=1",
            [],
            |row| row.get(0),
        )?;
        usize::try_from(capacity).map_err(|_| StorageError::OperationFailed)
    }

    /// Claims bypass uncertain inference only for a provably separate resource.
    /// ponytail: settled inference since parking blocks replay; retain resource history to relax this.
    pub fn claim_task(&mut self, task: &str) -> Result<bool, StorageError> {
        Ok(self.claim_task_identity(task)?.is_some())
    }

    // A bounded local reduction, not a dispatch. Keep admission and close in one
    // transaction; if the derived cache commit is lost, the worker can rebuild it.
    pub fn admit_consolidation(
        &mut self,
        key: &str,
        reduce: impl FnOnce() -> bool,
    ) -> Result<bool, StorageError> {
        if key.len() != 64 || !key.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(StorageError::OperationFailed);
        }
        let task = format!("consolidate-{key}");
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if foreground::pending(&tx)?
            || tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM task_restore_quarantine WHERE task_id=?)",
                [&task],
                |r| r.get(0),
            )?
        {
            return Ok(false);
        }
        if tx.execute(
            "INSERT OR IGNORE INTO tasks(id,version,title) VALUES(?,1,'Memory consolidation')",
            [&task],
        )? == 0
        {
            let closed: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM task_queue WHERE task_id=? AND resource='memory/persona' AND state='closed' AND checkpoint='persona_v1')",
                [&task],
                |r| r.get(0),
            )?;
            return Ok(closed && reduce());
        }
        tx.execute(
            "INSERT INTO task_queue(task_id,state,resource,revision) VALUES(?,'queued','memory/persona',1)",
            [&task],
        )?;
        // Completed CLI reads are terminal, but only queued workers set closed automatically.
        if !Self::try_claim(&tx, &task, false, true)? || !reduce() {
            return Ok(false);
        }
        tx.execute("UPDATE task_queue SET state='closed',claim_generation=1,checkpoint='persona_v1' WHERE task_id=?", [&task])?;
        tx.execute("DELETE FROM task_resource_locks WHERE task_id=?", [&task])?;
        tx.execute("INSERT INTO events(task_id,event,revision,occurred_at) VALUES(?,'persona_checkpoint',1,strftime('%Y-%m-%dT%H:%M:%fZ','now'))", [&task])?;
        tx.commit()?;
        Ok(true)
    }

    pub fn claim_task_identity(&mut self, task: &str) -> Result<Option<WorkerClaim>, StorageError> {
        self.claim_task_inner(task, false, &[])
    }

    /// A worker that must infer should not strand a claim while budget is blocked.
    pub fn claim_inference_task(
        &mut self,
        task: &str,
    ) -> Result<Option<WorkerClaim>, StorageError> {
        self.claim_task_inner(task, true, &[])
    }

    /// Ignore only expired plans observed in this pass. Foreground work
    /// belonging to another worker and the voice lease still take priority.
    pub fn claim_planned_task(
        &mut self,
        task: &str,
        expired: &[(String, i64, String)],
    ) -> Result<Option<WorkerClaim>, StorageError> {
        self.claim_task_inner(task, true, expired)
    }

    fn try_claim(
        tx: &rusqlite::Transaction<'_>,
        task: &str,
        needs_inference: bool,
        consolidation: bool,
    ) -> Result<bool, StorageError> {
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_restore_quarantine WHERE task_id=?1) OR EXISTS(SELECT 1 FROM agent_admission_guard g JOIN task_queue q ON q.task_id=g.task_id AND q.revision=g.revision WHERE g.task_id=?1 AND (g.closed=1 OR NOT EXISTS(SELECT 1 FROM agent_runtime r WHERE r.task_id=g.task_id AND r.revision=g.revision AND r.closed=0 AND r.terminal=0)))",
            [task],
            |r| r.get(0),
        )? {
            return Ok(false);
        }
        if needs_inference
            && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM inference_budget WHERE pending=1)",
                [],
                |r| r.get::<_, bool>(0),
            )?
        {
            let approved: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM task_queue q JOIN tool_proposals p ON p.id=q.wait_key AND p.task_id=q.task_id AND p.revision=q.revision AND p.request=q.wait_request JOIN tool_approvals a ON a.id=p.approval_id AND a.task_id=p.task_id AND a.revision=p.revision AND a.request=p.request AND a.expires=p.expires JOIN agent_runtime r ON r.task_id=q.task_id AND r.revision=q.revision WHERE q.task_id=?1 AND q.state='queued' AND p.status='approved' AND a.consumed=0 AND a.expires>CAST(strftime('%s','now') AS INTEGER) AND r.pending=0 AND r.terminal=0 AND r.closed=0)", [task], |r| r.get(0))?;
            if !approved || !budget_within_limit(tx)? {
                return Ok(false);
            }
        }
        let resource: Option<String> = tx
            .query_row(
                "SELECT resource FROM task_queue WHERE task_id=?1",
                [task],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(resource) = resource {
            if resource.starts_with("mock/") && !flat_mock(&resource) {
                return Ok(false);
            }
            if flat_mock(&resource) && !mock_locks_safe(tx)? {
                return Ok(false);
            }
            if !independent_pending(tx, task, &resource)? {
                return Ok(false);
            }
        }
        let sql = format!("INSERT OR IGNORE INTO task_resource_locks (resource, task_id) SELECT resource, task_id FROM task_queue WHERE task_id = ?1 AND state = 'queued' AND revision = (SELECT version FROM tasks WHERE id = ?1) AND ((wait_key IS NULL AND wait_request IS NULL) OR (wait_key IS NOT NULL AND wait_request IS NOT NULL AND EXISTS (SELECT 1 FROM tool_approvals a WHERE a.id = CASE WHEN EXISTS (SELECT 1 FROM tool_proposals p WHERE p.id=task_queue.wait_key) THEN (SELECT p.approval_id FROM tool_proposals p WHERE p.id=task_queue.wait_key) ELSE task_queue.wait_key END AND a.task_id = task_queue.task_id AND a.revision = task_queue.revision AND a.request = task_queue.wait_request AND a.consumed = 0 AND a.expires > CAST(strftime('%s','now') AS INTEGER)))) AND (deadline IS NULL OR deadline > CAST(strftime('%s','now') AS INTEGER)) AND (SELECT count(*) FROM task_resource_locks) < (SELECT max_running FROM task_capacity WHERE id=1) AND NOT EXISTS (SELECT 1 FROM agent_runtime r WHERE (r.task_id = ?1 AND NOT (r.revision=task_queue.revision AND r.pending=0 AND r.terminal=0 AND r.closed=0 AND task_queue.claim_budget_id IS NOT NULL AND NOT EXISTS (SELECT 1 FROM inference_budget b WHERE b.id>task_queue.claim_budget_id AND (b.pending!=1 OR b.task_id IS NULL OR b.task_id=task_queue.task_id)) AND EXISTS (SELECT 1 FROM tool_proposals p JOIN tool_approvals a ON a.id=p.approval_id AND a.task_id=p.task_id AND a.revision=p.revision AND a.request=p.request AND a.expires=p.expires WHERE p.id=task_queue.wait_key AND p.task_id=task_queue.task_id AND p.revision=task_queue.revision AND p.request=task_queue.wait_request AND p.status='approved' AND p.expires > CAST(strftime('%s','now') AS INTEGER) AND a.consumed=0))) OR (r.task_id != ?1 AND r.closed = 0 AND NOT (?2 AND r.terminal=1 AND r.pending=0) AND NOT EXISTS (SELECT 1 FROM tool_approvals a JOIN tool_executions e ON e.approval_id=a.id WHERE a.task_id=r.task_id AND e.pending=1) AND NOT EXISTS (SELECT 1 FROM inference_budget b WHERE b.pending=1 AND b.task_id=r.task_id AND b.revision=r.revision) AND NOT ({PARKED_RUNTIME}))) AND NOT EXISTS (SELECT 1 FROM tool_approvals a JOIN tool_executions e ON e.approval_id = a.id WHERE a.task_id = ?1)");
        let changed = tx.execute(&sql, params![task, consolidation])?;
        Ok(changed == 1)
    }

    fn claim_task_inner(
        &mut self,
        task: &str,
        needs_inference: bool,
        expired: &[(String, i64, String)],
    ) -> Result<Option<WorkerClaim>, StorageError> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let foreground: bool = tx.query_row(
            "SELECT coalesce((SELECT foreground FROM task_queue WHERE task_id=?1), 0)",
            [task],
            |r| r.get(0),
        )?;
        if !foreground {
            if foreground::voice_pending(&tx)? {
                return Ok(None);
            }
            // ponytail: scan queued foreground claims under the write lock; index eligibility if queues grow.
            let candidates: Vec<(String, i64, String)> = {
                let mut stmt = tx.prepare(
                    "SELECT task_id, revision, resource FROM task_queue
                     WHERE state='queued' AND foreground=1 AND revision IS NOT NULL",
                )?;
                let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                rows.collect::<Result<_, _>>()?
            };
            for plan in candidates {
                if expired.contains(&plan) {
                    continue;
                }
                let candidate = plan.0;
                tx.execute_batch("SAVEPOINT foreground_probe")?;
                let eligible = Self::try_claim(&tx, &candidate, needs_inference, false);
                tx.execute_batch("ROLLBACK TO foreground_probe; RELEASE foreground_probe")?;
                if eligible? {
                    return Ok(None);
                }
            }
        }
        let changed = Self::try_claim(&tx, task, needs_inference, false)?;
        if changed {
            // Running claims used 0 for an empty ledger. Encode a real zero as -2
            // so recovery cannot retry an older, ambiguous claim after settlement.
            tx.execute(
                "UPDATE task_queue SET state = 'running', claim_generation = claim_generation + 1, claim_token = randomblob(32), claim_budget_id = (SELECT CASE max(id) WHEN 0 THEN -2 ELSE coalesce(max(id), 0) END FROM inference_budget WHERE id >= 0) WHERE task_id = ?1",
                [task],
            )?;
        }
        let claim = if changed {
            let (generation, token) = tx.query_row(
                "SELECT claim_generation, claim_token FROM task_queue WHERE task_id = ?1",
                [task],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            Some(WorkerClaim {
                task: task.to_owned(),
                generation,
                token,
            })
        } else {
            None
        };
        tx.commit()?;
        Ok(claim)
    }

    /// Trusted owner only, after stopping every worker. Safe unstarted claims
    /// can be requeued; evidence of dispatch is never automatically replayed.
    /// ponytail: any workspace inference since claim blocks retry; add per-task
    /// inference attribution before relaxing this conservative workspace-wide check.
    pub fn recover_task(&mut self, task: &str) -> Result<bool, StorageError> {
        self.recover_task_inner(task, None)
    }

    /// Only call after reaping the exact worker that supplied this claim.
    pub fn recover_exited_worker(&mut self, claim: &WorkerClaim) -> Result<bool, StorageError> {
        self.recover_task_inner(&claim.task, Some(claim))
    }

    fn recover_task_inner(
        &mut self,
        task: &str,
        claim: Option<&WorkerClaim>,
    ) -> Result<bool, StorageError> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(claim) = claim {
            let matches: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM task_queue WHERE task_id=?1 AND claim_generation=?2 AND claim_token=?3 AND state='running')",
                params![task, claim.generation, claim.token], |r| r.get(0),
            )?;
            if !matches {
                return Ok(false);
            }
        }
        // Quarantine also covers legacy snapshots whose claim token was not revoked.
        let revoked: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_restore_quarantine WHERE task_id=?1) OR EXISTS(SELECT 1 FROM task_queue WHERE task_id=?1 AND state='running' AND claim_token IS NULL)",
            [task],
            |r| r.get(0),
        )?;
        if revoked || !independent_tool_pending(&tx, task)? {
            return Ok(false);
        }
        let sql = format!("UPDATE task_queue SET state = 'queued' WHERE task_id = ?1 AND state = 'running' AND EXISTS (SELECT 1 FROM task_resource_locks WHERE task_id = ?1 AND resource = task_queue.resource) AND claim_budget_id IS NOT NULL AND claim_budget_id = (SELECT CASE max(id) WHEN 0 THEN -2 ELSE coalesce(max(id), 0) END FROM inference_budget WHERE id >= 0) AND revision = (SELECT version FROM tasks WHERE id = ?1) AND NOT EXISTS (SELECT 1 FROM inference_budget WHERE pending = 1) AND NOT EXISTS (SELECT 1 FROM agent_runtime r WHERE r.task_id = ?1 OR (r.closed=0 AND NOT ({PARKED_RUNTIME}))) AND NOT EXISTS (SELECT 1 FROM tool_approvals a JOIN tool_executions e ON e.approval_id = a.id WHERE a.task_id = ?1) AND (SELECT count(*) FROM events WHERE task_id = ?1 AND event = 'task_pre_dispatch_retry') < retry_limit AND (deadline IS NULL OR deadline > CAST(strftime('%s','now') AS INTEGER))");
        let changed = tx.execute(&sql, [task])?;
        if changed == 1 {
            tx.execute("INSERT INTO events (task_id, event, revision, occurred_at) SELECT id, 'task_pre_dispatch_retry', version, strftime('%Y-%m-%dT%H:%M:%fZ', 'now') FROM tasks WHERE id = ?1", [task])?;
            tx.execute("DELETE FROM task_resource_locks WHERE task_id = ?1", [task])?;
        }
        tx.commit()?;
        Ok(changed == 1)
    }

    /// Trusted owner closes a reconciled claim, without requeue or refund.
    pub fn close_recovered_task(
        &mut self,
        task: &str,
        outcome: RecoveryOutcome,
        evidence: &str,
    ) -> Result<(), StorageError> {
        if matches!(outcome, RecoveryOutcome::Unknown)
            || evidence.trim().is_empty()
            || evidence.len() > 1024
        {
            return Err(StorageError::OperationFailed);
        }
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !independent_tool_pending(&tx, task)? {
            return Err(StorageError::OperationFailed);
        }
        let safe: bool = tx.query_row("SELECT (EXISTS(SELECT 1 FROM task_queue q WHERE q.task_id = ?1 AND (q.state = 'cancelled' OR (q.state IN ('queued','waiting_event','waiting_approval','paused') AND EXISTS (SELECT 1 FROM task_restore_quarantine WHERE task_id=q.task_id)) OR (q.state = 'running' AND EXISTS (SELECT 1 FROM task_resource_locks l WHERE l.task_id = q.task_id AND l.resource = q.resource)))) OR (EXISTS (SELECT 1 FROM task_restore_quarantine WHERE task_id=?1 AND closed=0) AND NOT EXISTS (SELECT 1 FROM task_queue WHERE task_id=?1))) AND NOT EXISTS (SELECT 1 FROM inference_budget WHERE pending = 1) AND NOT EXISTS (SELECT 1 FROM agent_runtime WHERE task_id = ?1 AND closed = 0)", [task], |r| r.get(0))?;
        if !safe {
            return Err(StorageError::OperationFailed);
        }
        let event = serde_json::json!({"type":"task_recovery_closed", "outcome":outcome, "evidence":evidence}).to_string();
        tx.execute("INSERT INTO events (task_id, event, revision, occurred_at) SELECT id, ?2, coalesce((SELECT revision FROM task_queue WHERE task_id=id), version), strftime('%Y-%m-%dT%H:%M:%fZ', 'now') FROM tasks WHERE id = ?1", params![task, event])?;
        tx.execute(
            "UPDATE task_restore_quarantine SET closed=1 WHERE task_id=?1",
            [task],
        )?;
        tx.execute("DELETE FROM task_resource_locks WHERE task_id = ?1", [task])?;
        tx.execute(
            "UPDATE task_queue SET state = 'closed', claim_token = NULL WHERE task_id = ?1",
            [task],
        )?;
        tx.commit()?;
        Ok(())
    }

    // Default directory ACLs can override umask. SQLite derives journal modes from
    // the database, so create the file privately before the first transaction.
    fn create_database(root: &Path) -> Result<Connection, StorageError> {
        use rusqlite::OpenFlags;
        use std::os::unix::fs::OpenOptionsExt;
        let path = root.join("jarvis.sqlite3");
        std::fs::File::options()
            .create_new(true)
            .write(true)
            .mode(0o600)
            .open(&path)
            .map_err(|_| StorageError::OperationFailed)?;
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
        Ok(Connection::open_with_flags(path, flags)?)
    }

    pub fn create(path: &Path) -> Result<Self, StorageError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|_| StorageError::OperationFailed)?;
        }
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(path)
            .map_err(|_| StorageError::OperationFailed)?;
        let result = (|| {
            let db = Self::create_database(path)?;
            Self::initialize(db, true)
        })();
        if result.is_err() {
            let _ = std::fs::remove_dir_all(path);
        }
        result
    }

    fn check_database(db: &Connection, version: i64) -> Result<(), StorageError> {
        validate_schema(db, version)?;
        let integrity: String = db.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
        let foreign_key_error = db
            .prepare("PRAGMA foreign_key_check")?
            .query([])?
            .next()?
            .is_some();
        if integrity != "ok" || foreign_key_error {
            return Err(StorageError::OperationFailed);
        }
        Ok(())
    }

    pub fn open(path: &Path) -> Result<Self, StorageError> {
        let db = Self::connect(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        Self::initialize(db, false)
    }

    /// Validate the committed snapshot without taking a writer slot or upgrading it.
    pub fn inspect(path: &Path) -> Result<Self, StorageError> {
        let mut db = Self::connect(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        db.busy_timeout(std::time::Duration::from_secs(1))?;
        let tx = db.transaction()?;
        let version = tx.pragma_query_value(None, "user_version", |row| row.get::<_, i64>(0))?;
        if version != SCHEMA_VERSION {
            return Err(StorageError::UnsupportedSchema);
        }
        Self::check_database(&tx, version)?;
        tx.commit()?;
        Ok(Self { db })
    }

    fn connect(path: &Path, flags: rusqlite::OpenFlags) -> Result<Connection, StorageError> {
        use std::os::unix::fs::PermissionsExt;
        let metadata =
            std::fs::symlink_metadata(path).map_err(|_| StorageError::OperationFailed)?;
        if !metadata.is_dir() || metadata.permissions().mode() & 0o077 != 0 {
            return Err(StorageError::OperationFailed);
        }
        let db_metadata = std::fs::symlink_metadata(path.join("jarvis.sqlite3"))
            .map_err(|_| StorageError::OperationFailed)?;
        if !db_metadata.is_file() {
            return Err(StorageError::OperationFailed);
        }
        Ok(Connection::open_with_flags(
            path.join("jarvis.sqlite3"),
            flags,
        )?)
    }

    fn initialize(mut db: Connection, creating: bool) -> Result<Self, StorageError> {
        db.busy_timeout(std::time::Duration::from_millis(100))?;
        db.execute_batch("PRAGMA foreign_keys = ON;")?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let version: i64 = tx.pragma_query_value(None, "user_version", |row| row.get(0))?;
        if !(0..=SCHEMA_VERSION).contains(&version) {
            return Err(StorageError::UnsupportedSchema);
        }
        if version > 0 {
            Self::check_database(&tx, version)?;
        }
        if version == 0 {
            if !creating {
                return Err(StorageError::UnsupportedSchema);
            }
            let objects: i64 = tx.query_row(
                "SELECT count(*) FROM sqlite_schema WHERE name NOT GLOB 'sqlite_*'",
                [],
                |row| row.get(0),
            )?;
            if objects != 0 {
                return Err(StorageError::OperationFailed);
            }
            tx.execute_batch("CREATE TABLE IF NOT EXISTS tasks (id TEXT PRIMARY KEY, version INTEGER NOT NULL, title TEXT NOT NULL); CREATE TABLE IF NOT EXISTS events (id INTEGER PRIMARY KEY, task_id TEXT NOT NULL REFERENCES tasks(id), event TEXT NOT NULL); CREATE TABLE IF NOT EXISTS evidence (task_id TEXT NOT NULL REFERENCES tasks(id), reference TEXT NOT NULL); PRAGMA user_version = 1;")?;
        }
        if version < 2 {
            tx.execute_batch("CREATE INDEX events_task_id ON events(task_id, id); CREATE INDEX evidence_task_id ON evidence(task_id); PRAGMA user_version = 2;")?;
        }
        if version < 3 {
            tx.execute_batch("ALTER TABLE events ADD COLUMN revision INTEGER; ALTER TABLE events ADD COLUMN occurred_at TEXT; PRAGMA user_version = 3;")?;
        }
        if version < 4 {
            tx.execute_batch("ALTER TABLE evidence ADD COLUMN provenance TEXT; ALTER TABLE evidence ADD COLUMN observed_at TEXT; ALTER TABLE evidence ADD COLUMN classification TEXT; PRAGMA user_version = 4;")?;
        }
        if version < 5 {
            tx.execute_batch("CREATE TABLE inference_budget (id INTEGER PRIMARY KEY, tokens INTEGER NOT NULL CHECK(tokens >= 0)); PRAGMA user_version = 5;")?;
        }
        if version < 6 {
            tx.execute_batch("CREATE TABLE inference_budget_limit (id INTEGER PRIMARY KEY CHECK(id = 1), tokens INTEGER CHECK(tokens >= 0)); INSERT INTO inference_budget_limit SELECT 1, NULL WHERE EXISTS (SELECT 1 FROM inference_budget); PRAGMA user_version = 6;")?;
        }
        if version < 7 {
            tx.execute_batch("ALTER TABLE inference_budget ADD COLUMN pending INTEGER NOT NULL DEFAULT 1 CHECK(pending IN (0, 1)); PRAGMA user_version = 7;")?;
        }
        if version < 8 {
            tx.execute_batch("CREATE TABLE tool_approvals (id TEXT PRIMARY KEY NOT NULL, task_id TEXT NOT NULL, revision INTEGER NOT NULL, request TEXT NOT NULL, expires INTEGER NOT NULL, consumed INTEGER NOT NULL DEFAULT 0 CHECK(consumed IN (0, 1))); PRAGMA user_version = 8;")?;
        }
        if version < 9 {
            tx.execute_batch("CREATE TABLE tool_budget (id INTEGER PRIMARY KEY CHECK(id = 1), call_limit INTEGER NOT NULL CHECK(call_limit >= 0), used INTEGER NOT NULL DEFAULT 0 CHECK(used >= 0 AND used <= call_limit)); PRAGMA user_version = 9;")?;
        }
        if version < 10 {
            tx.execute_batch("CREATE TABLE tool_executions (approval_id TEXT PRIMARY KEY NOT NULL REFERENCES tool_approvals(id), pending INTEGER NOT NULL CHECK(pending IN (0, 1))); INSERT INTO tool_executions SELECT id, 1 FROM tool_approvals WHERE consumed = 1; PRAGMA user_version = 10;")?;
        }
        if version < 11 {
            tx.execute_batch("CREATE TABLE mock_state (resource TEXT PRIMARY KEY NOT NULL, value TEXT NOT NULL); PRAGMA user_version = 11;")?;
        }
        if version < 12 {
            tx.execute_batch("ALTER TABLE mock_state ADD COLUMN data_class TEXT CHECK(data_class IN ('public', 'sensitive')); PRAGMA user_version = 12;")?;
        }
        if version < 13 {
            tx.execute_batch("CREATE TABLE agent_runtime (task_id TEXT NOT NULL REFERENCES tasks(id), revision INTEGER NOT NULL, max_steps INTEGER NOT NULL, max_failures INTEGER NOT NULL, steps INTEGER NOT NULL, failures INTEGER NOT NULL, pending INTEGER NOT NULL, terminal INTEGER NOT NULL, PRIMARY KEY(task_id, revision)); PRAGMA user_version = 13;")?;
        }
        if version < 14 {
            tx.execute_batch("ALTER TABLE agent_runtime ADD COLUMN closed INTEGER NOT NULL DEFAULT 0 CHECK(closed IN (0, 1)); PRAGMA user_version = 14;")?;
        }
        if version < 15 {
            tx.execute_batch("CREATE TABLE task_queue (task_id TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id), state TEXT NOT NULL CHECK(state IN ('queued', 'running')), resource TEXT NOT NULL CHECK(length(resource) > 0)); CREATE TABLE task_resource_locks (resource TEXT PRIMARY KEY NOT NULL, task_id TEXT NOT NULL UNIQUE REFERENCES task_queue(task_id)); PRAGMA user_version = 15;")?;
        }
        if version < 16 {
            tx.execute_batch("CREATE TEMP TABLE saved_locks AS SELECT resource, task_id FROM task_resource_locks; DROP TABLE task_resource_locks; ALTER TABLE task_queue RENAME TO old_task_queue; CREATE TABLE task_queue (task_id TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id), state TEXT NOT NULL CHECK(state IN ('queued', 'running', 'waiting_approval', 'waiting_event', 'paused', 'cancelled')), resource TEXT NOT NULL CHECK(length(resource) > 0), revision INTEGER, wait_key TEXT, wait_request TEXT, checkpoint TEXT, paused_from TEXT); INSERT INTO task_queue (task_id, state, resource) SELECT task_id, state, resource FROM old_task_queue; DROP TABLE old_task_queue; CREATE TABLE task_resource_locks (resource TEXT PRIMARY KEY NOT NULL, task_id TEXT NOT NULL UNIQUE REFERENCES task_queue(task_id)); INSERT INTO task_resource_locks SELECT resource, task_id FROM saved_locks; DROP TABLE saved_locks; PRAGMA user_version = 16;")?;
        }
        if version < 17 {
            tx.execute_batch("ALTER TABLE task_queue ADD COLUMN claim_budget_id INTEGER; PRAGMA user_version = 17;")?;
        }
        if version < 18 {
            tx.execute_batch("ALTER TABLE task_queue ADD COLUMN deadline INTEGER; ALTER TABLE task_queue ADD COLUMN foreground INTEGER NOT NULL DEFAULT 0 CHECK(foreground IN (0, 1)); ALTER TABLE task_queue ADD COLUMN retry_limit INTEGER NOT NULL DEFAULT 3 CHECK(retry_limit >= 0 AND retry_limit <= 100); CREATE TABLE task_capacity (id INTEGER PRIMARY KEY CHECK(id = 1), max_running INTEGER NOT NULL CHECK(max_running BETWEEN 1 AND 1024)); INSERT INTO task_capacity VALUES (1, 1); PRAGMA user_version = 18;")?;
        }
        if version < 19 {
            tx.execute_batch("ALTER TABLE task_queue ADD COLUMN claim_generation INTEGER NOT NULL DEFAULT 0; ALTER TABLE task_queue ADD COLUMN claim_token BLOB; PRAGMA user_version = 19;")?;
        }
        if version < 20 {
            // Older queued rows may have lost their approval binding; do not infer it.
            tx.execute_batch("UPDATE task_queue SET state='paused', paused_from=NULL WHERE state IN ('queued','waiting_event','waiting_approval','paused'); PRAGMA user_version = 20;")?;
        }
        if version < 21 {
            tx.execute_batch(MIGRATE_QUEUE_CLOSED)?;
            tx.pragma_update(None, "user_version", 21)?;
        }
        if version < 22 {
            tx.execute_batch("ALTER TABLE inference_budget ADD COLUMN task_id TEXT; ALTER TABLE inference_budget ADD COLUMN revision INTEGER CHECK((task_id IS NULL AND revision IS NULL) OR (task_id IS NOT NULL AND length(task_id) > 0 AND revision IS NOT NULL AND revision >= 0)); PRAGMA user_version = 22;")?;
        }
        if version < 23 {
            tx.execute_batch(PROPOSAL_SCHEMA)?;
            tx.pragma_update(None, "user_version", 23)?;
        }
        if version < 24 {
            tx.execute_batch(BUDGET_AUDIT_SCHEMA)?;
            tx.pragma_update(None, "user_version", 24)?;
        }
        if version < 25 {
            tx.execute_batch(
                "ALTER TABLE tool_proposals ADD COLUMN approval_id TEXT; PRAGMA user_version = 25;",
            )?;
        }
        if version < 26 {
            tx.execute_batch(RESTORE_QUARANTINE_SCHEMA)?;
            // A settled legacy marker still identifies tasks that may have run after the snapshot.
            tx.execute_batch("INSERT INTO task_restore_quarantine SELECT id FROM tasks WHERE EXISTS (SELECT 1 FROM inference_budget WHERE id=-1);")?;
            tx.pragma_update(None, "user_version", 26)?;
        }
        if version < 27 {
            tx.execute_batch(MIGRATE_RESTORE_ACCOUNTING)?;
            tx.pragma_update(None, "user_version", 27)?;
        }
        if version < 28 {
            tx.execute_batch(AGENT_ADMISSION_GUARD_SCHEMA)?;
            // Legacy audit text cannot prove whether a runtime was started.
            tx.execute_batch("INSERT INTO agent_admission_guard SELECT id, version FROM tasks;")?;
            tx.pragma_update(None, "user_version", 28)?;
        }
        if version < 29 {
            tx.execute_batch(MIGRATE_AGENT_GUARD)?;
            tx.execute_batch("UPDATE agent_admission_guard SET closed = 1 WHERE EXISTS (SELECT 1 FROM agent_runtime r WHERE r.task_id = agent_admission_guard.task_id AND r.revision = agent_admission_guard.revision AND r.closed = 1);")?;
            tx.pragma_update(None, "user_version", 29)?;
        }
        if version < 30 {
            tx.execute_batch(DIAGNOSTIC_GRANT_SCHEMA)?;
            tx.pragma_update(None, "user_version", 30)?;
        }
        if version < 31 {
            tx.execute_batch(MOCK_CHECKPOINT_SCHEMA)?;
            tx.pragma_update(None, "user_version", 31)?;
        }
        if version < 32 {
            tx.execute_batch(MOCK_RESUME_MIGRATION)?;
            tx.pragma_update(None, "user_version", 32)?;
        }
        if version < 33 {
            tx.execute_batch("ALTER TABLE mock_observation_checkpoint ADD COLUMN budget_event INTEGER; UPDATE mock_observation_checkpoint SET authorized=0, live_token=NULL;")?;
            tx.pragma_update(None, "user_version", 33)?;
        }
        if version < 34 {
            tx.execute_batch("ALTER TABLE mock_observation_checkpoint ADD COLUMN consumed INTEGER NOT NULL DEFAULT 0 CHECK(consumed IN (0,1)); UPDATE mock_observation_checkpoint SET authorized=0, live_token=NULL;")?;
            tx.pragma_update(None, "user_version", 34)?;
        }
        if version < 35 {
            tx.execute_batch(MOCK_CHECKPOINT_PER_REVISION)?;
            tx.pragma_update(None, "user_version", 35)?;
        }
        tx.commit()?;
        let mode: String = db.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
        if mode != "wal" {
            let mode: String = db.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
            if mode != "wal" {
                return Err(StorageError::OperationFailed);
            }
        }
        Ok(Self { db })
    }

    /// Persists a proposal only; this does not grant tool authority or evaluate policy.
    pub fn create_tool_proposal(
        &mut self,
        id: &str,
        task: &str,
        revision: i64,
        request: &crate::tool_policy::ToolRequest,
        contract: &crate::tool_policy::TaskContract,
        expires: i64,
    ) -> Result<(), StorageError> {
        use crate::tool_policy::Scope;
        if id.is_empty()
            || id.len() > 1024
            || task.is_empty()
            || task.len() > PROPOSAL_TASK_MAX_BYTES
        {
            return Err(StorageError::OperationFailed);
        }
        let contract_expires = i64::try_from(
            contract
                .expires_at
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| StorageError::OperationFailed)?
                .as_secs(),
        )
        .map_err(|_| StorageError::OperationFailed)?;
        if expires > contract_expires {
            return Err(StorageError::OperationFailed);
        }
        let scopes: Vec<&str> = contract
            .scopes
            .iter()
            .map(|scope| match scope {
                Scope::Read => "read",
                Scope::Write => "write",
            })
            .collect();
        let contract = serde_json::json!({"scopes": scopes, "tool": contract.tool, "action": contract.action, "resource": contract.resource, "denied_resources": contract.denied_resources, "data_class": contract.data_class, "permitted_text": contract.permitted_text, "expires_at": contract_expires}).to_string();
        let request = serde_json::to_string(request).map_err(|_| StorageError::OperationFailed)?;
        if request.len() > 65536 || contract.len() > 65536 {
            return Err(StorageError::OperationFailed);
        }
        let changed = self.db.execute("INSERT INTO tool_proposals (id, task_id, revision, request, contract, expires, status) SELECT ?1, id, version, ?4, ?5, ?6, 'pending' FROM tasks WHERE id=?2 AND version=?3 AND NOT EXISTS (SELECT 1 FROM task_restore_quarantine WHERE task_id=?2) AND ?6 > CAST(strftime('%s','now') AS INTEGER)", params![id, task, revision, request, contract, expires])?;
        if changed != 1 {
            return Err(StorageError::OperationFailed);
        }
        Ok(())
    }

    /// Whether the owner-selected approval identifier is already in use.
    pub fn tool_approval_exists(&self, id: &str) -> Result<bool, StorageError> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM tool_approvals WHERE id=?1)",
            [id],
            |row| row.get(0),
        )?)
    }

    /// Atomically park a model proposal; this grants no execution authority.
    #[allow(clippy::too_many_arguments)]
    pub fn park_claimed_proposal(
        &mut self,
        id: &str,
        task: &str,
        revision: i64,
        request: &crate::tool_policy::ToolRequest,
        contract: &crate::tool_policy::TaskContract,
        owner_binding: &[u8; 32],
        expires: i64,
        claim: &WorkerClaim,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<(), StorageError> {
        use crate::tool_policy::Scope;
        use std::sync::atomic::Ordering;
        if id.is_empty()
            || id.len() > 1024
            || task.is_empty()
            || task.len() > PROPOSAL_TASK_MAX_BYTES
            || cancelled.load(Ordering::SeqCst)
        {
            return Err(StorageError::OperationFailed);
        }
        crate::tool_policy::validate_request(contract, request)
            .map_err(|_| StorageError::OperationFailed)?;
        let contract_expires = i64::try_from(
            contract
                .expires_at
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| StorageError::OperationFailed)?
                .as_secs(),
        )
        .map_err(|_| StorageError::OperationFailed)?;
        if expires > contract_expires {
            return Err(StorageError::OperationFailed);
        }
        let scopes: Vec<&str> = contract
            .scopes
            .iter()
            .map(|s| match s {
                Scope::Read => "read",
                Scope::Write => "write",
            })
            .collect();
        let contract_json = serde_json::json!({"scopes": scopes, "tool": contract.tool, "action": contract.action, "resource": contract.resource, "denied_resources": contract.denied_resources, "data_class": contract.data_class, "permitted_text": contract.permitted_text, "expires_at": contract_expires, "owner_binding_v1": owner_binding}).to_string();
        let request_json =
            serde_json::to_string(request).map_err(|_| StorageError::OperationFailed)?;
        if request_json.len() > 65536 || contract_json.len() > 65536 {
            return Err(StorageError::OperationFailed);
        }
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if cancelled.load(Ordering::SeqCst)
            || !claim_authorized(&tx, task, revision, Some(claim))?
            || crate::tool_policy::validate_request(contract, request).is_err()
        {
            return Err(StorageError::OperationFailed);
        }
        if tx.execute("INSERT INTO tool_proposals (id, task_id, revision, request, contract, expires, status) SELECT ?1, t.id, t.version, ?4, ?5, ?6, 'pending' FROM tasks t JOIN task_queue q ON q.task_id=t.id WHERE t.id=?2 AND t.version=?3 AND q.revision=?3 AND q.resource=?7 AND ?6 > CAST(strftime('%s','now') AS INTEGER)", params![id, task, revision, request_json, contract_json, expires, request.resource])? != 1 { return Err(StorageError::OperationFailed); }
        if tx.execute("UPDATE agent_runtime SET pending=0 WHERE task_id=?1 AND revision=?2 AND pending=1 AND terminal=0 AND closed=0", params![task, revision])? != 1 { return Err(StorageError::OperationFailed); }
        if tx.execute("UPDATE task_queue SET state='waiting_approval', wait_key=?2, wait_request=?3, claim_token=NULL, claim_budget_id=(SELECT coalesce(max(id),0) FROM inference_budget WHERE id>0) WHERE task_id=?1 AND state='running' AND NOT EXISTS (SELECT 1 FROM inference_budget WHERE pending=1) AND NOT EXISTS (SELECT 1 FROM tool_approvals a JOIN tool_executions e ON e.approval_id=a.id WHERE a.task_id=?1) AND (deadline IS NULL OR deadline > CAST(strftime('%s','now') AS INTEGER))", params![task,id,request_json])? != 1 { return Err(StorageError::OperationFailed); }
        if tx.execute(
            "DELETE FROM task_resource_locks WHERE task_id=?1 AND resource=?2",
            params![task, request.resource],
        )? != 1
            || cancelled.load(Ordering::SeqCst)
        {
            return Err(StorageError::OperationFailed);
        }
        tx.commit()?;
        Ok(())
    }

    /// Reopen the parked step only for the exact approved request and current claim.
    pub fn resume_claimed_proposal(
        &mut self,
        task: &str,
        revision: i64,
        id: &str,
        contract: &crate::tool_policy::TaskContract,
        owner_binding: &[u8; 32],
        claim: &WorkerClaim,
    ) -> Result<Option<(crate::tool_policy::ToolRequest, String)>, StorageError> {
        use crate::tool_policy::Scope;
        let expires = i64::try_from(
            contract
                .expires_at
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| StorageError::OperationFailed)?
                .as_secs(),
        )
        .map_err(|_| StorageError::OperationFailed)?;
        let scopes: Vec<&str> = contract
            .scopes
            .iter()
            .map(|scope| match scope {
                Scope::Read => "read",
                Scope::Write => "write",
            })
            .collect();
        let expected = serde_json::json!({"scopes": scopes, "tool": contract.tool, "action": contract.action, "resource": contract.resource, "denied_resources": contract.denied_resources, "data_class": contract.data_class, "permitted_text": contract.permitted_text, "expires_at": expires});
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !claim_authorized(&tx, task, revision, Some(claim))? {
            return Err(StorageError::OperationFailed);
        }
        let waiting: Option<(Option<String>, Option<String>)> = tx.query_row("SELECT wait_key, wait_request FROM task_queue WHERE task_id=?1 AND state='running' AND revision=?2", params![task, revision], |row| Ok((row.get(0)?, row.get(1)?))).optional()?;
        let (key, request) = waiting.ok_or(StorageError::OperationFailed)?;
        if key.is_none() && request.is_none() {
            return Ok(None);
        }
        let request = request.ok_or(StorageError::OperationFailed)?;
        if key.as_deref() != Some(id) {
            return Err(StorageError::OperationFailed);
        }
        let saved_contract: Option<(String, String)> = tx.query_row("SELECT p.contract, p.approval_id FROM tool_proposals p JOIN tool_approvals a ON a.id=p.approval_id AND a.task_id=p.task_id AND a.revision=p.revision AND a.request=p.request AND a.expires=p.expires WHERE p.id=?1 AND p.task_id=?2 AND p.revision=?3 AND p.request=?4 AND p.status='approved' AND p.expires > CAST(strftime('%s','now') AS INTEGER) AND a.consumed=0", params![id, task, revision, request], |row| Ok((row.get(0)?, row.get(1)?))).optional()?;
        let (saved_contract, approval_id) = saved_contract.ok_or(StorageError::OperationFailed)?;
        let mut saved: serde_json::Value =
            serde_json::from_str(&saved_contract).map_err(|_| StorageError::OperationFailed)?;
        let digest: [u8; 32] = serde_json::from_value(
            saved
                .as_object_mut()
                .ok_or(StorageError::OperationFailed)?
                .remove("owner_binding_v1")
                .ok_or(StorageError::OperationFailed)?,
        )
        .map_err(|_| StorageError::OperationFailed)?;
        use subtle::ConstantTimeEq;
        let valid = bool::from(digest.ct_eq(owner_binding)) && saved == expected;
        let parsed: crate::tool_policy::ToolRequest =
            serde_json::from_str(&request).map_err(|_| StorageError::OperationFailed)?;
        if !valid || crate::tool_policy::validate_request(contract, &parsed).is_err() {
            return Err(StorageError::OperationFailed);
        }
        if tx.execute("UPDATE agent_runtime SET pending=1 WHERE task_id=?1 AND revision=?2 AND pending=0 AND terminal=0 AND closed=0", params![task, revision])? != 1 { return Err(StorageError::OperationFailed); }
        tx.commit()?;
        Ok(Some((parsed, approval_id)))
    }

    /// Returns the exact stored content for owner inspection, including expired proposals.
    pub fn tool_proposal(&self, id: &str) -> Result<Option<ToolProposal>, StorageError> {
        Ok(self.db.query_row("SELECT id, task_id, revision, request, contract, expires, status FROM tool_proposals WHERE id=?1", [id], |row| Ok(ToolProposal {
            id: row.get(0)?, task: row.get(1)?, revision: row.get(2)?, request: row.get(3)?, contract: row.get(4)?, expires: row.get(5)?, status: row.get(6)?,
        })).optional()?)
    }

    /// Trusted owner only. The decision matches every displayed field and is one-shot.
    /// A parked approval issues its exact broker authorization and queues it atomically.
    /// The broker must still validate the trusted contract at execution.
    pub fn decide_tool_proposal(
        &mut self,
        proposal: &ToolProposal,
        approve: bool,
    ) -> Result<(), StorageError> {
        if proposal.status != "pending" {
            return Err(StorageError::OperationFailed);
        }
        let status = if approve { "approved" } else { "denied" };
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let changed = tx.execute("UPDATE tool_proposals SET status=?1 WHERE id=?2 AND task_id=?3 AND revision=?4 AND request=?5 AND contract=?6 AND expires=?7 AND status='pending' AND NOT EXISTS (SELECT 1 FROM task_restore_quarantine WHERE task_id=?3) AND expires > CAST(strftime('%s','now') AS INTEGER) AND EXISTS (SELECT 1 FROM tasks WHERE id=?3 AND version=?4) AND (NOT EXISTS (SELECT 1 FROM task_queue WHERE task_id=?3) OR EXISTS (SELECT 1 FROM task_queue WHERE task_id=?3 AND revision=?4 AND state='waiting_approval' AND wait_key=?2 AND wait_request=?5 AND (deadline IS NULL OR deadline > CAST(strftime('%s','now') AS INTEGER))))", params![status, proposal.id, proposal.task, proposal.revision, proposal.request, proposal.contract, proposal.expires])?;
        if changed != 1 {
            return Err(StorageError::OperationFailed);
        }
        if approve {
            let parked: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM task_queue WHERE task_id=?1)",
                [&proposal.task],
                |r| r.get(0),
            )?;
            // A settled call since parking already prevents re-claim. Keep the
            // proposal deniable instead of issuing an unusable approval.
            if parked
                && tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM task_queue q JOIN inference_budget b
                 ON b.id>q.claim_budget_id WHERE q.task_id=?1 AND b.pending=0)",
                    [&proposal.task],
                    |r| r.get::<_, bool>(0),
                )?
            {
                return Err(StorageError::OperationFailed);
            }
            if parked && (tx.execute("UPDATE tool_proposals SET approval_id=lower(hex(randomblob(32))) WHERE id=?1 AND status='approved' AND approval_id IS NULL", [&proposal.id])? != 1
                || tx.execute("INSERT INTO tool_approvals (id, task_id, revision, request, expires) SELECT approval_id, task_id, revision, request, expires FROM tool_proposals WHERE id=?1 AND approval_id != id AND status='approved' AND expires > CAST(strftime('%s','now') AS INTEGER)", [&proposal.id])? != 1
                || tx.execute("UPDATE task_queue SET state='queued' WHERE task_id=?1 AND revision=?2 AND state='waiting_approval' AND wait_key=?3 AND wait_request=?4 AND (deadline IS NULL OR deadline > CAST(strftime('%s','now') AS INTEGER))", params![proposal.task, proposal.revision, proposal.id, proposal.request])? != 1)
            {
                return Err(StorageError::OperationFailed);
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Offline owner closure; never grants authority or requeues a parked step.
    pub fn close_tool_proposal(&mut self, id: &str, evidence: &str) -> Result<(), StorageError> {
        if evidence.trim().is_empty() || evidence.len() > 1024 {
            return Err(StorageError::OperationFailed);
        }
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let proposal: Option<(String, i64, String)> = tx.query_row("SELECT p.task_id, p.revision, CASE WHEN p.status='denied' THEN 'denied' ELSE 'expired' END FROM tool_proposals p JOIN task_queue q ON q.task_id=p.task_id AND q.revision=p.revision AND q.wait_key=p.id AND q.wait_request=p.request JOIN tasks t ON t.id=p.task_id AND t.version=p.revision JOIN agent_runtime r ON r.task_id=p.task_id AND r.revision=p.revision WHERE p.id=?1 AND (p.status='denied' OR (p.status='pending' AND p.expires <= CAST(strftime('%s','now') AS INTEGER))) AND (q.state='waiting_approval' OR (q.state='paused' AND q.paused_from='waiting_approval')) AND q.claim_token IS NULL AND r.pending=0 AND r.terminal=0 AND r.closed=0 AND NOT EXISTS (SELECT 1 FROM agent_runtime x WHERE x.task_id=p.task_id AND x.revision!=p.revision) AND NOT EXISTS (SELECT 1 FROM task_resource_locks WHERE task_id=p.task_id) AND NOT EXISTS (SELECT 1 FROM inference_budget WHERE pending=1) AND NOT EXISTS (SELECT 1 FROM tool_executions WHERE pending=1) AND NOT EXISTS (SELECT 1 FROM tool_approvals a JOIN tool_executions e ON e.approval_id=a.id WHERE a.task_id=p.task_id) AND NOT EXISTS (SELECT 1 FROM tool_approvals WHERE id=p.id)", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
        let (task, revision, reason) = proposal.ok_or(StorageError::OperationFailed)?;
        if tx.execute("UPDATE agent_runtime SET closed=1 WHERE task_id=?1 AND revision=?2 AND pending=0 AND terminal=0 AND closed=0", params![task, revision])? != 1
            || tx.execute("UPDATE task_queue SET state='closed', paused_from=NULL WHERE task_id=?1 AND revision=?2", params![task, revision])? != 1 {
            return Err(StorageError::OperationFailed);
        }
        let event = serde_json::json!({"type":"proposal_closed", "proposal":id, "reason":reason, "evidence":evidence}).to_string();
        tx.execute("INSERT INTO events (task_id, event, revision, occurred_at) VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))", params![task, event, revision])?;
        tx.commit()?;
        Ok(())
    }

    /// Trusted owner only. Waiting never dispatches work or grants tool authority.
    pub fn queue_wait(
        &mut self,
        task: &str,
        revision: i64,
        event: &str,
        request: Option<&crate::tool_policy::ToolRequest>,
    ) -> Result<(), StorageError> {
        if event.is_empty() || event.len() > 1024 {
            return Err(StorageError::OperationFailed);
        }
        let request = request
            .map(serde_json::to_string)
            .transpose()
            .map_err(|_| StorageError::OperationFailed)?;
        let state = if request.is_some() {
            "waiting_approval"
        } else {
            "waiting_event"
        };
        let changed = self.db.execute("UPDATE task_queue SET state=?4, wait_key=?3, wait_request=?5 WHERE task_id=?1 AND revision=?2 AND wait_key IS NULL AND wait_request IS NULL AND state='queued' AND EXISTS (SELECT 1 FROM tasks WHERE id=?1 AND version=?2) AND NOT EXISTS (SELECT 1 FROM task_resource_locks WHERE task_id=?1)", params![task, revision, event, state, request])?;
        if changed != 1 {
            return Err(StorageError::OperationFailed);
        }
        Ok(())
    }

    /// Trusted owner supplies the exact expected event or approval ID. Approval waits
    /// additionally require the unconsumed, unexpired R05 approval for the exact request.
    pub fn queue_signal(
        &mut self,
        task: &str,
        revision: i64,
        key: &str,
    ) -> Result<(), StorageError> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_restore_quarantine WHERE task_id=?1)",
            [task],
            |r| r.get(0),
        )? {
            return Err(StorageError::ReconciliationRequired);
        }
        let now = i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| StorageError::OperationFailed)?
                .as_secs(),
        )
        .map_err(|_| StorageError::OperationFailed)?;
        let changed = tx.execute("UPDATE task_queue SET state='queued', wait_key=CASE WHEN state='waiting_event' THEN NULL ELSE wait_key END, wait_request=CASE WHEN state='waiting_event' THEN NULL ELSE wait_request END WHERE task_id=?1 AND revision=?2 AND wait_key=?3 AND EXISTS (SELECT 1 FROM tasks WHERE id=?1 AND version=?2) AND (state='waiting_event' OR (state='waiting_approval' AND NOT EXISTS (SELECT 1 FROM tool_proposals p WHERE p.id=task_queue.wait_key) AND EXISTS (SELECT 1 FROM tool_approvals a WHERE a.id=?3 AND a.task_id=?1 AND a.revision=?2 AND a.request=task_queue.wait_request AND a.consumed=0 AND a.expires>?4)))", params![task, revision, key, now])?;
        if changed != 1 {
            return Err(StorageError::OperationFailed);
        }
        tx.commit()?;
        Ok(())
    }

    /// Pausing is allowed only before dispatch; it preserves the wait and checkpoint.
    pub fn queue_pause(
        &mut self,
        task: &str,
        revision: i64,
        checkpoint: &str,
    ) -> Result<(), StorageError> {
        if checkpoint.is_empty() || checkpoint.len() > 4096 {
            return Err(StorageError::OperationFailed);
        }
        let changed = self.db.execute("UPDATE task_queue SET paused_from=state, state='paused', checkpoint=?3 WHERE task_id=?1 AND state IN ('queued','waiting_event','waiting_approval') AND revision=?2 AND EXISTS (SELECT 1 FROM tasks WHERE id=?1 AND version=?2) AND NOT EXISTS (SELECT 1 FROM task_resource_locks WHERE task_id=?1)", params![task, revision, checkpoint])?;
        if changed != 1 {
            return Err(StorageError::OperationFailed);
        }
        Ok(())
    }

    /// Restores the previous wait, never a running claim or automatic execution.
    pub fn queue_resume(&mut self, task: &str, revision: i64) -> Result<(), StorageError> {
        let changed = self.db.execute("UPDATE task_queue SET state=paused_from, paused_from=NULL WHERE task_id=?1 AND revision=?2 AND state='paused' AND paused_from IN ('queued','waiting_event','waiting_approval') AND EXISTS (SELECT 1 FROM tasks WHERE id=?1 AND version=?2) AND NOT EXISTS (SELECT 1 FROM task_restore_quarantine WHERE task_id=?1)", params![task, revision])?;
        if changed != 1 {
            return Err(StorageError::OperationFailed);
        }
        Ok(())
    }

    /// Cancel durably; a running claim retains its lock until owner reconciliation.
    pub fn queue_cancel(&mut self, task: &str, revision: i64) -> Result<(), StorageError> {
        let changed = self.db.execute("UPDATE task_queue SET state='cancelled' WHERE task_id=?1 AND state IN ('queued','waiting_event','waiting_approval','paused','running') AND revision=?2 AND EXISTS (SELECT 1 FROM tasks WHERE id=?1 AND version=?2) AND (state='running' OR NOT EXISTS (SELECT 1 FROM task_resource_locks WHERE task_id=?1))", params![task, revision])?;
        if changed != 1 {
            return Err(StorageError::OperationFailed);
        }
        Ok(())
    }

    // Trusted owner only. Grants cover one exact canonical mock read request.
    #[allow(clippy::too_many_arguments)]
    pub fn issue_diagnostic_grant(
        &mut self,
        id: &str,
        task: &str,
        revision: i64,
        request: &crate::tool_policy::ToolRequest,
        expires: std::time::SystemTime,
        max_calls: u32,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<(), StorageError> {
        let expires = i64::try_from(
            expires
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| StorageError::OperationFailed)?
                .as_secs(),
        )
        .map_err(|_| StorageError::OperationFailed)?;
        if id.is_empty()
            || id.len() > 128
            || task.is_empty()
            || revision < 0
            || !(1..=100).contains(&max_calls)
            || request.tool != "read"
            || request.action != "read"
            || request.resource.len() > 128
            || !flat_mock(&request.resource)
            || crate::tool_policy::validate_tool(&request.tool, &request.arguments).is_err()
        {
            return Err(StorageError::OperationFailed);
        }
        let request = serde_json::to_string(request).map_err(|_| StorageError::OperationFailed)?;
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(StorageError::OperationFailed);
        }
        let changed = tx.execute("INSERT INTO diagnostic_grants (id, task_id, revision, request, expires, remaining) SELECT ?1, id, version, ?4, ?5, ?6 FROM tasks WHERE id=?2 AND version=?3 AND ?5 > CAST(strftime('%s','now') AS INTEGER) AND NOT EXISTS (SELECT 1 FROM task_restore_quarantine WHERE task_id=?2)", params![id,task,revision,request,expires,max_calls])?;
        if changed != 1 || cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(StorageError::OperationFailed);
        }
        let event = serde_json::json!({"type":"diagnostic_grant_issued", "grant_id":id,"max_calls":max_calls}).to_string();
        tx.execute("INSERT INTO events (task_id,event,revision,occurred_at) VALUES (?1,?2,?3,strftime('%Y-%m-%dT%H:%M:%fZ','now'))", params![task,event,revision])?;
        tx.commit()?;
        Ok(())
    }

    /// Revoke remaining grant uses without altering admitted intents or charges.
    pub fn revoke_diagnostic_grant(
        &mut self,
        id: &str,
        task: &str,
        revision: i64,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<(), StorageError> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(StorageError::OperationFailed);
        }
        let remaining: i64 = tx.query_row(
            "SELECT remaining FROM diagnostic_grants WHERE id=?1 AND task_id=?2 AND revision=?3",
            params![id, task, revision], |row| row.get(0),
        ).map_err(|_| StorageError::OperationFailed)?;
        tx.execute(
            "UPDATE diagnostic_grants SET remaining=0 WHERE id=?1 AND task_id=?2 AND revision=?3",
            params![id, task, revision],
        )?;
        let event = serde_json::json!({"type":"diagnostic_grant_revoked","grant_id":id,"remaining":remaining}).to_string();
        tx.execute("INSERT INTO events (task_id,event,revision,occurred_at) VALUES (?1,?2,?3,strftime('%Y-%m-%dT%H:%M:%fZ','now'))", params![task,event,revision])?;
        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(StorageError::OperationFailed);
        }
        tx.commit()?;
        Ok(())
    }

    // Trusted owner only: untrusted requests must never reach this method.
    pub fn issue_tool_approval(
        &mut self,
        id: &str,
        task: &str,
        revision: i64,
        request: &crate::tool_policy::ToolRequest,
        expires: std::time::SystemTime,
    ) -> Result<(), StorageError> {
        self.issue_tool_approval_cancellable(id, task, revision, request, expires, None)
    }

    pub fn issue_tool_approval_cancellable(
        &mut self,
        id: &str,
        task: &str,
        revision: i64,
        request: &crate::tool_policy::ToolRequest,
        expires: std::time::SystemTime,
        cancelled: Option<&std::sync::atomic::AtomicBool>,
    ) -> Result<(), StorageError> {
        let expires = i64::try_from(
            expires
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| StorageError::OperationFailed)?
                .as_secs(),
        )
        .map_err(|_| StorageError::OperationFailed)?;
        if id.is_empty()
            || task.is_empty()
            || revision < 0
            || !crate::tool_policy::valid_action(&request.tool, &request.action)
            || !crate::tool_policy::valid_target(&request.tool, &request.resource)
            || crate::tool_policy::validate_tool(&request.tool, &request.arguments).is_err()
        {
            return Err(StorageError::OperationFailed);
        }
        let request = serde_json::to_string(request).map_err(|_| StorageError::OperationFailed)?;
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let now = i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| StorageError::OperationFailed)?
                .as_secs(),
        )
        .map_err(|_| StorageError::OperationFailed)?;
        if expires <= now || cancelled.is_some_and(|c| c.load(std::sync::atomic::Ordering::Relaxed))
        {
            return Err(StorageError::OperationFailed);
        }
        let changed = tx.execute("INSERT INTO tool_approvals (id, task_id, revision, request, expires) SELECT ?1, id, version, ?4, ?5 FROM tasks WHERE id = ?2 AND version = ?3 AND NOT EXISTS (SELECT 1 FROM task_restore_quarantine WHERE task_id=?2)", params![id, task, revision, request, expires])?;
        if changed != 1 {
            return Err(StorageError::OperationFailed);
        }
        tx.commit()?;
        Ok(())
    }

    /// Initialize only a newly created workspace, atomically recording the owner choice.
    pub fn provision_tool_budget(&mut self, limit: u64) -> Result<(), StorageError> {
        let limit = i64::try_from(limit).map_err(|_| StorageError::OperationFailed)?;
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO tool_budget (id, call_limit) VALUES (1, ?1)",
            [limit],
        )?;
        tx.execute("INSERT INTO budget_audit (kind, old_limit, new_limit, accounted, occurred_at) VALUES ('tool_provision', 0, ?1, 0, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))", [limit])?;
        tx.commit()?;
        Ok(())
    }

    pub fn restore_pending(&self) -> Result<bool, StorageError> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM inference_budget WHERE id=-1 AND pending=1)",
            [],
            |row| row.get(0),
        )?)
    }

    pub fn pending_inference(&self) -> Result<Vec<serde_json::Value>, StorageError> {
        let mut stmt = self.db.prepare("SELECT id, tokens, task_id, revision FROM inference_budget WHERE pending=1 ORDER BY id")?;
        let rows = stmt.query_map([], |r| Ok(serde_json::json!({"id": r.get::<_, i64>(0)?, "tokens": r.get::<_, i64>(1)?, "task_id": r.get::<_, Option<String>>(2)?, "revision": r.get::<_, Option<i64>>(3)?})))?.collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Offline owner settlement includes legacy reservation 0, never marker -1.
    pub fn reconcile_inference(
        &mut self,
        id: i64,
        expected: u64,
        charge: u64,
        evidence: &str,
    ) -> Result<(), StorageError> {
        if id < 0 {
            return Err(StorageError::OperationFailed);
        }
        self.reconcile_inference_row(id, expected, charge, 0, evidence)
    }

    /// Offline owner attestation of omitted usage, in addition to the snapshot.
    pub fn reconcile_restore_marker(
        &mut self,
        expected: u64,
        charge: u64,
        omitted_tool_calls: u64,
        evidence: &str,
    ) -> Result<(), StorageError> {
        self.reconcile_inference_row(-1, expected, charge, omitted_tool_calls, evidence)
    }

    fn reconcile_inference_row(
        &mut self,
        id: i64,
        expected: u64,
        charge: u64,
        omitted_tool_calls: u64,
        evidence: &str,
    ) -> Result<(), StorageError> {
        let expected = i64::try_from(expected).map_err(|_| StorageError::OperationFailed)?;
        let charge = i64::try_from(charge).map_err(|_| StorageError::OperationFailed)?;
        let omitted_tool_calls =
            i64::try_from(omitted_tool_calls).map_err(|_| StorageError::OperationFailed)?;
        if charge < expected || evidence.trim().is_empty() || evidence.len() > 1024 {
            return Err(StorageError::OperationFailed);
        }
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (task, revision): (Option<String>, Option<i64>) = tx.query_row("SELECT task_id, revision FROM inference_budget WHERE id=?1 AND pending=1 AND tokens=?2", params![id, expected], |r| Ok((r.get(0)?, r.get(1)?)))?;
        let kind = serde_json::json!({"type":"inference_reconciliation", "id":id, "task_id":task, "revision":revision, "omitted_tool_calls":omitted_tool_calls, "evidence":evidence}).to_string();
        if id == -1
            && omitted_tool_calls > 0
            && tx.execute(
                "UPDATE tool_budget SET used=used+?1 WHERE id=1 AND used <= 9223372036854775807-?1",
                [omitted_tool_calls],
            )? != 1
        {
            return Err(StorageError::OperationFailed);
        }
        if tx.execute("UPDATE inference_budget SET tokens=?1, pending=0 WHERE id=?2 AND tokens=?3 AND pending=1", params![charge, id, expected])? != 1 {
            return Err(StorageError::OperationFailed);
        }
        tx.execute("INSERT INTO budget_audit (kind, old_limit, new_limit, accounted, occurred_at) VALUES (?1, ?2, ?3, ?2, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))", params![kind, expected, charge])?;
        tx.commit()?;
        Ok(())
    }

    /// Offline trusted-owner maintenance; caller must stop all workers and clients.
    pub fn update_budget(
        &mut self,
        kind: &str,
        expected: u64,
        new: u64,
    ) -> Result<(), StorageError> {
        let expected = i64::try_from(expected).map_err(|_| StorageError::OperationFailed)?;
        let new = i64::try_from(new).map_err(|_| StorageError::OperationFailed)?;
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (old, accounted): (i64, i64) = match kind {
            "inference" => (
                tx.query_row(
                    "SELECT tokens FROM inference_budget_limit WHERE id=1",
                    [],
                    |r| r.get(0),
                )?,
                tx.query_row(
                    "SELECT coalesce(sum(tokens), 0) FROM inference_budget",
                    [],
                    |r| r.get(0),
                )?,
            ),
            "tool" => tx.query_row(
                "SELECT call_limit, used FROM tool_budget WHERE id=1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?,
            _ => return Err(StorageError::OperationFailed),
        };
        if old != expected || new < accounted || new == old {
            return Err(StorageError::OperationFailed);
        }
        match kind {
            "inference" => tx.execute(
                "UPDATE inference_budget_limit SET tokens=?1 WHERE id=1 AND tokens=?2",
                params![new, expected],
            )?,
            "tool" => tx.execute(
                "UPDATE tool_budget SET call_limit=?1 WHERE id=1 AND call_limit=?2",
                params![new, expected],
            )?,
            _ => unreachable!(),
        };
        tx.execute("INSERT INTO budget_audit (kind, old_limit, new_limit, accounted, occurred_at) VALUES (?1, ?2, ?3, ?4, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))", params![kind, old, new, accounted])?;
        tx.commit()?;
        Ok(())
    }

    // All callers honor restore markers. Panel tools also wait for inference settlement.
    fn charge_call(db: &Connection, panel: bool) -> Result<bool, StorageError> {
        Ok(db.execute(
            "UPDATE tool_budget SET used = used + 1 WHERE id = 1 AND used < call_limit AND NOT EXISTS (SELECT 1 FROM inference_budget WHERE pending = 1 AND (id = -1 OR ?1))",
            [panel],
        )? == 1)
    }

    /// Charge before dispatch; an interrupted external call may already have taken effect.
    pub fn charge_panel_call(&mut self) -> Result<bool, StorageError> {
        Self::charge_call(&self.db, true)
    }

    /// Trusted owner establishes a workspace-wide call limit once.
    pub fn initialize_tool_budget(&mut self, limit: u64) -> Result<(), StorageError> {
        let limit = i64::try_from(limit).map_err(|_| StorageError::OperationFailed)?;
        self.db.execute(
            "INSERT INTO tool_budget (id, call_limit) VALUES (1, ?1)",
            [limit],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn consume_tool_approval(
        &mut self,
        id: &str,
        task: &str,
        revision: i64,
        request: &crate::tool_policy::ToolRequest,
        contract_expires: std::time::SystemTime,
        claim: Option<&WorkerClaim>,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<Option<bool>, StorageError> {
        let mut execution_id = id.to_owned();
        self.consume_tool_authority(
            id,
            task,
            revision,
            request,
            contract_expires,
            claim,
            cancelled,
            false,
            &mut execution_id,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn consume_tool_authority(
        &mut self,
        id: &str,
        task: &str,
        revision: i64,
        request: &crate::tool_policy::ToolRequest,
        contract_expires: std::time::SystemTime,
        claim: Option<&WorkerClaim>,
        cancelled: &std::sync::atomic::AtomicBool,
        grant: bool,
        execution_id: &mut String,
    ) -> Result<Option<bool>, StorageError> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(Some(false));
        }
        let pending: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM tool_executions WHERE pending = 1) OR EXISTS(SELECT 1 FROM inference_budget WHERE pending = 1 AND id >= 0)",
            [],
            |row| row.get(0),
        )?;
        if pending
            && (claim.is_none()
                || !matches!(request.tool.as_str(), "read" | "write")
                || !crate::tool_policy::valid_action(&request.tool, &request.action)
                || !independent_pending(&tx, task, &request.resource)?)
        {
            return Ok(None);
        }
        if !claim_authorized(&tx, task, revision, claim)? {
            return Ok(Some(false));
        }
        if matches!(request.tool.as_str(), "read" | "write")
            && (!crate::tool_policy::valid_target(&request.tool, &request.resource)
                || !mock_locks_safe(&tx)?)
        {
            return Ok(Some(false));
        }
        // A claimed task may proceed even when other tasks await the same key;
        // an unqueued caller cannot bypass any live queue reservation.
        let conflict: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM task_resource_locks WHERE resource = ?1 AND task_id != ?2) OR EXISTS(SELECT 1 FROM task_queue WHERE task_id = ?2 AND (state != 'running' OR revision IS NOT ?3 OR resource != ?1 OR NOT EXISTS (SELECT 1 FROM task_resource_locks WHERE task_id = ?2 AND resource = ?1))) OR (NOT EXISTS (SELECT 1 FROM task_queue WHERE task_id = ?2) AND EXISTS (SELECT 1 FROM task_queue WHERE resource = ?1 AND state NOT IN ('cancelled', 'closed')))", params![request.resource, task, revision], |row| row.get(0))?;
        if conflict {
            return Ok(Some(false));
        }
        if matches!(request.tool.as_str(), "read" | "write") {
            let mismatch: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM mock_state WHERE resource = ?1 AND (data_class IS NULL OR data_class != ?2))",
                params![request.resource, mock_class(request.data_class)],
                |row| row.get(0),
            )?;
            if mismatch {
                return Ok(Some(false));
            }
        }
        if grant
            && (request.tool != "read"
                || request.action != "read"
                || !flat_mock(&request.resource)
                || crate::tool_policy::validate_tool(&request.tool, &request.arguments).is_err())
        {
            return Ok(Some(false));
        }
        let request = serde_json::to_string(request).map_err(|_| StorageError::OperationFailed)?;
        let now = i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| StorageError::OperationFailed)?
                .as_secs(),
        )
        .map_err(|_| StorageError::OperationFailed)?;
        if std::time::SystemTime::now() >= contract_expires {
            return Ok(Some(false));
        }
        if grant {
            let changed = tx.execute("UPDATE diagnostic_grants SET remaining=remaining-1 WHERE id=?1 AND task_id=?2 AND revision=?3 AND request=?4 AND expires>?5 AND remaining>0 AND EXISTS(SELECT 1 FROM tasks WHERE id=?2 AND version=?3) AND NOT EXISTS(SELECT 1 FROM task_restore_quarantine WHERE task_id=?2)", params![id,task,revision,request,now])?;
            if changed != 1 {
                return Ok(Some(false));
            }
            *execution_id = tx.query_row(
                "SELECT 'grant-use:' || lower(hex(randomblob(16)))",
                [],
                |r| r.get(0),
            )?;
            tx.execute("INSERT INTO tool_approvals (id,task_id,revision,request,expires) SELECT ?1,task_id,revision,request,expires FROM diagnostic_grants WHERE id=?2", params![execution_id.as_str(),id])?;
            let event = serde_json::json!({"type":"diagnostic_grant_consumed","grant_id":id,"approval_id":execution_id.as_str()}).to_string();
            tx.execute("INSERT INTO events (task_id,event,revision,occurred_at) VALUES (?1,?2,?3,strftime('%Y-%m-%dT%H:%M:%fZ','now'))", params![task,event,revision])?;
        }
        let id = execution_id.as_str();
        let changed = tx.execute("UPDATE tool_approvals SET consumed = 1 WHERE id = ?1 AND task_id = ?2 AND revision = ?3 AND request = ?4 AND expires > ?5 AND consumed = 0 AND EXISTS (SELECT 1 FROM tasks WHERE id = ?2 AND version = ?3) AND NOT EXISTS (SELECT 1 FROM agent_runtime WHERE task_id = ?2 AND revision = ?3 AND closed = 1) AND NOT EXISTS (SELECT 1 FROM task_queue q JOIN tool_proposals p ON p.id=q.wait_key WHERE q.task_id=?2 AND p.request=?4 AND (p.approval_id IS NOT ?1 OR p.status != 'approved' OR p.task_id != ?2 OR p.revision != ?3 OR p.expires <= ?5))", params![id, task, revision, request, now])?;
        if changed != 1 {
            return Ok(Some(false));
        }
        if !Self::charge_call(&tx, false)? {
            return Ok(Some(false));
        }
        tx.execute(
            "INSERT INTO tool_executions (approval_id, pending) VALUES (?1, 1)",
            [id],
        )?;
        let event =
            serde_json::json!({"type": "tool_execution_intent", "approval_id": id}).to_string();
        tx.execute(
            "INSERT INTO events (task_id, event, revision, occurred_at) VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))",
            params![task, event, revision],
        )?;
        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            return Ok(Some(false));
        }
        tx.commit()?;
        Ok(Some(true))
    }

    pub(crate) fn dispatch_claim_authorized(
        &self,
        task: &str,
        revision: i64,
        claim: Option<&WorkerClaim>,
    ) -> Result<bool, StorageError> {
        claim_authorized(&self.db, task, revision, claim)
    }

    pub(crate) fn tool_approval_is_fresh(&self, id: &str) -> Result<bool, StorageError> {
        let expires: i64 = self.db.query_row(
            "SELECT expires FROM tool_approvals WHERE id = ?1 AND consumed = 1",
            [id],
            |row| row.get(0),
        )?;
        let now = i64::try_from(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_err(|_| StorageError::OperationFailed)?
                .as_secs(),
        )
        .map_err(|_| StorageError::OperationFailed)?;
        Ok(expires > now)
    }

    pub(crate) fn mock_write(
        &self,
        resource: &str,
        value: &str,
        class: crate::tool_policy::DataClass,
    ) -> Result<(), StorageError> {
        let changed = self.db.execute("INSERT INTO mock_state (resource, value, data_class) VALUES (?1, ?2, ?3) ON CONFLICT(resource) DO UPDATE SET value = excluded.value WHERE mock_state.data_class = excluded.data_class", params![resource, value, mock_class(class)])?;
        if changed != 1 {
            return Err(StorageError::OperationFailed);
        }
        Ok(())
    }

    pub(crate) fn mock_read(
        &self,
        resource: &str,
        class: crate::tool_policy::DataClass,
    ) -> Result<Option<String>, StorageError> {
        let row: Option<(String, Option<String>)> = self
            .db
            .query_row(
                "SELECT value, data_class FROM mock_state WHERE resource = ?1",
                [resource],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        match row {
            None => Ok(None),
            Some((value, Some(stored))) if stored == mock_class(class) => Ok(Some(value)),
            _ => Err(StorageError::OperationFailed),
        }
    }

    pub(crate) fn record_tool_outcome(
        &mut self,
        id: &str,
        task: &str,
        revision: i64,
    ) -> Result<(), StorageError> {
        let event = serde_json::json!({"type": "tool_execution_outcome", "approval_id": id, "outcome": "succeeded"}).to_string();
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if tx.execute(
            "UPDATE tool_executions SET pending = 0 WHERE approval_id = ?1 AND pending = 1",
            [id],
        )? != 1
        {
            return Err(StorageError::OperationFailed);
        }
        tx.execute(
            "INSERT INTO events (task_id, event, revision, occurred_at) VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))",
            params![task, event, revision],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Trusted owner only: stop all clients, preserve a backup, and obtain
    /// exclusive maintenance access before resolving without replay or refund.
    pub fn reconcile_tool_execution(
        &mut self,
        id: &str,
        outcome: ReconciliationOutcome,
    ) -> Result<(), StorageError> {
        if matches!(outcome, ReconciliationOutcome::Unknown) {
            return Err(StorageError::OperationFailed);
        }
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let (task, revision): (String, i64) = tx.query_row(
            "SELECT a.task_id, a.revision FROM tool_approvals a JOIN tool_executions e ON e.approval_id = a.id WHERE a.id = ?1 AND a.consumed = 1 AND e.pending = 1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        if tx.execute(
            "UPDATE tool_executions SET pending = 0 WHERE approval_id = ?1 AND pending = 1",
            [id],
        )? != 1
        {
            return Err(StorageError::OperationFailed);
        }
        let event = serde_json::json!({"type": "tool_execution_reconciliation", "approval_id": id, "outcome": outcome}).to_string();
        tx.execute(
            "INSERT INTO events (task_id, event, revision, occurred_at) VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))",
            params![task, event, revision],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Atomically reserve a conservative token allowance across all processes.
    pub fn reserve_tokens(&mut self, limit: u64, amount: u64) -> Result<Option<i64>, StorageError> {
        self.reserve_tokens_for_task(limit, amount, None)
    }

    pub fn reserve_tokens_for_task(
        &mut self,
        limit: u64,
        amount: u64,
        task: Option<(&str, i64)>,
    ) -> Result<Option<i64>, StorageError> {
        self.reserve_tokens_with_claim(limit, amount, task, None)
    }

    pub fn reserve_tokens_with_claim(
        &mut self,
        limit: u64,
        amount: u64,
        task: Option<(&str, i64)>,
        claim: Option<&WorkerClaim>,
    ) -> Result<Option<i64>, StorageError> {
        self.reserve_inference(limit, &[amount], task, claim, false)
            .map(|ids| ids.map(|ids| ids[0]))
    }

    pub fn reserve_side_tokens(
        &mut self,
        limit: u64,
        amount: u64,
        session: (&str, i64),
    ) -> Result<Option<i64>, StorageError> {
        self.reserve_inference(limit, &[amount], Some(session), None, true)
            .map(|ids| ids.map(|ids| ids[0]))
    }

    /// One admission, with a durable reservation per call in submission order.
    pub fn reserve_panel_batch(
        &mut self,
        limit: u64,
        amounts: &[u64],
    ) -> Result<Option<Vec<i64>>, StorageError> {
        if !(1..=4).contains(&amounts.len()) || amounts.contains(&0) {
            return Err(StorageError::OperationFailed);
        }
        self.reserve_inference(limit, amounts, None, None, false)
    }

    fn reserve_inference(
        &mut self,
        limit: u64,
        amounts: &[u64],
        task: Option<(&str, i64)>,
        claim: Option<&WorkerClaim>,
        side: bool,
    ) -> Result<Option<Vec<i64>>, StorageError> {
        let limit = i64::try_from(limit).map_err(|_| StorageError::OperationFailed)?;
        let amount = amounts
            .iter()
            .try_fold(0_u64, |sum, &n| sum.checked_add(n))
            .and_then(|sum| i64::try_from(sum).ok())
            .ok_or(StorageError::OperationFailed)?;
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if side && context::side_busy(&tx)? {
            return Ok(None);
        }
        if let Some((task, revision)) = task {
            if !claim_authorized(&tx, task, revision, claim)? {
                return Err(StorageError::OperationFailed);
            }
        } else if claim.is_some() {
            return Err(StorageError::OperationFailed);
        }
        tx.execute(
            "INSERT OR IGNORE INTO inference_budget_limit (id, tokens) VALUES (1, ?1)",
            [limit],
        )?;
        let matches: bool = tx.query_row(
            "SELECT coalesce(tokens = ?1, 0) FROM inference_budget_limit WHERE id = 1",
            [limit],
            |r| r.get(0),
        )?;
        if !matches {
            return Err(StorageError::OperationFailed);
        }
        // Never admit a second wave while any earlier usage is unknown.
        let pending: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM inference_budget WHERE pending = 1)",
            [],
            |r| r.get(0),
        )?;
        if pending {
            tx.commit()?;
            return Ok(None);
        }
        let (used, last): (i64, i64) = tx.query_row(
            "SELECT coalesce(sum(tokens), 0), coalesce(max(id), 0) FROM inference_budget",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if amount > limit || used > limit - amount {
            tx.commit()?;
            return Ok(None);
        }
        // SQLite's implicit rowid would follow a lone restore marker (-1) with 0.
        let mut id = last.max(0);
        let mut ids = Vec::with_capacity(amounts.len());
        for &tokens in amounts {
            let tokens = i64::try_from(tokens).map_err(|_| StorageError::OperationFailed)?;
            id = id.checked_add(1).ok_or(StorageError::OperationFailed)?;
            tx.execute(
                "INSERT INTO inference_budget (id, tokens, task_id, revision) VALUES (?1, ?2, ?3, ?4)",
                params![id, tokens, task.map(|t| t.0), task.map(|t| t.1)],
            )?;
            ids.push(id);
        }
        tx.commit()?;
        Ok(Some(ids))
    }

    pub fn inference_claim_authorized(
        &self,
        task: &str,
        revision: i64,
        claim: Option<&WorkerClaim>,
    ) -> Result<bool, StorageError> {
        claim_authorized(&self.db, task, revision, claim)
    }

    /// Replace a reservation only after terminal usage has been validated.
    pub fn settle_tokens(&mut self, id: i64, tokens: u64) -> Result<(), StorageError> {
        let tokens = i64::try_from(tokens).map_err(|_| StorageError::OperationFailed)?;
        if self.db.execute(
            "UPDATE inference_budget SET tokens = ?1, pending = 0 WHERE id = ?2 AND id >= 0 AND pending = 1",
            params![tokens, id],
        )? != 1
        {
            return Err(StorageError::OperationFailed);
        }
        Ok(())
    }

    pub fn create_task(
        &mut self,
        task: &Task,
        event: &str,
        evidence: &[String],
    ) -> Result<(), StorageError> {
        let evidence = evidence
            .iter()
            .map(|reference| Evidence {
                reference: reference.clone(),
                provenance: None,
                observed_at: None,
                classification: None,
            })
            .collect::<Vec<_>>();
        self.create_task_with_evidence(task, event, &evidence)
    }

    pub fn create_task_with_evidence(
        &mut self,
        task: &Task,
        event: &str,
        evidence: &[Evidence],
    ) -> Result<(), StorageError> {
        for item in evidence {
            if [&item.provenance, &item.classification]
                .into_iter()
                .flatten()
                .any(|value| value.trim().is_empty() || value.len() > 1024)
            {
                return Err(StorageError::OperationFailed);
            }
            if let Some(time) = &item.observed_at {
                let valid: bool = self.db.query_row(
                    "SELECT coalesce(strftime('%Y-%m-%dT%H:%M:%SZ', ?1, '+0 days') = ?1 OR strftime('%Y-%m-%dT%H:%M:%fZ', ?1, '+0 days') = ?1, 0)",
                    [time],
                    |row| row.get(0),
                )?;
                if !valid {
                    return Err(StorageError::OperationFailed);
                }
            }
        }
        let tx = self.db.transaction()?;
        tx.execute(
            "INSERT INTO tasks (id, version, title) VALUES (?1, ?2, ?3)",
            params![task.id, task.version, task.title],
        )?;
        tx.execute(
            "INSERT INTO events (task_id, event, revision, occurred_at) VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))",
            params![task.id, event, task.version],
        )?;
        for item in evidence {
            tx.execute(
                "INSERT INTO evidence (task_id, reference, provenance, observed_at, classification) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![task.id, item.reference, item.provenance, item.observed_at, item.classification],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn evidence_metadata(&self, task_id: &str) -> Result<Vec<Evidence>, StorageError> {
        let mut statement = self.db.prepare(
            "SELECT reference, provenance, observed_at, classification FROM evidence WHERE task_id = ?1 ORDER BY rowid",
        )?;
        let rows = statement.query_map([task_id], |row| {
            Ok(Evidence {
                reference: row.get(0)?,
                provenance: row.get(1)?,
                observed_at: row.get(2)?,
                classification: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    /// The unverified result and terminal failure commit together, before child cancellation.
    pub fn workflow_failure_before_cancel(
        &self,
        parent: &str,
        child: &str,
    ) -> Result<bool, StorageError> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM agent_runtime r JOIN events e
             ON e.task_id=r.task_id AND e.revision=r.revision
             WHERE r.task_id=?2 AND r.revision=1 AND r.terminal=1 AND r.pending=0 AND r.failures=1
             AND CASE WHEN json_valid(e.event) THEN json_extract(e.event,'$.type') END='workflow_result'
             AND e.id < (SELECT min(id) FROM events WHERE task_id=?1 AND revision=2
                         AND event='workflow_cancelled'))",
            params![parent, child],
            |r| r.get(0),
        )?)
    }

    pub fn audit_metadata(&self, task_id: &str) -> Result<Vec<AuditEvent>, StorageError> {
        let mut statement = self.db.prepare(
            "SELECT event, revision, occurred_at FROM events WHERE task_id = ?1 ORDER BY id",
        )?;
        let rows = statement.query_map([task_id], |row| {
            Ok(AuditEvent {
                event: row.get(0)?,
                revision: row.get(1)?,
                occurred_at: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<Result<Vec<_>, _>>()?)
    }

    pub fn update_task(&mut self, task: &Task, event: &str) -> Result<(), StorageError> {
        let previous = task
            .version
            .checked_sub(1)
            .ok_or(StorageError::OperationFailed)?;
        let tx = self.db.transaction()?;
        let changed = tx.execute(
            "UPDATE tasks SET version = ?1, title = ?2 WHERE id = ?3 AND version = ?4 AND NOT EXISTS (SELECT 1 FROM task_restore_quarantine WHERE task_id = ?3) AND NOT EXISTS (SELECT 1 FROM task_queue q JOIN agent_admission_guard g ON g.task_id = q.task_id AND g.revision = q.revision WHERE q.task_id = ?3 AND q.state = 'queued' AND g.closed = 1) AND NOT EXISTS (SELECT 1 FROM tool_executions e JOIN tool_approvals a ON a.id = e.approval_id WHERE e.pending = 1 AND a.task_id = ?3) AND NOT EXISTS (SELECT 1 FROM agent_runtime WHERE task_id = ?3 AND closed = 0) AND NOT EXISTS (SELECT 1 FROM agent_admission_guard g WHERE g.task_id = ?3 AND g.closed = 0 AND NOT EXISTS (SELECT 1 FROM agent_runtime r WHERE r.task_id = g.task_id AND r.revision = g.revision AND r.closed = 1))",
            params![task.version, task.title, task.id, previous],
        )?;
        if changed != 1 {
            return Err(StorageError::OperationFailed);
        }
        tx.execute(
            "INSERT INTO events (task_id, event, revision, occurred_at) VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))",
            params![task.id, event, task.version],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn append_event(&mut self, task_id: &str, event: &str) -> Result<(), StorageError> {
        let changed = self.db.execute(
            "INSERT INTO events (task_id, event, revision, occurred_at) SELECT id, ?2, version, strftime('%Y-%m-%dT%H:%M:%fZ', 'now') FROM tasks WHERE id = ?1",
            params![task_id, event],
        )?;
        if changed != 1 {
            return Err(StorageError::OperationFailed);
        }
        Ok(())
    }

    /// Trusted owner only: stop all clients and obtain exclusive maintenance access.
    pub fn reconcile_agent_runtime(
        &mut self,
        task: &str,
        revision: i64,
        outcome: ReconciliationOutcome,
        evidence: &str,
    ) -> Result<(), StorageError> {
        if matches!(outcome, ReconciliationOutcome::Unknown)
            || evidence.trim().is_empty()
            || evidence.len() > 1024
        {
            return Err(StorageError::OperationFailed);
        }
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let changed = tx.execute(
            "UPDATE agent_runtime SET closed = 1 WHERE task_id = ?1 AND revision = ?2 AND closed = 0 AND EXISTS (SELECT 1 FROM tasks WHERE id = ?1 AND version = ?2) AND NOT EXISTS (SELECT 1 FROM tool_executions e JOIN tool_approvals a ON a.id = e.approval_id WHERE a.task_id = ?1 AND e.pending = 1)",
            params![task, revision],
        )?;
        let changed = if changed == 0 {
            tx.execute("UPDATE agent_admission_guard SET closed = 1 WHERE task_id = ?1 AND revision = ?2 AND closed = 0 AND EXISTS (SELECT 1 FROM tasks WHERE id = ?1 AND version = ?2) AND NOT EXISTS (SELECT 1 FROM agent_runtime WHERE task_id = ?1 AND revision = ?2) AND NOT EXISTS (SELECT 1 FROM tool_executions e JOIN tool_approvals a ON a.id = e.approval_id WHERE a.task_id = ?1 AND e.pending = 1)", params![task, revision])?
        } else {
            changed
        };
        if changed != 1 {
            return Err(StorageError::OperationFailed);
        }
        tx.execute(
            "UPDATE agent_admission_guard SET closed = 1 WHERE task_id = ?1 AND revision = ?2",
            params![task, revision],
        )?;
        context::discard(&tx, task, revision)?;
        let event = serde_json::json!({"type": "agent_runtime_reconciliation", "outcome": outcome, "evidence": evidence}).to_string();
        tx.execute(
            "INSERT INTO events (task_id, event, revision, occurred_at) VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))",
            params![task, event, revision],
        )?;
        tx.commit()?;
        Ok(())
    }

    // Reserve before inference; a crash leaves pending set and cannot replay work.
    /// Save a single completed, public in-process mock read; all other effects stay fenced.
    #[allow(clippy::too_many_arguments)]
    pub fn save_mock_checkpoint(
        &mut self,
        task: &str,
        revision: i64,
        approval: &str,
        request: &crate::tool_policy::ToolRequest,
        binding: &[u8; 32],
        value: &str,
        inference_bound: bool,
        cancelled: &std::sync::atomic::AtomicBool,
        expires: std::time::SystemTime,
    ) -> Result<Option<Vec<u8>>, StorageError> {
        self.save_mock_checkpoint_with_claim(
            task,
            revision,
            approval,
            request,
            binding,
            value,
            inference_bound,
            cancelled,
            expires,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_mock_checkpoint_with_claim(
        &mut self,
        task: &str,
        revision: i64,
        approval: &str,
        request: &crate::tool_policy::ToolRequest,
        binding: &[u8; 32],
        value: &str,
        inference_bound: bool,
        cancelled: &std::sync::atomic::AtomicBool,
        expires: std::time::SystemTime,
        claim: Option<&WorkerClaim>,
    ) -> Result<Option<Vec<u8>>, StorageError> {
        if request.tool != "read"
            || request.action != "read"
            || request.data_class != crate::tool_policy::DataClass::Public
            || value.len() > 16384
            || !flat_mock(&request.resource)
        {
            return Ok(None);
        }
        let canonical =
            serde_json::to_string(request).map_err(|_| StorageError::OperationFailed)?;
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if cancelled.load(std::sync::atomic::Ordering::Relaxed)
            || std::time::SystemTime::now() >= expires
            || !claim_authorized(&tx, task, revision, claim)?
        {
            return Ok(None);
        }
        let binding = effective_mock_binding(&tx, binding, inference_bound)?;
        use sha2::{Digest, Sha256};
        use std::io::Read;
        let mut token = vec![0u8; 32];
        std::fs::File::open("/dev/urandom")
            .and_then(|mut f| f.read_exact(&mut token))
            .map_err(|_| StorageError::OperationFailed)?;
        let mut token_hash = Sha256::digest(&token).to_vec();
        if let Some(claim) = claim {
            token_hash.extend_from_slice(&Sha256::digest(&claim.token));
        }

        let changed = tx.execute("INSERT INTO mock_observation_checkpoint(task_id,revision,binding,value,live_token) SELECT ?1,?2,?3,?4,?8 WHERE EXISTS(SELECT 1 FROM agent_runtime r JOIN tasks t ON t.id=r.task_id AND t.version=r.revision JOIN tool_approvals a ON a.task_id=r.task_id AND a.revision=r.revision JOIN tool_executions e ON e.approval_id=a.id JOIN mock_state m ON m.resource=?7 AND m.data_class='public' AND m.value=?4 WHERE r.task_id=?1 AND r.revision=?2 AND r.steps=1 AND r.pending=1 AND r.terminal=0 AND r.closed=0 AND a.id=?5 AND a.request=?6 AND a.consumed=1 AND e.pending=0) AND NOT EXISTS(SELECT 1 FROM tool_executions WHERE pending=1) AND NOT EXISTS(SELECT 1 FROM inference_budget WHERE pending=1)", params![task, revision, binding.as_slice(), value, approval, canonical, request.resource, token_hash.as_slice()])?;
        if cancelled.load(std::sync::atomic::Ordering::Relaxed)
            || std::time::SystemTime::now() >= expires
        {
            return Ok(None);
        }
        tx.commit()?;
        Ok((changed == 1).then_some(token))
    }

    /// Read the exact state that an owner will be asked to authorize.
    pub fn inspect_mock_resume(
        &self,
        task: &str,
        revision: i64,
        binding: &[u8; 32],
        inference_bound: bool,
    ) -> Result<Option<serde_json::Value>, StorageError> {
        let binding = effective_mock_binding(&self.db, binding, inference_bound)?;
        mock_resume_snapshot(&self.db, task, revision, &binding)
    }

    /// Confirm recovery only against the exact saved contract and current budget.
    #[allow(clippy::too_many_arguments)]
    pub fn authorize_mock_resume(
        &mut self,
        task: &str,
        revision: i64,
        binding: &[u8; 32],
        inference_bound: bool,
        expected: &serde_json::Value,
        cancelled: &std::sync::atomic::AtomicBool,
        expires: std::time::SystemTime,
    ) -> Result<bool, StorageError> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let binding = effective_mock_binding(&tx, binding, inference_bound)?;
        if cancelled.load(std::sync::atomic::Ordering::Relaxed)
            || std::time::SystemTime::now() >= expires
            || !claim_authorized(&tx, task, revision, None)?
            || mock_resume_snapshot(&tx, task, revision, &binding)?.as_ref() != Some(expected)
        {
            return Ok(false);
        }
        let changed = tx.execute("UPDATE mock_observation_checkpoint SET live_token=NULL, authorized=1, budget_used=(SELECT used FROM tool_budget WHERE id=1), budget_limit=(SELECT call_limit FROM tool_budget WHERE id=1), budget_event=(SELECT coalesce(max(id),0) FROM budget_audit WHERE kind='tool') WHERE task_id=?1 AND revision=?2 AND binding=?3 AND consumed=0 AND (authorized=0 OR budget_used IS NOT (SELECT used FROM tool_budget WHERE id=1) OR budget_limit IS NOT (SELECT call_limit FROM tool_budget WHERE id=1) OR budget_event IS NOT (SELECT coalesce(max(id),0) FROM budget_audit WHERE kind='tool')) AND EXISTS(SELECT 1 FROM agent_runtime r JOIN tasks t ON t.id=r.task_id AND t.version=r.revision JOIN tool_budget b ON b.id=1 WHERE r.task_id=?1 AND r.revision=?2 AND r.steps=1 AND r.pending=1 AND r.closed=0 AND r.terminal=0 AND r.steps<r.max_steps AND r.failures<r.max_failures AND b.used<b.call_limit) AND NOT EXISTS(SELECT 1 FROM tool_executions WHERE pending=1) AND NOT EXISTS(SELECT 1 FROM inference_budget WHERE pending=1)", params![task, revision, binding.as_slice()])?;
        if changed == 1 {
            tx.execute("INSERT INTO events(task_id,event,revision,occurred_at) VALUES (?1, '{\"type\":\"checkpoint_resume_authorized\"}', ?2, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))", params![task, revision])?;
        }
        if cancelled.load(std::sync::atomic::Ordering::Relaxed)
            || std::time::SystemTime::now() >= expires
        {
            return Ok(false);
        }
        tx.commit()?;
        Ok(changed == 1)
    }

    /// Offline owner reconciliation: caller must stop and reconcile every old process.
    #[allow(clippy::too_many_arguments)]
    pub fn authorize_queued_mock_resume(
        &mut self,
        task: &str,
        revision: i64,
        resource: &str,
        binding: &[u8; 32],
        inference_bound: bool,
        expected: &serde_json::Value,
        cancelled: &std::sync::atomic::AtomicBool,
        expires: std::time::SystemTime,
    ) -> Result<Option<WorkerClaim>, StorageError> {
        use sha2::{Digest, Sha256};
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let binding = effective_mock_binding(&tx, binding, inference_bound)?;
        if cancelled.load(std::sync::atomic::Ordering::Relaxed)
            || std::time::SystemTime::now() >= expires
            || mock_resume_snapshot(&tx, task, revision, &binding)?.as_ref() != Some(expected)
        {
            return Ok(None);
        }
        let old: Option<(i64, Vec<u8>, Vec<u8>)> = tx.query_row("SELECT q.claim_generation,q.claim_token,c.live_token FROM task_queue q JOIN task_resource_locks l ON l.task_id=q.task_id AND l.resource=q.resource JOIN mock_observation_checkpoint c ON c.task_id=q.task_id AND c.revision=q.revision JOIN agent_runtime r ON r.task_id=q.task_id AND r.revision=q.revision JOIN tasks t ON t.id=q.task_id AND t.version=q.revision JOIN tool_budget b ON b.id=1 WHERE q.task_id=?1 AND q.revision=?2 AND q.resource=?3 AND q.state='running' AND q.claim_token IS NOT NULL AND (q.deadline IS NULL OR q.deadline>CAST(strftime('%s','now') AS INTEGER)) AND c.binding=?4 AND c.consumed=0 AND r.steps=1 AND r.pending=1 AND r.terminal=0 AND r.closed=0 AND r.steps<r.max_steps AND r.failures<r.max_failures AND b.used<b.call_limit AND NOT EXISTS(SELECT 1 FROM task_restore_quarantine WHERE task_id=?1) AND NOT EXISTS(SELECT 1 FROM tool_executions WHERE pending=1) AND NOT EXISTS(SELECT 1 FROM inference_budget WHERE pending=1)", params![task,revision,resource,binding.as_slice()], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        let Some((generation, old_token, saved)) = old else {
            return Ok(None);
        };
        if saved.len() != 64 || saved[32..] != Sha256::digest(&old_token)[..] {
            return Ok(None);
        }
        let changed = tx.execute("UPDATE task_queue SET claim_generation=claim_generation+1, claim_token=randomblob(32) WHERE task_id=?1 AND state='running' AND claim_generation=?2 AND claim_token=?3", params![task,generation,old_token])?;
        if changed != 1 {
            return Ok(None);
        }
        let (generation, token): (i64, Vec<u8>) = tx.query_row(
            "SELECT claim_generation,claim_token FROM task_queue WHERE task_id=?1",
            [task],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let mut provenance = saved[..32].to_vec();
        provenance.extend_from_slice(&Sha256::digest(&token));
        tx.execute("UPDATE mock_observation_checkpoint SET live_token=?3, authorized=1, budget_used=(SELECT used FROM tool_budget WHERE id=1), budget_limit=(SELECT call_limit FROM tool_budget WHERE id=1), budget_event=(SELECT coalesce(max(id),0) FROM budget_audit WHERE kind='tool') WHERE task_id=?1 AND revision=?2 AND consumed=0", params![task,revision,provenance])?;
        tx.execute("INSERT INTO events(task_id,event,revision,occurred_at) VALUES (?1, '{\"type\":\"offline_queued_checkpoint_resume_authorized\"}', ?2, strftime('%Y-%m-%dT%H:%M:%fZ','now'))", params![task,revision])?;
        if cancelled.load(std::sync::atomic::Ordering::Relaxed)
            || std::time::SystemTime::now() >= expires
        {
            return Ok(None);
        }
        tx.commit()?;
        Ok(Some(WorkerClaim {
            task: task.to_owned(),
            generation,
            token,
        }))
    }

    /// Atomically take the checkpoint: the winner alone may advance; crashes thereafter quarantine.
    #[allow(clippy::too_many_arguments)]
    pub fn take_mock_checkpoint(
        &mut self,
        task: &str,
        revision: i64,
        binding: &[u8; 32],
        inference_bound: bool,
        live_token: Option<&[u8]>,
        cancelled: &std::sync::atomic::AtomicBool,
        expires: std::time::SystemTime,
    ) -> Result<Option<String>, StorageError> {
        self.take_mock_checkpoint_with_claim(
            task,
            revision,
            binding,
            inference_bound,
            live_token,
            cancelled,
            expires,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn take_mock_checkpoint_with_claim(
        &mut self,
        task: &str,
        revision: i64,
        binding: &[u8; 32],
        inference_bound: bool,
        live_token: Option<&[u8]>,
        cancelled: &std::sync::atomic::AtomicBool,
        expires: std::time::SystemTime,
        claim: Option<&WorkerClaim>,
    ) -> Result<Option<String>, StorageError> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if cancelled.load(std::sync::atomic::Ordering::Relaxed)
            || std::time::SystemTime::now() >= expires
            || !claim_authorized(&tx, task, revision, claim)?
        {
            return Ok(None);
        }
        let binding = effective_mock_binding(&tx, binding, inference_bound)?;
        use sha2::{Digest, Sha256};
        let token_hash = live_token.map(|token| {
            let mut hash = Sha256::digest(token).to_vec();
            if let Some(claim) = claim {
                hash.extend_from_slice(&Sha256::digest(&claim.token));
            }
            hash
        });
        if let Some(claim) = claim {
            let saved: Option<Vec<u8>> = tx.query_row("SELECT live_token FROM mock_observation_checkpoint WHERE task_id=?1 AND revision=?2", params![task,revision], |r| r.get(0)).optional()?.flatten();
            if !saved
                .as_ref()
                .is_some_and(|s| s.len() == 64 && s[32..] == Sha256::digest(&claim.token)[..])
            {
                return Ok(None);
            }
        }
        let value: Option<String> = tx.query_row("SELECT c.value FROM mock_observation_checkpoint c JOIN agent_runtime r ON r.task_id=c.task_id AND r.revision=c.revision JOIN tasks t ON t.id=c.task_id AND t.version=c.revision JOIN tool_budget b ON b.id=1 WHERE c.task_id=?1 AND c.revision=?2 AND c.binding=?3 AND c.consumed=0 AND ((?4 IS NOT NULL AND c.authorized=0 AND c.live_token=?4) OR (?4 IS NULL AND c.authorized=1 AND c.budget_used=b.used AND c.budget_limit=b.call_limit AND c.budget_event=(SELECT coalesce(max(id),0) FROM budget_audit WHERE kind='tool'))) AND r.steps=1 AND r.pending=1 AND r.terminal=0 AND r.closed=0 AND r.steps<r.max_steps AND r.failures<r.max_failures AND NOT EXISTS(SELECT 1 FROM tool_executions WHERE pending=1) AND NOT EXISTS(SELECT 1 FROM inference_budget WHERE pending=1) AND b.used<b.call_limit", params![task, revision, binding.as_slice(), token_hash], |r| r.get(0)).optional()?;
        if value.is_some() {
            tx.execute("UPDATE mock_observation_checkpoint SET consumed=1, authorized=0, live_token=NULL, value='' WHERE task_id=?1 AND revision=?2 AND binding=?3 AND consumed=0", params![task, revision, binding.as_slice()])?;
        }
        if cancelled.load(std::sync::atomic::Ordering::Relaxed)
            || std::time::SystemTime::now() >= expires
        {
            return Ok(None);
        }
        tx.commit()?;
        Ok(value)
    }

    pub fn agent_step(
        &mut self,
        task: &str,
        revision: i64,
        steps: u32,
        failures: u32,
    ) -> Result<bool, StorageError> {
        self.agent_step_with_claim(task, revision, steps, failures, None)
    }

    pub fn agent_step_with_claim(
        &mut self,
        task: &str,
        revision: i64,
        steps: u32,
        failures: u32,
        claim: Option<&WorkerClaim>,
    ) -> Result<bool, StorageError> {
        self.agent_step_inner(task, revision, steps, failures, claim, false)
    }

    pub fn fresh_agent_step_with_claim(
        &mut self,
        task: &str,
        revision: i64,
        steps: u32,
        failures: u32,
        claim: Option<&WorkerClaim>,
    ) -> Result<bool, StorageError> {
        self.agent_step_inner(task, revision, steps, failures, claim, true)
    }

    fn agent_step_inner(
        &mut self,
        task: &str,
        revision: i64,
        steps: u32,
        failures: u32,
        claim: Option<&WorkerClaim>,
        fresh: bool,
    ) -> Result<bool, StorageError> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let restored: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM inference_budget WHERE id = -1 AND pending = 1)",
            [],
            |row| row.get(0),
        )?;
        if restored {
            return Ok(false);
        }
        if !claim_authorized(&tx, task, revision, claim)? {
            return Ok(false);
        }
        let pending: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM tool_executions WHERE pending=1)",
            [],
            |r| r.get(0),
        )?;
        if pending {
            let already_started: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM agent_runtime WHERE task_id=?1 AND revision=?2 AND (pending=1 OR terminal=1 OR closed=1))", params![task, revision], |r| r.get(0))?;
            if already_started {
                return Ok(false);
            }
            let resource: Option<String> = tx
                .query_row(
                    "SELECT resource FROM task_queue WHERE task_id=?1",
                    [task],
                    |r| r.get(0),
                )
                .optional()?;
            if claim.is_none()
                || resource.is_none()
                || !independent_pending(&tx, task, resource.as_deref().unwrap_or_default())?
            {
                return Err(StorageError::ReconciliationRequired);
            }
        }
        let unclaimed: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM task_queue q WHERE q.task_id = ?1 AND (q.state != 'running' OR q.revision IS NOT ?2 OR NOT EXISTS (SELECT 1 FROM task_resource_locks l WHERE l.task_id = q.task_id AND l.resource = q.resource)))", params![task, revision], |row| row.get(0))?;
        if unclaimed {
            return Ok(false);
        }
        if fresh
            && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM agent_runtime WHERE task_id=?1 AND revision=?2)",
                params![task, revision],
                |row| row.get::<_, bool>(0),
            )?
        {
            return Ok(false);
        }
        tx.execute("INSERT OR IGNORE INTO agent_runtime (task_id, revision, max_steps, max_failures, steps, failures, pending, terminal) SELECT id, version, ?3, ?4, 0, 0, 0, 0 FROM tasks WHERE id = ?1 AND version = ?2 AND NOT EXISTS (SELECT 1 FROM agent_admission_guard WHERE task_id = ?1 AND revision = ?2)", params![task, revision, steps, failures])?;
        let changed = tx.execute("UPDATE agent_runtime SET steps = steps + 1, pending = 1 WHERE task_id = ?1 AND revision = ?2 AND max_steps = ?3 AND max_failures = ?4 AND steps < max_steps AND failures < max_failures AND pending = 0 AND terminal = 0 AND closed = 0 AND EXISTS (SELECT 1 FROM tasks WHERE id = ?1 AND version = ?2)", params![task, revision, steps, failures])?;
        if changed == 1 {
            tx.execute(
                "INSERT OR IGNORE INTO agent_admission_guard (task_id, revision) VALUES (?1, ?2)",
                params![task, revision],
            )?;
            tx.execute("INSERT INTO events (task_id, event, revision, occurred_at) VALUES (?1, '{\"type\":\"checkpoint\",\"status\":\"thinking\"}', ?2, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))", params![task, revision])?;
        }
        tx.commit()?;
        Ok(changed == 1)
    }

    /// Reserve the fixed tracer's second decision without releasing its pending fence.
    pub fn reserve_second_mock_decision(
        &mut self,
        task: &str,
        revision: i64,
        cancelled: &std::sync::atomic::AtomicBool,
        expires: std::time::SystemTime,
        claim: Option<&WorkerClaim>,
    ) -> Result<bool, StorageError> {
        self.reserve_mock_decision(task, revision, 1, cancelled, expires, claim)
    }

    /// Atomically reserve the next decision while retaining the reconciliation fence.
    pub fn reserve_mock_decision(
        &mut self,
        task: &str,
        revision: i64,
        previous_step: u32,
        cancelled: &std::sync::atomic::AtomicBool,
        expires: std::time::SystemTime,
        claim: Option<&WorkerClaim>,
    ) -> Result<bool, StorageError> {
        if !(1..32).contains(&previous_step) {
            return Ok(false);
        }
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !claim_authorized(&tx, task, revision, claim)? {
            return Ok(false);
        }
        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(StorageError::Cancelled);
        }
        if std::time::SystemTime::now() >= expires {
            return Err(StorageError::Expired);
        }
        let pending: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM tool_executions WHERE pending=1)",
            [],
            |r| r.get(0),
        )?;
        if pending {
            let resource: Option<String> = tx
                .query_row(
                    "SELECT resource FROM task_queue WHERE task_id=?1 AND revision=?2",
                    params![task, revision],
                    |r| r.get(0),
                )
                .optional()?;
            let unattributed: bool = tx.query_row("SELECT EXISTS(SELECT 1 FROM tool_executions e LEFT JOIN tool_approvals a ON a.id=e.approval_id LEFT JOIN task_queue q ON q.task_id=a.task_id WHERE e.pending=1 AND (a.id IS NULL OR a.consumed!=1 OR q.task_id IS NULL OR q.revision!=a.revision))", [], |r| r.get(0))?;
            if claim.is_none()
                || unattributed
                || resource.is_none()
                || !independent_pending(&tx, task, resource.as_deref().unwrap_or_default())?
            {
                return Ok(false);
            }
        }
        let changed = tx.execute("UPDATE agent_runtime SET steps=steps+1 WHERE task_id=?1 AND revision=?2 AND steps=?3 AND steps<max_steps AND failures<max_failures AND pending=1 AND terminal=0 AND closed=0 AND EXISTS (SELECT 1 FROM tasks WHERE id=?1 AND version=?2) AND NOT EXISTS (SELECT 1 FROM inference_budget WHERE id=-1 AND pending=1)", params![task, revision, previous_step])?;
        if changed != 1 {
            return Ok(false);
        }
        // References describe recorded outcomes, not replay authority or observation bodies.
        let outcomes = tx
            .prepare(
                "SELECT e.id FROM events e
                 JOIN tool_approvals a ON a.id=json_extract(
                     CASE WHEN json_valid(e.event) THEN e.event END,'$.approval_id')
                 JOIN tool_executions x ON x.approval_id=a.id
                 WHERE e.task_id=?1 AND e.revision=?2 AND a.task_id=?1 AND a.revision=?2
                   AND x.pending=0 AND a.consumed=1
                   AND CASE WHEN json_valid(e.event) THEN
                     json_extract(e.event,'$.type')='tool_execution_outcome'
                     AND json_extract(e.event,'$.outcome')='succeeded' END
                   AND e.id > (SELECT coalesce(max(id),0) FROM events WHERE task_id=?1
                     AND revision=?2 AND CASE WHEN json_valid(event) THEN
                     json_extract(event,'$.type')='checkpoint' AND json_extract(event,'$.status')='thinking' END)
                 ORDER BY e.id LIMIT 32",
            )?
            .query_map(params![task, revision], |r| r.get::<_, i64>(0))?
            .collect::<Result<Vec<_>, _>>()?;
        let event = serde_json::json!({
            "type":"checkpoint","status":"mock_decision","step":previous_step + 1,
            "context":{"version":1,"phase":"decision","revision":revision,"outcomes":outcomes}
        })
        .to_string();
        tx.execute("INSERT INTO events(task_id,event,revision,occurred_at) VALUES (?1,?3,?2,strftime('%Y-%m-%dT%H:%M:%fZ','now'))", params![task, revision, event])?;
        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(StorageError::Cancelled);
        }
        if std::time::SystemTime::now() >= expires {
            return Err(StorageError::Expired);
        }
        tx.commit()?;
        Ok(true)
    }

    pub fn finish_agent_step(
        &mut self,
        task: &str,
        revision: i64,
        failed: bool,
        terminal: bool,
    ) -> Result<(), StorageError> {
        self.finish_agent_step_with_claim(task, revision, failed, terminal, None)
    }

    pub fn finish_agent_step_with_claim(
        &mut self,
        task: &str,
        revision: i64,
        failed: bool,
        terminal: bool,
        claim: Option<&WorkerClaim>,
    ) -> Result<(), StorageError> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !claim_authorized(&tx, task, revision, claim)? {
            return Err(StorageError::OperationFailed);
        }
        if agent_has_unresolved_execution(&tx, task)? {
            return Err(StorageError::ReconciliationRequired);
        }
        let changed = tx.execute("UPDATE agent_runtime SET failures = failures + ?3, pending = 0, terminal = ?4 WHERE task_id = ?1 AND revision = ?2 AND pending = 1 AND terminal = 0 AND closed = 0 AND EXISTS (SELECT 1 FROM tasks WHERE id = ?1 AND version = ?2)", params![task, revision, failed as i64, terminal as i64])?;
        if changed != 1 {
            return Err(StorageError::OperationFailed);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn finish_agent_result(
        &mut self,
        task: &str,
        revision: i64,
        failed: bool,
        event: &str,
        cancelled: &std::sync::atomic::AtomicBool,
        expires: std::time::SystemTime,
    ) -> Result<(), StorageError> {
        self.finish_agent_result_with_claim(
            task,
            revision,
            if failed {
                AgentResult::Unverified
            } else {
                AgentResult::Verified
            },
            event,
            cancelled,
            expires,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn finish_agent_result_with_claim(
        &mut self,
        task: &str,
        revision: i64,
        outcome: AgentResult,
        event: &str,
        cancelled: &std::sync::atomic::AtomicBool,
        expires: std::time::SystemTime,
        claim: Option<&WorkerClaim>,
    ) -> Result<(), StorageError> {
        let tx = self
            .db
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !claim_authorized(&tx, task, revision, claim)? {
            return Err(StorageError::OperationFailed);
        }
        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(StorageError::Cancelled);
        }
        if std::time::SystemTime::now() >= expires {
            return Err(StorageError::Expired);
        }
        if agent_has_unresolved_execution(&tx, task)? {
            return Err(StorageError::ReconciliationRequired);
        }
        let changed = tx.execute("UPDATE agent_runtime SET failures = failures + ?3, pending = 0, terminal = 1 WHERE task_id = ?1 AND revision = ?2 AND pending = 1 AND terminal = 0 AND closed = 0 AND EXISTS (SELECT 1 FROM tasks WHERE id = ?1 AND version = ?2)", params![task, revision, (outcome == AgentResult::Unverified) as i64])?;
        if changed != 1 {
            return Err(StorageError::OperationFailed);
        }
        tx.execute("INSERT INTO events (task_id, event, revision, occurred_at) VALUES (?1, ?2, ?3, strftime('%Y-%m-%dT%H:%M:%fZ', 'now'))", params![task, event, revision])?;
        if claim.is_some() && outcome == AgentResult::Verified {
            let safe = budget_within_limit(&tx)?;
            let resource: String = tx.query_row(
                "SELECT resource FROM task_queue WHERE task_id=?1",
                [task],
                |r| r.get(0),
            )?;
            if !safe || !independent_pending(&tx, task, &resource)? {
                return Err(StorageError::OperationFailed);
            }
            if tx.execute("UPDATE agent_runtime SET closed=1 WHERE task_id=?1 AND revision=?2 AND terminal=1 AND pending=0 AND closed=0", params![task, revision])? != 1 { return Err(StorageError::OperationFailed); }
            if tx.execute("UPDATE task_queue SET state='closed', checkpoint=?2, claim_token=NULL WHERE task_id=?1 AND state='running'", params![task, event])? != 1 { return Err(StorageError::OperationFailed); }
            if tx.execute("DELETE FROM task_resource_locks WHERE task_id=?1", [task])? != 1 {
                return Err(StorageError::OperationFailed);
            }
        }
        // Cancellation or expiry racing this last check and commit may still commit.
        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(StorageError::Cancelled);
        }
        if std::time::SystemTime::now() >= expires {
            return Err(StorageError::Expired);
        }
        tx.commit()?;
        Ok(())
    }

    pub fn append_event_at_revision(
        &mut self,
        task_id: &str,
        revision: i64,
        event: &str,
    ) -> Result<(), StorageError> {
        let changed = self.db.execute(
            "INSERT INTO events (task_id, event, revision, occurred_at) SELECT id, ?3, version, strftime('%Y-%m-%dT%H:%M:%fZ', 'now') FROM tasks WHERE id = ?1 AND version = ?2",
            params![task_id, revision, event],
        )?;
        if changed != 1 {
            return Err(StorageError::OperationFailed);
        }
        Ok(())
    }

    pub fn events(&self, task_id: &str) -> Result<Vec<String>, StorageError> {
        let mut statement = self
            .db
            .prepare("SELECT event FROM events WHERE task_id = ?1 ORDER BY id")?;
        let events = statement
            .query_map([task_id], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(events)
    }

    pub fn backup(&self, path: &Path) -> Result<(), StorageError> {
        self.backup_with_step(path, || {})
    }

    fn backup_with_step(
        &self,
        path: &Path,
        mut after_step: impl FnMut(),
    ) -> Result<(), StorageError> {
        use std::os::unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, MetadataExt},
        };
        use std::sync::atomic::{AtomicU64, Ordering};
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let parent = path.parent().ok_or(StorageError::OperationFailed)?;
        let parent = if parent.as_os_str().is_empty() {
            Path::new(".")
        } else {
            parent
        };
        let parent_metadata =
            std::fs::symlink_metadata(parent).map_err(|_| StorageError::OperationFailed)?;
        if !parent_metadata.is_dir()
            || parent_metadata.uid() != unsafe { libc::geteuid() }
            || parent_metadata.mode() & 0o022 != 0
        {
            return Err(StorageError::OperationFailed);
        }
        // A killed backup can leave its directory behind when a container reuses PID 1.
        let temporary = loop {
            let candidate = parent.join(format!(
                ".jarvis-backup-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match std::fs::DirBuilder::new().mode(0o700).create(&candidate) {
                Ok(()) => break candidate,
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return Err(StorageError::OperationFailed),
            }
        };
        let result = (|| {
            {
                let mut destination = Self::create_database(&temporary)?;
                destination.busy_timeout(std::time::Duration::from_millis(100))?;
                {
                    // A separate connection owns the write reservation: the backup source
                    // connection must remain readable for SQLite's online backup API.
                    let source_path = self.db.path().ok_or(StorageError::OperationFailed)?;
                    let mut lock = Connection::open_with_flags(
                        source_path,
                        rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE,
                    )?;
                    lock.busy_timeout(std::time::Duration::from_millis(100))?;
                    let _reservation =
                        lock.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                    let backup = rusqlite::backup::Backup::new(&self.db, &mut destination)?;
                    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
                    loop {
                        match backup.step(100)? {
                            rusqlite::backup::StepResult::Done => break,
                            _ if std::time::Instant::now() >= deadline => {
                                return Err(StorageError::OperationFailed);
                            }
                            rusqlite::backup::StepResult::More => {
                                after_step();
                                std::thread::sleep(std::time::Duration::from_millis(10));
                            }
                            _ => std::thread::sleep(std::time::Duration::from_millis(10)),
                        }
                    }
                }
                // A snapshot cannot establish how much was spent after it was taken.
                destination.execute_batch("BEGIN IMMEDIATE; INSERT INTO inference_budget (id, tokens, pending) VALUES (-1, 0, 1) ON CONFLICT(id) DO UPDATE SET pending = 1; UPDATE task_queue SET claim_token = NULL WHERE claim_token IS NOT NULL; INSERT OR IGNORE INTO task_restore_quarantine (task_id) SELECT id FROM tasks; COMMIT;")?;
            }
            std::fs::File::open(temporary.join("jarvis.sqlite3"))
                .and_then(|file| file.sync_all())
                .map_err(|_| StorageError::OperationFailed)?;
            std::fs::File::open(&temporary)
                .and_then(|dir| dir.sync_all())
                .map_err(|_| StorageError::OperationFailed)?;
            let from = std::ffi::CString::new(temporary.as_os_str().as_bytes())
                .map_err(|_| StorageError::OperationFailed)?;
            let to = std::ffi::CString::new(path.as_os_str().as_bytes())
                .map_err(|_| StorageError::OperationFailed)?;
            unsafe extern "C" {
                fn renameat2(
                    olddirfd: i32,
                    oldpath: *const i8,
                    newdirfd: i32,
                    newpath: *const i8,
                    flags: u32,
                ) -> i32;
            }
            // RENAME_NOREPLACE publishes the completed directory without replacing a workspace.
            if unsafe { renameat2(-100, from.as_ptr(), -100, to.as_ptr(), 1) } != 0 {
                return Err(StorageError::OperationFailed);
            }
            std::fs::File::open(parent)
                .and_then(|dir| dir.sync_all())
                .map_err(|_| StorageError::OperationFailed)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = std::fs::remove_dir_all(&temporary);
        }
        result
    }

    pub fn task(&self, id: &str) -> Result<Option<Task>, StorageError> {
        Ok(self
            .db
            .query_row(
                "SELECT id, version, title FROM tasks WHERE id = ?1",
                [id],
                |row| {
                    Ok(Task {
                        id: row.get(0)?,
                        version: row.get(1)?,
                        title: row.get(2)?,
                    })
                },
            )
            .optional()?)
    }
}

pub trait TaskStore {
    fn write_task(
        &mut self,
        task: &Task,
        event: &str,
        evidence: &[String],
    ) -> Result<(), StorageError>;
    fn write_event(&mut self, task_id: &str, event: &str) -> Result<(), StorageError>;
    fn revise_task(&mut self, task: &Task, event: &str) -> Result<(), StorageError>;
    fn read_events(&self, task_id: &str) -> Result<Vec<String>, StorageError>;
    fn read_evidence(&self, task_id: &str) -> Result<Vec<String>, StorageError>;
    fn read_task(&self, id: &str) -> Result<Option<Task>, StorageError>;
    fn write_task_with_evidence(
        &mut self,
        task: &Task,
        event: &str,
        evidence: &[Evidence],
    ) -> Result<(), StorageError>;
    fn read_evidence_metadata(&self, task_id: &str) -> Result<Vec<Evidence>, StorageError>;
    fn read_audit_metadata(&self, task_id: &str) -> Result<Vec<AuditEvent>, StorageError>;
}

impl TaskStore for SqliteStore {
    fn write_task_with_evidence(
        &mut self,
        task: &Task,
        event: &str,
        evidence: &[Evidence],
    ) -> Result<(), StorageError> {
        self.create_task_with_evidence(task, event, evidence)
    }
    fn read_evidence_metadata(&self, task_id: &str) -> Result<Vec<Evidence>, StorageError> {
        self.evidence_metadata(task_id)
    }
    fn read_audit_metadata(&self, task_id: &str) -> Result<Vec<AuditEvent>, StorageError> {
        self.audit_metadata(task_id)
    }

    fn write_task(
        &mut self,
        task: &Task,
        event: &str,
        evidence: &[String],
    ) -> Result<(), StorageError> {
        self.create_task(task, event, evidence)
    }
    fn write_event(&mut self, task_id: &str, event: &str) -> Result<(), StorageError> {
        self.append_event(task_id, event)
    }
    fn revise_task(&mut self, task: &Task, event: &str) -> Result<(), StorageError> {
        self.update_task(task, event)
    }
    fn read_events(&self, task_id: &str) -> Result<Vec<String>, StorageError> {
        self.events(task_id)
    }
    fn read_evidence(&self, task_id: &str) -> Result<Vec<String>, StorageError> {
        let mut statement = self
            .db
            .prepare("SELECT reference FROM evidence WHERE task_id = ?1 ORDER BY rowid")?;
        let references = statement
            .query_map([task_id], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(references)
    }
    fn read_task(&self, id: &str) -> Result<Option<Task>, StorageError> {
        self.task(id)
    }
}

#[cfg(test)]
mod pending_resume_tests {
    include!("storage_pending_resume_tests.rs");
}

#[cfg(test)]
mod backup_tests {
    use super::*;
    use std::{sync::mpsc, time::Duration};

    #[test]
    fn concurrent_capacity_claims_wait_on_the_same_writer() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Instant;
        static BLOCKED: AtomicUsize = AtomicUsize::new(0);
        BLOCKED.store(0, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("jarvis-capacity-contention-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut setup = SqliteStore::create(&root).unwrap();
        for id in ["one", "two"] {
            setup
                .create_task(
                    &Task {
                        id: id.into(),
                        version: 1,
                        title: id.into(),
                    },
                    "created",
                    &[],
                )
                .unwrap();
            setup.enqueue_task(id, id).unwrap();
        }
        drop(setup);
        let mut one = SqliteStore::open(&root).unwrap();
        let mut two = SqliteStore::open(&root).unwrap();
        for store in [&mut one, &mut two] {
            store
                .db
                .busy_handler(Some(|attempt| {
                    if attempt == 0 {
                        BLOCKED.fetch_add(1, Ordering::SeqCst);
                    }
                    std::thread::sleep(Duration::from_millis(1));
                    attempt < 10_000
                }))
                .unwrap();
        }
        let lock = Connection::open(root.join("jarvis.sqlite3")).unwrap();
        lock.execute_batch("BEGIN IMMEDIATE").unwrap();
        let first = std::thread::spawn(move || one.claim_task("one"));
        let second = std::thread::spawn(move || two.claim_task("two"));
        let deadline = Instant::now() + Duration::from_secs(5);
        while BLOCKED.load(Ordering::SeqCst) < 2 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        let blocked = BLOCKED.load(Ordering::SeqCst);
        lock.execute_batch("ROLLBACK").unwrap();
        let results = [
            first.join().unwrap().unwrap(),
            second.join().unwrap().unwrap(),
        ];
        assert_eq!(
            blocked, 2,
            "both claims must overlap at the SQLite writer lock"
        );
        assert_eq!(results.iter().filter(|won| **won).count(), 1);
        drop(lock);
        let store = SqliteStore::open(&root).unwrap();
        assert_eq!(store.task_capacity().unwrap(), 1);
        let count: i64 = store
            .db
            .query_row("SELECT count(*) FROM task_resource_locks", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(count, 1);
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn second_mock_decision_blocks_unproven_pending_executions() {
        use crate::tool_policy::ToolRequest;
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        let expires = std::time::SystemTime::now() + Duration::from_secs(300);
        for case in [
            "own",
            "unattributed",
            "unconsumed",
            "malformed",
            "unlocked",
            "revision",
            "same",
            "unclaimed",
        ] {
            let root = std::env::temp_dir().join(format!(
                "jarvis-second-pending-{}-{case}",
                std::process::id()
            ));
            let mut store = SqliteStore::create(&root).unwrap();
            for (id, resource) in [("other", "mock/a"), ("task", "mock/b")] {
                store
                    .create_task(
                        &Task {
                            id: id.into(),
                            version: 1,
                            title: "test".into(),
                        },
                        "created",
                        &[],
                    )
                    .unwrap();
                store.enqueue_task(id, resource).unwrap();
            }
            store.set_task_capacity(2).unwrap();
            store.initialize_tool_budget(2).unwrap();
            let other = store.claim_task_identity("other").unwrap().unwrap();
            let claim = store.claim_task_identity("task").unwrap().unwrap();
            assert!(store
                .fresh_agent_step_with_claim("task", 1, 2, 1, Some(&claim))
                .unwrap());
            let owner = if case == "own" { "task" } else { "other" };
            let resource = if case == "own" { "mock/b" } else { "mock/a" };
            let request: ToolRequest = serde_json::from_value(serde_json::json!({"tool":"read","action":"read","resource":resource,"data_class":"public","arguments":{"text":""}})).unwrap();
            store
                .issue_tool_approval("pending", owner, 1, &request, expires)
                .unwrap();
            let owner_claim = if case == "own" { &claim } else { &other };
            assert_eq!(
                store
                    .consume_tool_approval(
                        "pending",
                        owner,
                        1,
                        &request,
                        expires,
                        Some(owner_claim),
                        &cancelled
                    )
                    .unwrap(),
                Some(true)
            );
            match case {
                "unattributed" => {
                    store
                        .db
                        .execute(
                            "UPDATE tool_approvals SET task_id='unknown' WHERE id='pending'",
                            [],
                        )
                        .unwrap();
                }
                "unconsumed" => {
                    store
                        .db
                        .execute(
                            "UPDATE tool_approvals SET consumed=0 WHERE id='pending'",
                            [],
                        )
                        .unwrap();
                }
                "malformed" => {
                    store
                        .db
                        .execute(
                            "UPDATE tool_approvals SET request='invalid' WHERE id='pending'",
                            [],
                        )
                        .unwrap();
                }
                "unlocked" => {
                    store
                        .db
                        .execute("DELETE FROM task_resource_locks WHERE task_id='other'", [])
                        .unwrap();
                }
                "revision" => {
                    store
                        .db
                        .execute(
                            "UPDATE tool_approvals SET revision=2 WHERE id='pending'",
                            [],
                        )
                        .unwrap();
                }
                "same" => {
                    let mut same = serde_json::to_value(&request).unwrap();
                    same["resource"] = serde_json::json!("mock/b");
                    store
                        .db
                        .execute(
                            "UPDATE tool_approvals SET request=?1 WHERE id='pending'",
                            [same.to_string()],
                        )
                        .unwrap();
                }
                _ => {}
            }
            let snapshot = || {
                store.db.query_row("SELECT (SELECT steps FROM agent_runtime WHERE task_id='task'), (SELECT pending FROM agent_runtime WHERE task_id='task'), (SELECT count(*) FROM events), (SELECT used FROM tool_budget)", [], |r| Ok((r.get::<_, i64>(0)?,r.get::<_, i64>(1)?,r.get::<_, i64>(2)?,r.get::<_, i64>(3)?))).unwrap()
            };
            let before = snapshot();
            // End the immutable borrow before the mutable transaction.
            let _ = snapshot;
            assert!(
                !store
                    .reserve_second_mock_decision(
                        "task",
                        1,
                        &cancelled,
                        expires,
                        if case == "unclaimed" {
                            None
                        } else {
                            Some(&claim)
                        }
                    )
                    .unwrap(),
                "{case}"
            );
            let after: (i64,i64,i64,i64) = store.db.query_row("SELECT (SELECT steps FROM agent_runtime WHERE task_id='task'), (SELECT pending FROM agent_runtime WHERE task_id='task'), (SELECT count(*) FROM events), (SELECT used FROM tool_budget)", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
            assert_eq!(before, after, "{case}");
            drop(store);
            std::fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn second_mock_decision_is_bounded_and_keeps_pending() {
        let root =
            std::env::temp_dir().join(format!("jarvis-second-budget-{}", std::process::id()));
        let mut store = SqliteStore::create(&root).unwrap();
        for (id, max) in [("one", 1), ("two", 2)] {
            store
                .create_task(
                    &Task {
                        id: id.into(),
                        version: 1,
                        title: "test".into(),
                    },
                    "created",
                    &[],
                )
                .unwrap();
            assert!(store
                .fresh_agent_step_with_claim(id, 1, max, 1, None)
                .unwrap());
            let cancel = std::sync::atomic::AtomicBool::new(false);
            let expires = std::time::SystemTime::now() + Duration::from_secs(30);
            if max == 2 {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                assert!(matches!(
                    store.reserve_second_mock_decision(id, 1, &cancel, expires, None),
                    Err(StorageError::Cancelled)
                ));
                cancel.store(false, std::sync::atomic::Ordering::Relaxed);
                assert!(matches!(
                    store.reserve_second_mock_decision(
                        id,
                        1,
                        &cancel,
                        std::time::SystemTime::UNIX_EPOCH,
                        None
                    ),
                    Err(StorageError::Expired)
                ));
            }
            assert_eq!(
                store
                    .reserve_second_mock_decision(id, 1, &cancel, expires, None)
                    .unwrap(),
                max == 2
            );
            assert!(!store
                .reserve_second_mock_decision(id, 1, &cancel, expires, None)
                .unwrap());
            let state: (i64, i64) = store
                .db
                .query_row(
                    "SELECT steps,pending FROM agent_runtime WHERE task_id=?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .unwrap();
            assert_eq!(state, (i64::from(max), 1));
            assert!(!store
                .fresh_agent_step_with_claim(id, 1, max, 1, None)
                .unwrap());
        }
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn fresh_agent_admission_rechecks_after_writer_contention() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Instant;
        static BLOCKED: AtomicBool = AtomicBool::new(false);
        BLOCKED.store(false, Ordering::SeqCst);
        let root =
            std::env::temp_dir().join(format!("jarvis-fresh-step-lock-{}", std::process::id()));
        let mut setup = SqliteStore::create(&root).unwrap();
        setup
            .create_task(
                &Task {
                    id: "task".into(),
                    version: 1,
                    title: "test".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        drop(setup);
        let mut contender = SqliteStore::open(&root).unwrap();
        contender
            .db
            .busy_handler(Some(|attempt| {
                BLOCKED.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(1));
                attempt < 10_000
            }))
            .unwrap();
        let lock = Connection::open(root.join("jarvis.sqlite3")).unwrap();
        lock.execute_batch("BEGIN IMMEDIATE").unwrap();
        let count: i64 = contender
            .db
            .query_row("SELECT count(*) FROM agent_runtime", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "admission initially sees no runtime");
        let worker = std::thread::spawn(move || {
            contender.fresh_agent_step_with_claim("task", 1, 3, 1, None)
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        while !BLOCKED.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        let blocked = BLOCKED.load(Ordering::SeqCst);
        lock.execute_batch("INSERT INTO agent_runtime (task_id,revision,max_steps,max_failures,steps,failures,pending,terminal) VALUES ('task',1,3,1,1,0,0,0); INSERT INTO agent_admission_guard(task_id,revision) VALUES ('task',1); INSERT INTO events(task_id,event,revision,occurred_at) VALUES ('task','writer marker',1,'test');").unwrap();
        let before: (i64, i64, i64, i64, i64, i64, i64, i64, i64) = lock.query_row("SELECT steps,pending,terminal,failures,closed,max_steps,max_failures,(SELECT count(*) FROM agent_admission_guard),(SELECT count(*) FROM events) FROM agent_runtime WHERE task_id='task'", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?))).unwrap();
        lock.execute_batch("COMMIT").unwrap();
        assert!(!worker.join().unwrap().unwrap());
        assert!(blocked, "fresh admission must wait for the writer");
        let after: (i64, i64, i64, i64, i64, i64, i64, i64, i64) = lock.query_row("SELECT steps,pending,terminal,failures,closed,max_steps,max_failures,(SELECT count(*) FROM agent_admission_guard),(SELECT count(*) FROM events) FROM agent_runtime WHERE task_id='task'", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?))).unwrap();
        assert_eq!(before, after);
        drop(lock);
        let mut store = SqliteStore::open(&root).unwrap();
        assert!(
            store.agent_step("task", 1, 3, 1).unwrap(),
            "ordinary continuation remains available"
        );
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn claim_rechecks_approval_after_waiting_for_write_lock() {
        use crate::tool_policy::ToolRequest;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Instant, SystemTime, UNIX_EPOCH};
        static BLOCKED: AtomicBool = AtomicBool::new(false);
        let root = std::env::temp_dir().join(format!("jarvis-claim-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut store = SqliteStore::create(&root).unwrap();
        store
            .create_task(
                &Task {
                    id: "task".into(),
                    version: 1,
                    title: "x".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        store.enqueue_task("task", "resource").unwrap();
        let request: ToolRequest = serde_json::from_value(serde_json::json!({"tool":"inert","action":"echo","resource":"resource","data_class":"public","arguments":{"text":"hello"}})).unwrap();
        store
            .queue_wait("task", 1, "approval", Some(&request))
            .unwrap();
        let expiry = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 3;
        store
            .issue_tool_approval(
                "approval",
                "task",
                1,
                &request,
                UNIX_EPOCH + Duration::from_secs(expiry),
            )
            .unwrap();
        store.queue_signal("task", 1, "approval").unwrap();
        let lock = Connection::open(root.join("jarvis.sqlite3")).unwrap();
        lock.execute_batch("BEGIN IMMEDIATE").unwrap();
        store
            .db
            .busy_handler(Some(|_| {
                BLOCKED.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(1));
                true
            }))
            .unwrap();
        let worker = std::thread::spawn(move || store.claim_task("task"));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !BLOCKED.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(BLOCKED.load(Ordering::SeqCst));
        assert!(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
                < expiry
        );
        while SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            < expiry
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        lock.execute_batch("COMMIT").unwrap();
        assert!(!worker.join().unwrap().unwrap());
        let state: (String, i64) = lock.query_row("SELECT state, (SELECT count(*) FROM task_resource_locks) FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(state, ("queued".into(), 0));
        drop(lock);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn claimed_finish_rolls_back_when_lock_delete_fails() {
        use std::sync::atomic::AtomicBool;
        use std::time::SystemTime;
        let root =
            std::env::temp_dir().join(format!("jarvis-finish-rollback-{}", std::process::id()));
        let mut store = SqliteStore::create(&root).unwrap();
        store
            .create_task(
                &Task {
                    id: "task".into(),
                    version: 1,
                    title: "test".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        store.enqueue_task("task", "mock/item").unwrap();
        let claim = store.claim_task_identity("task").unwrap().unwrap();
        assert!(store
            .agent_step_with_claim("task", 1, 2, 2, Some(&claim))
            .unwrap());
        store.db.execute_batch("CREATE TRIGGER reject_lock_delete BEFORE DELETE ON task_resource_locks BEGIN SELECT RAISE(ABORT, 'injected'); END;").unwrap();
        let before = store.events("task").unwrap();
        assert!(store
            .finish_agent_result_with_claim(
                "task",
                1,
                AgentResult::Verified,
                "verified",
                &AtomicBool::new(false),
                SystemTime::now() + Duration::from_secs(60),
                Some(&claim)
            )
            .is_err());
        let state: (i64, i64, i64, String, i64) = store.db.query_row("SELECT pending, terminal, closed, (SELECT state FROM task_queue WHERE task_id='task'), (SELECT count(*) FROM task_resource_locks WHERE task_id='task') FROM agent_runtime WHERE task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap();
        assert_eq!(state, (1, 0, 0, "running".into(), 1));
        assert_eq!(store.events("task").unwrap(), before);
        store
            .db
            .execute_batch("DROP TRIGGER reject_lock_delete")
            .unwrap();
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn expiry_while_result_waits_for_lock_rolls_back() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Instant, SystemTime};
        static BLOCKED: AtomicBool = AtomicBool::new(false);
        let root =
            std::env::temp_dir().join(format!("jarvis-expiry-result-lock-{}", std::process::id()));
        let mut store = SqliteStore::create(&root).unwrap();
        store
            .create_task(
                &Task {
                    id: "task".into(),
                    version: 1,
                    title: "test".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        assert!(store.agent_step("task", 1, 2, 2).unwrap());
        let lock = Connection::open(root.join("jarvis.sqlite3")).unwrap();
        lock.execute_batch("BEGIN IMMEDIATE").unwrap();
        store
            .db
            .busy_handler(Some(|_| {
                BLOCKED.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(1));
                true
            }))
            .unwrap();
        let expires = SystemTime::now() + Duration::from_secs(2);
        let worker = std::thread::spawn(move || {
            store.finish_agent_result(
                "task",
                1,
                false,
                r#"{"type":"checkpoint","status":"verified"}"#,
                &AtomicBool::new(false),
                expires,
            )
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while !BLOCKED.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            BLOCKED.load(Ordering::SeqCst),
            "result never waited for lock"
        );
        std::thread::sleep(
            expires
                .duration_since(SystemTime::now())
                .unwrap_or_default()
                + Duration::from_millis(10),
        );
        lock.execute_batch("COMMIT").unwrap();
        assert!(matches!(worker.join().unwrap(), Err(StorageError::Expired)));
        let state: (i64, i64, i64) = lock.query_row("SELECT pending, terminal, (SELECT count(*) FROM events WHERE event LIKE '%verified%') FROM agent_runtime WHERE task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(state, (1, 0, 0));
        drop(lock);
        let mut reopened = SqliteStore::open(&root).unwrap();
        assert!(!reopened.agent_step("task", 1, 2, 2).unwrap());
        drop(reopened);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cancellation_while_waiting_for_result_lock_rolls_back() {
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        };
        use std::time::Instant;
        static BLOCKED: AtomicBool = AtomicBool::new(false);
        let root = std::env::temp_dir().join(format!("jarvis-result-lock-{}", std::process::id()));
        let mut store = SqliteStore::create(&root).unwrap();
        store
            .create_task(
                &Task {
                    id: "task".into(),
                    version: 1,
                    title: "test".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        assert!(store.agent_step("task", 1, 2, 2).unwrap());
        let lock = Connection::open(root.join("jarvis.sqlite3")).unwrap();
        lock.execute_batch("BEGIN IMMEDIATE").unwrap();
        store
            .db
            .busy_handler(Some(|_| {
                BLOCKED.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(1));
                true
            }))
            .unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        let worker = std::thread::spawn(move || {
            // The existing caller checks before entering the transaction.
            assert!(!worker_cancelled.load(Ordering::SeqCst));
            store.finish_agent_result(
                "task",
                1,
                false,
                r#"{"type":"checkpoint","status":"verified"}"#,
                &worker_cancelled,
                std::time::SystemTime::now() + Duration::from_secs(60),
            )
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while !BLOCKED.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            BLOCKED.load(Ordering::SeqCst),
            "result never waited for lock"
        );
        cancelled.store(true, Ordering::SeqCst);
        lock.execute_batch("COMMIT").unwrap();
        assert!(
            worker.join().unwrap().is_err(),
            "cancelled result was committed"
        );
        drop(lock);
        let db = Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let state: (i64, i64, i64, i64) = db.query_row("SELECT pending, terminal, failures, (SELECT count(*) FROM events WHERE event LIKE '%verified%') FROM agent_runtime WHERE task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
        assert_eq!(state, (1, 0, 0, 0));
        drop(db);
        let mut reopened = SqliteStore::open(&root).unwrap();
        assert!(!reopened.agent_step("task", 1, 2, 2).unwrap());
        drop(reopened);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn cancellation_while_waiting_for_approval_lock_rolls_back() {
        use crate::tool_policy::{
            Broker, BrokerError, DataClass, Scope, TaskContract, ToolRequest,
        };
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        };
        use std::time::{Instant, SystemTime};
        static BLOCKED: AtomicBool = AtomicBool::new(false);
        let root = std::env::temp_dir().join(format!("jarvis-cancel-lock-{}", std::process::id()));
        let mut store = SqliteStore::create(&root).unwrap();
        store
            .create_task(
                &Task {
                    id: "task".into(),
                    version: 1,
                    title: "test".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        store.initialize_tool_budget(1).unwrap();
        let request: ToolRequest = serde_json::from_value(serde_json::json!({"tool":"inert", "action":"echo", "resource":"task/item", "data_class":"public", "arguments":{"text":"hello"}})).unwrap();
        let expires = SystemTime::now() + Duration::from_secs(60);
        store
            .issue_tool_approval("one", "task", 1, &request, expires)
            .unwrap();
        let contract = TaskContract {
            scopes: vec![Scope::Read],
            tool: "inert".into(),
            action: "echo".into(),
            resource: "task/item".into(),
            denied_resources: vec![],
            data_class: DataClass::Public,
            permitted_text: "hello".into(),
            expires_at: expires,
        };
        let lock = Connection::open(root.join("jarvis.sqlite3")).unwrap();
        lock.execute_batch("BEGIN EXCLUSIVE").unwrap();
        store
            .db
            .busy_handler(Some(|_| {
                BLOCKED.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(1));
                true
            }))
            .unwrap();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = Arc::clone(&cancelled);
        let worker = std::thread::spawn(move || {
            let mut broker = Broker::with_approval(contract, store, "one".into(), "task".into(), 1);
            (
                broker.call_cancellable(&request, &worker_cancelled),
                broker.executions(),
            )
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while !BLOCKED.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            BLOCKED.load(Ordering::SeqCst),
            "broker never waited for lock"
        );
        cancelled.store(true, Ordering::SeqCst);
        lock.execute_batch("COMMIT").unwrap();
        assert_eq!(worker.join().unwrap(), (Err(BrokerError::Cancelled), 0));
        drop(lock);
        let db = Connection::open(root.join("jarvis.sqlite3")).unwrap();
        let state: (i64, i64, i64, i64) = db.query_row("SELECT (SELECT consumed FROM tool_approvals WHERE id = 'one'), (SELECT used FROM tool_budget), (SELECT count(*) FROM tool_executions), (SELECT count(*) FROM events WHERE event LIKE '%tool_execution_intent%')", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
        assert_eq!(state, (0, 0, 0, 0));
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn broker_denies_approval_expired_while_waiting_for_lock() {
        use crate::tool_policy::{
            Broker, BrokerError, DataClass, Scope, TaskContract, ToolRequest,
        };
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Instant, SystemTime, UNIX_EPOCH};
        static BLOCKED: AtomicBool = AtomicBool::new(false);
        let root = std::env::temp_dir().join(format!("jarvis-broker-lock-{}", std::process::id()));
        let mut store = SqliteStore::create(&root).unwrap();
        store
            .create_task(
                &Task {
                    id: "task".into(),
                    version: 1,
                    title: "test".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        store.initialize_tool_budget(1).unwrap();
        let request: ToolRequest = serde_json::from_value(serde_json::json!({"tool":"inert", "action":"echo", "resource":"task/item", "data_class":"public", "arguments":{"text":"hello"}})).unwrap();
        let expiry = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 3;
        store
            .issue_tool_approval(
                "one",
                "task",
                1,
                &request,
                UNIX_EPOCH + Duration::from_secs(expiry),
            )
            .unwrap();
        let contract = TaskContract {
            scopes: vec![Scope::Read],
            tool: "inert".into(),
            action: "echo".into(),
            resource: "task/item".into(),
            denied_resources: vec![],
            data_class: DataClass::Public,
            permitted_text: "hello".into(),
            expires_at: SystemTime::now() + Duration::from_secs(60),
        };
        let lock = Connection::open(root.join("jarvis.sqlite3")).unwrap();
        lock.execute_batch("BEGIN EXCLUSIVE").unwrap();
        store
            .db
            .busy_handler(Some(|_| {
                BLOCKED.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(1));
                true
            }))
            .unwrap();
        let worker = std::thread::spawn(move || {
            let mut broker = Broker::with_approval(contract, store, "one".into(), "task".into(), 1);
            (broker.call(&request), broker.executions())
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while !BLOCKED.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            BLOCKED.load(Ordering::SeqCst),
            "broker never waited for lock"
        );
        assert!(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
                < expiry,
            "broker started too late"
        );
        while SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            < expiry
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        lock.execute_batch("COMMIT").unwrap();
        assert_eq!(worker.join().unwrap(), (Err(BrokerError::Denied), 0));
        let state: (i64, i64, i64) = lock.query_row("SELECT (SELECT consumed FROM tool_approvals WHERE id = 'one'), (SELECT used FROM tool_budget), (SELECT count(*) FROM tool_executions)", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(state, (0, 0, 0));
        drop(lock);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn approval_expiring_while_freshness_query_is_locked_is_denied() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::{Instant, SystemTime, UNIX_EPOCH};
        static BLOCKED: AtomicBool = AtomicBool::new(false);
        let root = std::env::temp_dir().join(format!("jarvis-fresh-lock-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut store = SqliteStore::create(&root).unwrap();
        // Exercise the blocked-read expiry path in rollback-journal mode.
        store
            .db
            .pragma_update(None, "journal_mode", "DELETE")
            .unwrap();
        let expiry = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            + 3;
        store.db.execute("INSERT INTO tool_approvals (id, task_id, revision, request, expires, consumed) VALUES ('one', 'task', 1, '{}', ?1, 1)", [expiry as i64]).unwrap();
        let lock = Connection::open(root.join("jarvis.sqlite3")).unwrap();
        lock.execute_batch("BEGIN EXCLUSIVE").unwrap();
        store
            .db
            .busy_handler(Some(|_| {
                BLOCKED.store(true, Ordering::SeqCst);
                std::thread::sleep(Duration::from_millis(1));
                true
            }))
            .unwrap();
        let worker = std::thread::spawn(move || store.tool_approval_is_fresh("one"));
        let deadline = Instant::now() + Duration::from_secs(10);
        while !BLOCKED.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            BLOCKED.load(Ordering::SeqCst),
            "query never waited for lock"
        );
        assert!(
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_secs()
                < expiry,
            "query started too late"
        );
        while SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs()
            < expiry
            && Instant::now() < deadline
        {
            std::thread::sleep(Duration::from_millis(1));
        }
        lock.execute_batch("COMMIT").unwrap();
        assert!(
            !worker.join().unwrap().unwrap(),
            "expired approval was accepted"
        );
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn backup_marks_every_task_without_changing_queue_state() {
        let root =
            std::env::temp_dir().join(format!("jarvis-backup-markers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut source = SqliteStore::create(&root.join("source")).unwrap();
        for id in ["unqueued", "queued"] {
            source
                .create_task(
                    &Task {
                        id: id.into(),
                        version: 1,
                        title: "test".into(),
                    },
                    "created",
                    &[],
                )
                .unwrap();
        }
        source.enqueue_task("queued", "resource").unwrap();
        source.backup(&root.join("snapshot")).unwrap();
        drop(source);
        let source = SqliteStore::open(&root.join("source")).unwrap();
        let restored = SqliteStore::open(&root.join("snapshot")).unwrap();
        let count = |store: &SqliteStore| -> i64 {
            store
                .db
                .query_row("SELECT count(*) FROM task_restore_quarantine", [], |r| {
                    r.get(0)
                })
                .unwrap()
        };
        assert_eq!(count(&source), 0);
        assert_eq!(count(&restored), 2);
        assert_eq!(
            restored.queue_inspect("queued").unwrap().unwrap().0,
            "queued"
        );
        drop(restored);
        drop(source);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restored_unqueued_task_cannot_replay_after_marker_reconciliation() {
        let root =
            std::env::temp_dir().join(format!("jarvis-backup-unqueued-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut source = SqliteStore::create(&root.join("source")).unwrap();
        source
            .create_task(
                &Task {
                    id: "task".into(),
                    version: 1,
                    title: "test".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        source.backup(&root.join("snapshot")).unwrap();
        source.enqueue_task("task", "resource").unwrap();
        assert!(source.claim_task("task").unwrap());
        let mut restored = SqliteStore::open(&root.join("snapshot")).unwrap();
        restored
            .db
            .execute("DELETE FROM inference_budget WHERE id=-1", [])
            .unwrap();
        assert!(
            restored.enqueue_task("task", "resource").is_err(),
            "snapshot task was admitted after original claimed it"
        );
        assert!(
            restored
                .update_task(
                    &Task {
                        id: "task".into(),
                        version: 2,
                        title: "revised".into(),
                    },
                    "revised",
                )
                .is_err(),
            "snapshot task revision changed"
        );
        drop(restored);
        drop(source);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn restored_queued_task_cannot_replay_after_marker_reconciliation() {
        let root =
            std::env::temp_dir().join(format!("jarvis-backup-queued-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut source = SqliteStore::create(&root.join("source")).unwrap();
        source
            .create_task(
                &Task {
                    id: "task".into(),
                    version: 1,
                    title: "test".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        source.enqueue_task("task", "resource").unwrap();
        source.backup(&root.join("snapshot")).unwrap();
        assert!(source.claim_task("task").unwrap());
        let mut restored = SqliteStore::open(&root.join("snapshot")).unwrap();
        restored
            .db
            .execute("DELETE FROM inference_budget WHERE id=-1", [])
            .unwrap();
        assert!(
            !restored.claim_task("task").unwrap(),
            "snapshot task replayed"
        );
        restored
            .close_recovered_task("task", RecoveryOutcome::Succeeded, "owner evidence")
            .unwrap();
        assert!(!restored.claim_task("task").unwrap());
        drop(restored);
        drop(source);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn backup_quarantines_all_parked_states() {
        let root =
            std::env::temp_dir().join(format!("jarvis-backup-parked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut source = SqliteStore::create(&root.join("source")).unwrap();
        for state in ["queued", "waiting_event", "waiting_approval", "paused"] {
            source
                .create_task(
                    &Task {
                        id: state.into(),
                        version: 1,
                        title: "test".into(),
                    },
                    "created",
                    &[],
                )
                .unwrap();
            source.enqueue_task(state, state).unwrap();
            source.db.execute("UPDATE task_queue SET state=?2, paused_from='queued', wait_key='event' WHERE task_id=?1", params![state, state]).unwrap();
        }
        source.backup(&root.join("snapshot")).unwrap();
        let mut restored = SqliteStore::open(&root.join("snapshot")).unwrap();
        for state in ["queued", "waiting_event", "waiting_approval", "paused"] {
            assert_eq!(restored.queue_inspect(state).unwrap().unwrap().0, state);
        }
        restored
            .db
            .execute("DELETE FROM inference_budget WHERE id=-1", [])
            .unwrap();
        for state in ["queued", "waiting_event", "waiting_approval", "paused"] {
            assert!(restored.queue_signal(state, 1, "event").is_err());
            assert!(restored.queue_resume(state, 1).is_err());
            assert!(!restored.claim_task(state).unwrap());
            restored
                .close_recovered_task(state, RecoveryOutcome::Failed, "owner evidence")
                .unwrap();
        }
        drop(restored);
        drop(source);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recovery_preserves_quarantined_legacy_running_claim_and_lock() {
        let root =
            std::env::temp_dir().join(format!("jarvis-legacy-running-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut store = SqliteStore::create(&root.join("source")).unwrap();
        store
            .create_task(
                &Task {
                    id: "task".into(),
                    version: 1,
                    title: "test".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        store.enqueue_task("task", "resource").unwrap();
        let claim = store.claim_task_identity("task").unwrap().unwrap();
        // A legacy restored database may retain its original claim token.
        store
            .db
            .execute(
                "INSERT INTO task_restore_quarantine (task_id) VALUES ('task')",
                [],
            )
            .unwrap();
        assert!(!store.recover_exited_worker(&claim).unwrap());
        assert!(!store.recover_task("task").unwrap());
        let state: (String, i64) = store.db.query_row("SELECT state, (SELECT count(*) FROM task_resource_locks WHERE task_id='task') FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(state, ("running".into(), 1));
        store
            .close_recovered_task("task", RecoveryOutcome::Succeeded, "owner evidence")
            .unwrap();
        assert!(!store.claim_task("task").unwrap());
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn backup_revokes_running_claim_without_releasing_resource() {
        let root = std::env::temp_dir().join(format!("jarvis-backup-claim-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut store = SqliteStore::create(&root.join("source")).unwrap();
        store
            .create_task(
                &Task {
                    id: "task".into(),
                    version: 1,
                    title: "test".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        store.enqueue_task("task", "resource").unwrap();
        let claim = store.claim_task_identity("task").unwrap().unwrap();
        assert!(store
            .worker_claim_matches("task", 1, "resource", &claim)
            .unwrap());
        store.backup(&root.join("snapshot")).unwrap();
        assert!(store
            .agent_step_with_claim("task", 1, 3, 2, Some(&claim))
            .unwrap());
        let restored = SqliteStore::open(&root.join("snapshot")).unwrap();
        assert!(!restored
            .worker_claim_matches("task", 1, "resource", &claim)
            .unwrap());
        // Owner clears the workspace-wide restore marker after accounting for omitted work.
        restored
            .db
            .execute("DELETE FROM inference_budget WHERE id = -1", [])
            .unwrap();
        drop(restored);
        let mut restored = SqliteStore::open(&root.join("snapshot")).unwrap();
        assert!(!restored.recover_exited_worker(&claim).unwrap());
        assert!(!restored.recover_task("task").unwrap());
        let state: (String, i64) = restored.db.query_row("SELECT state, (SELECT count(*) FROM task_resource_locks WHERE task_id='task') FROM task_queue WHERE task_id='task'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(state, ("running".into(), 1));
        restored
            .close_recovered_task("task", RecoveryOutcome::Succeeded, "owner evidence")
            .unwrap();
        assert!(!restored.recover_task("task").unwrap());
        assert!(!restored.claim_task("task").unwrap());
        assert!(!restored
            .worker_claim_matches("task", 1, "resource", &claim)
            .unwrap());
        assert!(store
            .worker_claim_matches("task", 1, "resource", &claim)
            .unwrap());
        drop(restored);
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn wal_backup_excludes_writers_during_copy_and_restores_history() {
        let root = std::env::temp_dir().join(format!("jarvis-wal-steps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let source = root.join("source");
        let snapshot = root.join("snapshot");
        let mut store = SqliteStore::create(&source).unwrap();
        store.db.pragma_update(None, "journal_mode", "WAL").unwrap();
        let task = Task {
            id: "wal".into(),
            version: 1,
            title: "x".repeat(600_000),
        };
        let initial = Evidence {
            reference: "ref-1".into(),
            provenance: Some("source-1".into()),
            observed_at: Some("2026-11-26T12:00:00Z".into()),
            classification: Some("internal".into()),
        };
        store
            .create_task_with_evidence(&task, "created", &[initial])
            .unwrap();
        let (start_tx, start_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let path = source.join("jarvis.sqlite3");
        let writer = std::thread::spawn(move || {
            let mut db = Connection::open(path).unwrap();
            db.busy_timeout(Duration::from_secs(2)).unwrap();
            start_rx.recv_timeout(Duration::from_secs(5)).unwrap();
            for revision in 2..=4 {
                let tx = db.transaction().unwrap();
                tx.execute("UPDATE tasks SET version = ?1 WHERE id = 'wal'", [revision])
                    .unwrap();
                tx.execute("INSERT INTO events (task_id, event, revision, occurred_at) VALUES ('wal', 'write', ?1, 'now')", [revision]).unwrap();
                tx.execute("INSERT INTO evidence (task_id, reference, provenance, observed_at, classification) VALUES ('wal', ?1, ?2, '2026-11-26T12:00:00Z', 'internal')", params![format!("ref-{revision}"), format!("source-{revision}")]).unwrap();
                tx.commit().unwrap();
            }
            done_tx.send(()).unwrap();
        });
        let mut started = false;
        let probe = Connection::open(source.join("jarvis.sqlite3")).unwrap();
        probe.busy_timeout(Duration::ZERO).unwrap();
        store
            .backup_with_step(&snapshot, || {
                if !started {
                    started = true;
                    let version: i64 = probe
                        .query_row("SELECT version FROM tasks WHERE id = 'wal'", [], |r| {
                            r.get(0)
                        })
                        .unwrap();
                    assert_eq!(version, 1, "ordinary WAL readers must remain available");
                    assert!(
                        probe.execute_batch("BEGIN IMMEDIATE").is_err(),
                        "writer acquired lock during copy"
                    );
                }
            })
            .unwrap();
        assert_eq!(
            SqliteStore::open(&snapshot)
                .unwrap()
                .task("wal")
                .unwrap()
                .unwrap()
                .version,
            1
        );
        start_tx.send(()).unwrap();
        done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        writer.join().unwrap();
        let snapshot = root.join("snapshot-after-writes");
        store.backup(&snapshot).unwrap();
        assert!(
            started,
            "backup must perform an incomplete step before the commits"
        );
        let restored = SqliteStore::open(&snapshot).unwrap();
        assert_eq!(restored.task("wal").unwrap().unwrap().version, 4);
        let audit = restored.audit_metadata("wal").unwrap();
        assert_eq!(audit.len(), 4);
        for (index, row) in audit.iter().enumerate() {
            assert_eq!(row.revision, Some(index as i64 + 1));
            assert_eq!(row.event, if index == 0 { "created" } else { "write" });
            assert!(row.occurred_at.as_deref().is_some_and(|s| !s.is_empty()));
        }
        let evidence = restored.evidence_metadata("wal").unwrap();
        assert_eq!(evidence.len(), 4);
        for (index, row) in evidence.iter().enumerate() {
            assert_eq!(row.reference, format!("ref-{}", index + 1));
            assert_eq!(
                row.provenance.as_deref(),
                Some(format!("source-{}", index + 1).as_str())
            );
            assert_eq!(row.observed_at.as_deref(), Some("2026-11-26T12:00:00Z"));
            assert_eq!(row.classification.as_deref(), Some("internal"));
        }
        drop(restored);
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
}
