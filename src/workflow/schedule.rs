use super::*;

pub(super) type Results = BTreeMap<String, Value>;

fn state(store: &SqliteStore, task: &str) -> Result<String> {
    match store.queue_inspect(task).map_err(|_| STORAGE)? {
        Some((state, Some(1))) => Ok(state),
        _ => Err(UNKNOWN),
    }
}

// A log entry cannot make a queued or interrupted child successful. Require
// queue closure and the two scoped broker outcomes for a positive V0 result.
fn saved(store: &SqliteStore, task: &str, state: &str) -> Result<Value> {
    let mut outcomes = HashSet::new();
    let mut result = None;
    for event in store.audit_metadata(task).map_err(|_| STORAGE)? {
        if event.revision != Some(1) {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(&event.event) else {
            continue;
        };
        match value["type"].as_str() {
            Some("tool_execution_outcome") if value["outcome"] == "succeeded" => {
                outcomes.insert(value["approval_id"].as_str().ok_or(UNKNOWN)?.to_owned());
            }
            Some("workflow_result") if value["task"] == task && result.is_none() => {
                result = Some(value);
            }
            Some("workflow_result") => return Err(UNKNOWN),
            _ => {}
        }
    }
    let result = result.ok_or(UNKNOWN)?;
    match result["status"].as_str() {
        Some("verified" | "mismatch") if state == "closed" => {
            let attempt = result["attempts"].as_u64().ok_or(UNKNOWN)?;
            if result["verification"]["verdict"] != "PASS"
                || !outcomes.contains(&format!("{task}:{attempt}:read"))
                || !outcomes.contains(&format!("{task}:{attempt}:verify"))
            {
                return Err(UNKNOWN);
            }
        }
        Some("denied" | "absent" | "oversize" | "unverified") => {}
        _ => return Err(UNKNOWN),
    }
    Ok(result)
}

impl Workflow {
    pub(super) fn completed(&self, store: &SqliteStore, nodes: &mut Results) -> Result<()> {
        if self.parent_state(store)?.title != self.title() {
            nodes.clear();
        }
        for child in &self.owner.children {
            let task = self.task(&child.id);
            let current = state(store, &task)?;
            if current == "cancelled" {
                if !store
                    .workflow_failure_before_cancel(&self.parent, &task)
                    .map_err(|_| STORAGE)?
                {
                    continue;
                }
            } else if !matches!(current.as_str(), "closed" | "running") {
                continue;
            }
            let result = match saved(store, &task, &current) {
                Ok(value) => value,
                Err(UNKNOWN) if current == "cancelled" => continue,
                Err(UNKNOWN) => json!({"status":UNKNOWN}),
                Err(error) => return Err(error),
            };
            nodes.insert(child.id.clone(), result);
        }
        Ok(())
    }

    fn wave(&self, store: &mut SqliteStore, ready: &[&Node]) -> Result<()> {
        // Opening a store takes an immediate transaction for schema and integrity checks.
        // Finish that work before any sibling can have a broker intent in flight.
        let mut connections = Vec::new();
        for node in ready {
            let stores = (0..1 + 2 * (1 + node.retries))
                .map(|_| SqliteStore::open(&self.owner.store))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| STORAGE)?;
            connections.push(stores.into_iter());
        }
        let mut claims = Vec::new();
        for (node, stores) in ready.iter().zip(connections) {
            if self.stopped(store)? {
                return Err(UNKNOWN);
            }
            let task = self.task(&node.id);
            if state(store, &task)? == "waiting_event" {
                store
                    .queue_signal(&task, 1, &self.parent)
                    .map_err(|_| UNKNOWN)?;
            }
            if let Some(claim) = store.claim_task_identity(&task).map_err(|_| STORAGE)? {
                claims.push((*node, claim, stores));
            }
        }
        let complete = claims.len() == ready.len();
        std::thread::scope(|scope| -> Result<()> {
            let handles: Vec<_> = claims
                .into_iter()
                .map(|(node, claim, stores)| scope.spawn(move || self.observe(node, claim, stores)))
                .collect();
            for handle in handles {
                handle.join().map_err(|_| UNKNOWN)??;
            }
            Ok(())
        })?;
        if !complete {
            return Err("blocked");
        }
        Ok(())
    }

    pub(super) fn schedule(
        &self,
        store: &mut SqliteStore,
        nodes: &mut Results,
        action: &str,
        finished: bool,
    ) -> Result<&'static str> {
        let mut previous_failed = false;
        let mut advanced = false;
        let mut failed = false;
        let mut passed = false;
        for wave in &self.plan.waves {
            if action == "runbook" && store.foreground_pending().map_err(|_| STORAGE)? {
                return Err("foreground_pending");
            }
            let mut ready = Vec::new();
            for node in wave {
                let task = self.task(&node.id);
                let child = store.task(&task).map_err(|_| STORAGE)?.ok_or(UNKNOWN)?;
                if child.version != 1 || child.title != self.title() {
                    return Err(UNKNOWN);
                }
                let current = state(store, &task)?;
                let enabled = match node.when {
                    When::Always => true,
                    When::AllPassed => !previous_failed,
                    When::AnyFailed => previous_failed,
                };
                let pending = matches!(current.as_str(), "waiting_event" | "queued") && !finished;
                if !enabled {
                    if pending {
                        store.queue_cancel(&task, 1).map_err(|_| STORAGE)?;
                    } else if current != "cancelled" {
                        return Err(UNKNOWN);
                    }
                    nodes.insert(node.id.clone(), json!({"status":"skipped"}));
                } else if pending {
                    ready.push(node);
                } else if current == "closed" || current == "running" {
                    nodes.insert(node.id.clone(), saved(store, &task, &current)?);
                } else {
                    return Err(UNKNOWN);
                }
            }
            if !ready.is_empty() {
                if advanced && action == "step" {
                    return Ok("paused");
                }
                for node in &ready {
                    let task = self.task(&node.id);
                    for attempt in 1..=1 + node.retries {
                        for phase in ["read", "verify"] {
                            let id = format!("{task}:{attempt}:{phase}");
                            if !store.tool_approval_exists(&id).map_err(|_| STORAGE)? {
                                return Err("blocked");
                            }
                        }
                    }
                }
                let width = store.task_capacity().map_err(|_| STORAGE)?;
                for batch in ready.chunks(width) {
                    let execution = self.wave(store, batch);
                    for node in batch {
                        let task = self.task(&node.id);
                        let current = state(store, &task)?;
                        if matches!(current.as_str(), "closed" | "running") {
                            let result = saved(store, &task, &current)?;
                            nodes.insert(node.id.clone(), result);
                        }
                    }
                    execution?;
                }
                advanced = true;
            }
            previous_failed = false;
            for node in wave {
                match nodes.get(&node.id).ok_or(UNKNOWN)?["status"].as_str() {
                    Some("verified") => passed = true,
                    Some("skipped") => {}
                    _ => previous_failed = true,
                }
            }
            failed |= previous_failed;
        }
        Ok(match (passed, failed) {
            (true, false) => "verified",
            (true, true) => "partial",
            _ => "failed",
        })
    }
}
