//! Owner review only. Never return credentials, request bodies or arbitrary audit fields.
use super::{Connection, SqliteStore, StorageError};
use crate::tool_policy::{valid_action, ToolRequest};
use rusqlite::{params, OptionalExtension, Params, Row};
use serde_json::{json, Value};

fn rows(
    db: &Connection,
    sql: &str,
    args: impl Params,
    project: impl FnMut(&Row<'_>) -> rusqlite::Result<Value>,
) -> Result<Value, StorageError> {
    let mut statement = db.prepare(sql)?;
    let values = statement.query_map(args, project)?;
    Ok(Value::Array(values.collect::<Result<_, _>>()?))
}

impl SqliteStore {
    pub fn center_tasks(&self, offset: u32) -> Result<Value, StorageError> {
        // Never shorten an identifier into a different action target.
        rows(
            &self.db,
            "SELECT t.id,t.version,substr(t.title,1,256),coalesce(q.state,'new'),
                    substr(q.resource,1,128),coalesce(r.steps,0),r.max_steps,
                    (SELECT p.id FROM tool_proposals p
                     WHERE p.task_id=t.id AND p.revision=t.version AND p.status='pending'
                       AND p.expires>unixepoch() AND octet_length(p.id) BETWEEN 1 AND 1024
                       AND NOT EXISTS (SELECT 1 FROM task_restore_quarantine WHERE task_id=t.id)
                       AND (q.task_id IS NULL OR (q.state='waiting_approval' AND q.revision=t.version
                         AND q.wait_key=p.id AND q.wait_request=p.request
                         AND (q.deadline IS NULL OR q.deadline>unixepoch())))
                     ORDER BY p.rowid DESC LIMIT 1)
             FROM tasks t LEFT JOIN task_queue q ON q.task_id=t.id
             LEFT JOIN agent_runtime r ON r.task_id=t.id AND r.revision=t.version
             WHERE octet_length(t.id) BETWEEN 1 AND 4096 ORDER BY t.rowid DESC LIMIT 20 OFFSET ?1",
            [offset],
            |r| {
                Ok(json!({
                    "id":r.get::<_, String>(0)?, "revision":r.get::<_, i64>(1)?,
                    "title":r.get::<_, String>(2)?, "state":r.get::<_, String>(3)?,
                    "resource":r.get::<_, Option<String>>(4)?, "steps":r.get::<_, i64>(5)?,
                    "max_steps":r.get::<_, Option<i64>>(6)?, "proposal":r.get::<_, Option<String>>(7)?
                }))
            },
        )
    }

    pub fn center_detail(&self, task: &str, revision: i64) -> Result<Value, StorageError> {
        // Pin the history and current state to the same snapshot as the revision check.
        let tx = self.db.unchecked_transaction()?;
        let progress = tx.query_row(
            "SELECT coalesce(r.steps,0),r.max_steps,coalesce(r.failures,0),r.max_failures,
                    coalesce(r.pending,0),coalesce(r.terminal,0),q.revision,q.deadline,
                    q.checkpoint IS NOT NULL OR c.consumed IS 0,
                    EXISTS(SELECT 1 FROM task_restore_quarantine WHERE task_id=t.id)
             FROM tasks t LEFT JOIN agent_runtime r ON r.task_id=t.id AND r.revision=t.version
             LEFT JOIN task_queue q ON q.task_id=t.id
             LEFT JOIN mock_observation_checkpoint c ON c.task_id=t.id AND c.revision=t.version
             WHERE t.id=?1 AND t.version=?2",
            params![task, revision],
            |r| {
                Ok(json!({
                    "steps":r.get::<_, i64>(0)?, "max_steps":r.get::<_, Option<i64>>(1)?,
                    "failures":r.get::<_, i64>(2)?, "max_failures":r.get::<_, Option<i64>>(3)?,
                    "pending":r.get::<_, bool>(4)?, "terminal":r.get::<_, bool>(5)?,
                    "queue_revision":r.get::<_, Option<i64>>(6)?, "deadline":r.get::<_, Option<i64>>(7)?,
                    "has_checkpoint":r.get::<_, bool>(8)?, "quarantined":r.get::<_, bool>(9)?
                }))
            },
        )?;
        let events = rows(
            &tx,
            "SELECT id,revision,strftime('%Y-%m-%dT%H:%M:%fZ',occurred_at),
                    CASE WHEN octet_length(event)<=16384 THEN event END
             FROM events WHERE task_id=?1 ORDER BY id DESC LIMIT 40",
            [task],
            event,
        )?;
        let evidence = rows(
            &tx,
            "SELECT rowid,CASE WHEN classification IN ('public','sensitive','private','internal')
                          THEN classification END,
                    strftime('%Y-%m-%dT%H:%M:%fZ',observed_at),provenance IS NOT NULL,
                    CASE WHEN classification='public' AND octet_length(reference)<=29
                         THEN reference END
             FROM evidence WHERE task_id=?1 ORDER BY rowid DESC LIMIT 20",
            [task],
            |r| {
                let reference: Option<String> = r.get(4)?;
                let artifact = reference
                    .as_deref()
                    .and_then(|s| s.strip_prefix("artifact:"))
                    .and_then(|id| id.parse::<u64>().ok());
                Ok(json!({
                    "id":r.get::<_, i64>(0)?, "classification":r.get::<_, Option<String>>(1)?,
                    "observed_at":r.get::<_, Option<String>>(2)?, "has_provenance":r.get::<_, bool>(3)?,
                    "artifact_id":artifact
                }))
            },
        )?;
        let proposals = rows(
            &tx,
            "SELECT id,revision,status,expires,CASE WHEN octet_length(request)<=65536 THEN request END
             FROM tool_proposals WHERE task_id=?1 AND octet_length(id) BETWEEN 1 AND 1024
             ORDER BY rowid DESC LIMIT 20",
            [task],
            |r| {
                let mut item = operation(r.get(4)?);
                item["id"] = json!(r.get::<_, String>(0)?);
                item["revision"] = json!(r.get::<_, i64>(1)?);
                item["status"] = json!(r.get::<_, String>(2)?);
                item["expires"] = json!(r.get::<_, i64>(3)?);
                Ok(item)
            },
        )?;
        let executions = rows(
            &tx,
            "SELECT a.revision,x.pending,CASE WHEN octet_length(a.request)<=65536 THEN a.request END
             FROM tool_executions x JOIN tool_approvals a ON a.id=x.approval_id
             WHERE a.task_id=?1 ORDER BY x.rowid DESC LIMIT 20",
            [task],
            |r| {
                let mut item = operation(r.get(2)?);
                item["revision"] = json!(r.get::<_, i64>(0)?);
                item["pending"] = json!(r.get::<_, bool>(1)?);
                Ok(item)
            },
        )?;
        tx.commit()?;
        Ok(json!({
            "revision":revision,"progress":progress,"events":events,"evidence":evidence,
            "proposals":proposals,"executions":executions
        }))
    }

    /// Only the dispatcher owning this just-finished call may retain its full hold.
    pub fn estimate_panel_usage(&mut self, id: i64, reserved: u64) -> Result<(), StorageError> {
        let amount = i64::try_from(reserved).map_err(|_| StorageError::OperationFailed)?;
        let tx = self.db.transaction()?;
        if tx.execute(
            "UPDATE inference_budget SET pending=0 WHERE id=?1 AND id>0 AND pending=1
             AND tokens=?2 AND task_id IS NULL AND revision IS NULL",
            params![id, amount],
        )? != 1
        {
            return Err(StorageError::OperationFailed);
        }
        tx.execute(
            "INSERT INTO budget_audit(kind,old_limit,new_limit,accounted,occurred_at)
             VALUES ('panel_estimate:' || ?1,?2,?2,?2,strftime('%Y-%m-%dT%H:%M:%fZ','now'))",
            params![id, amount],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn panel_estimates(&self) -> Result<Value, StorageError> {
        Ok(self.db.query_row(
            "SELECT count(*), coalesce(sum(accounted),0) FROM budget_audit
             WHERE kind GLOB 'panel_estimate:*'",
            [],
            |r| Ok(json!({"calls":r.get::<_,i64>(0)?,"tokens":r.get::<_,i64>(1)?})),
        )?)
    }

    pub fn panel_limit(&self) -> Result<Option<u64>, StorageError> {
        Ok(self
            .db
            .query_row(
                "SELECT tokens FROM inference_budget_limit WHERE id=1",
                [],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .map(|limit| limit as u64))
    }

    pub fn center_usage(&self) -> Result<Value, StorageError> {
        Ok(self.db.query_row(
            "SELECT coalesce((SELECT used FROM tool_budget WHERE id=1),0),
                    (SELECT call_limit FROM tool_budget WHERE id=1),coalesce(sum(tokens),0),
                    (SELECT tokens FROM inference_budget_limit WHERE id=1) FROM inference_budget",
            [],
            |r| {
                Ok(json!({
                    "tool":{"used":r.get::<_, i64>(0)?,"limit":r.get::<_, Option<i64>>(1)?},
                    "inference":{"used":r.get::<_, i64>(2)?,"limit":r.get::<_, Option<i64>>(3)?}
                }))
            },
        )?)
    }
}

fn operation(raw: Option<String>) -> Value {
    let Some(request) = raw.and_then(|s| serde_json::from_str::<ToolRequest>(&s).ok()) else {
        return json!({});
    };
    if !valid_action(&request.tool, &request.action) {
        return json!({});
    }
    json!({"tool":request.tool,"action":request.action,"classification":request.data_class})
}

fn known<'a>(value: &'a Value, choices: &[&str]) -> Option<&'a str> {
    value.as_str().filter(|s| choices.contains(s))
}

fn event(row: &Row<'_>) -> rusqlite::Result<Value> {
    let raw = row.get::<_, Option<String>>(3)?.unwrap_or_default();
    let data: Value = serde_json::from_str(&raw).unwrap_or_default();
    let kind = data["type"].as_str().unwrap_or(&raw);
    let mut item = json!({
        "id":row.get::<_, i64>(0)?,"revision":row.get::<_, Option<i64>>(1)?,
        "occurred_at":row.get::<_, Option<String>>(2)?
    });
    match kind {
        "created"
        | "updated"
        | "task_pre_dispatch_retry"
        | "task_policy_updated"
        | "tool_execution_intent"
        | "inference_reconciliation"
        | "persona_checkpoint"
        | "diagnostic_grant_issued"
        | "diagnostic_grant_consumed"
        | "diagnostic_grant_revoked"
        | "workflow_child"
        | "workflow_staging"
        | "workflow_ready"
        | "workflow_cancelled"
        | "legacy_mock_migrated"
        | "offline_queued_checkpoint_resume_authorized" => {}
        "checkpoint_resume_authorized" => {
            item["model_switch"] = json!(data["model_switch"].as_bool());
            item["step"] = json!(data["step"].as_u64());
        }
        "checkpoint" | "workflow_retry" | "workflow_result" | "workflow_join" => {
            item["status"] = json!(known(
                &data["status"],
                &[
                    "thinking",
                    "mock_decision",
                    "verified",
                    "verification_failed",
                    "denied_or_failed",
                    "verification_uncertain",
                    "verification_incomplete",
                    "rework_requested",
                    "mismatch",
                    "denied",
                    "absent",
                    "oversize",
                    "unverified",
                    "partial",
                    "failed"
                ]
            ));
            for key in ["step", "changes", "attempts"] {
                if let Some(n) = data[key].as_u64() {
                    item[key] = json!(n);
                }
            }
            if data["verification"].is_object() {
                item["verification"] = verification(&data["verification"]);
            }
        }
        "tool_execution_outcome"
        | "tool_execution_reconciliation"
        | "task_recovery_closed"
        | "agent_runtime_reconciliation" => {
            let outcomes = [
                "succeeded",
                "failed",
                "cancelled",
                "not_executed",
                "unknown",
            ];
            item["outcome"] = json!(known(&data["outcome"], &outcomes));
        }
        "proposal_closed" => {
            item["reason"] = json!(known(&data["reason"], &["expired", "denied"]));
        }
        _ => {
            item["type"] = json!("other");
            return Ok(item);
        }
    }
    item["type"] = json!(kind);
    let outcomes = match kind {
        "checkpoint_resume_authorized" => &data["outcomes"],
        "checkpoint" if item["status"] == "mock_decision" => &data["context"]["outcomes"],
        _ => return Ok(item),
    };
    if let Some(ids) = outcomes.as_array() {
        let ids = ids.iter().take(32).filter_map(Value::as_u64);
        item["outcomes"] = json!(ids.collect::<Vec<_>>());
    }
    Ok(item)
}

fn verification(v: &Value) -> Value {
    let verdicts = ["PASS", "REWORK", "INCONCLUSIVE", "BLOCKED"];
    let checks: Vec<_> = v["checks"]
        .as_array()
        .into_iter()
        .flatten()
        .take(8)
        .map(|c| {
            json!({"phase":known(&c["phase"], &["v0", "v1", "rework", "calibration"]),
                   "verdict":known(&c["verdict"], &verdicts)})
        })
        .collect();
    let e = &v["evidence"];
    let evidence = e.is_object().then(|| {
        let source = known(&e["source"], &["broker_readback", "runner_evidence"]);
        let class = known(&e["classification"], &["public", "sensitive"]);
        let digest = e["sha256"].as_str().filter(|s| {
            source.is_some()
                && class == Some("public")
                && s.len() == 64
                && s.bytes().all(|b| b.is_ascii_hexdigit())
        });
        json!({"source":source,"classification":class,"sha256":digest,
               "observed_unix_ms":e["observed_unix_ms"].as_u64()})
    });
    json!({
        "level":known(&v["level"], &["V0", "V1"]), "verdict":known(&v["verdict"], &verdicts),
        "criterion":known(&v["criterion"], &["independent_readback", "runner_evidence"]),
        "next":known(&v["next"], &["complete", "review_owner_objective", "review_changed_state",
                                 "obtain_independent_evidence", "review_policy"]),
        "checks":checks,"evidence":evidence
    })
}
