//! Owner-pinned, layered DAG. Only the broker consumes authority.
use crate::verification::{self, Evidence, Phase, Verdict};
use jarvis::storage::{AgentResult, SqliteStore, StorageError, Task, WorkerClaim};
use jarvis::tool_policy::{
    self, Broker, DataClass, ExecutionOutcome, Scope, TaskContract, ToolRequest,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

mod child;
mod schedule;
#[cfg(test)]
mod tests;

const INVALID: &str = "workflow_invalid";
const STORAGE: &str = "workflow_storage";
const UNKNOWN: &str = "reconciliation_required";
type Result<T, E = &'static str> = std::result::Result<T, E>;

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Owner {
    store: PathBuf,
    id: String,
    expires_unix: u64,
    max_calls: usize,
    max_bytes: usize,
    children: Vec<ChildScope>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ChildScope {
    id: String,
    resource: String,
    expected: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    waves: Vec<Vec<Node>>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Node {
    id: String,
    request: ToolRequest,
    #[serde(default)]
    when: When,
    #[serde(default)]
    retries: u32,
}

#[derive(Default, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum When {
    #[default]
    Always,
    AllPassed,
    AnyFailed,
}

struct Workflow {
    owner: Owner,
    plan: Plan,
    parent: String,
    binding: sha2::digest::Output<Sha256>,
    expires: SystemTime,
    cancelled: Arc<AtomicBool>,
}

fn input<T: serde::de::DeserializeOwned>(file: File) -> Result<T> {
    let mut text = String::new();
    file.take(crate::MAX_CONFIG_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|_| INVALID)?;
    if text.len() as u64 > crate::MAX_CONFIG_BYTES || !text.trim_start().starts_with('{') {
        return Err(INVALID);
    }
    serde_json::from_str(&text).map_err(|_| INVALID)
}

fn valid_id(id: &str) -> bool {
    (1..=32).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

impl Workflow {
    fn compile(owner: Owner, plan: Plan) -> Result<Self> {
        let expires = UNIX_EPOCH
            .checked_add(Duration::from_secs(owner.expires_unix))
            .ok_or(INVALID)?;
        let mut hash = Sha256::new();
        hash.update(b"jarvis workflow v1\0");
        hash.update(serde_json::to_vec(&(&owner, &plan)).map_err(|_| INVALID)?);
        for key in [
            "JARVIS_EXECUTOR_SOCKET",
            "JARVIS_EXECUTOR_UID",
            "JARVIS_VERIFIER_FILE",
        ] {
            let value = std::env::var_os(key);
            hash.update([u8::from(value.is_some())]);
            hash.update(value.unwrap_or_default().as_encoded_bytes());
            hash.update([0]);
        }
        let parent = format!("wf:{}", owner.id);
        let flow = Self {
            owner,
            plan,
            parent,
            binding: hash.finalize(),
            expires,
            cancelled: Arc::new(AtomicBool::new(false)),
        };
        flow.validate()?;
        Ok(flow)
    }

    fn validate(&self) -> Result<()> {
        let owner = &self.owner;
        if !valid_id(&owner.id)
            || !(1..=16).contains(&owner.children.len())
            || !(1..=64).contains(&owner.max_calls)
            || !(1..=2048).contains(&owner.max_bytes)
            || !tool_policy::supports_independent_verification("read")
        {
            return Err(INVALID);
        }
        let mut ids = HashSet::new();
        let mut calls = 0;
        for (index, wave) in self.plan.waves.iter().enumerate() {
            if !(1..=4).contains(&wave.len()) {
                return Err(INVALID);
            }
            let mut resources = HashSet::new();
            for node in wave {
                let child = self.scope(node)?;
                if !valid_id(&node.id)
                    || !ids.insert(&node.id)
                    || !resources.insert(&child.resource)
                    || child.expected.len() > owner.max_bytes
                    || (index == 0 && node.when != When::Always)
                    || node.retries > 2
                {
                    return Err(INVALID);
                }
                calls += 2 * (1 + node.retries as usize);
                if calls > owner.max_calls {
                    return Err(INVALID);
                }
                // Expired snapshots remain inspectable for cancellation, never for dispatch.
                if self.expires > SystemTime::now() {
                    tool_policy::validate_request(&self.contract(child), &node.request)
                        .map_err(|_| INVALID)?;
                }
            }
        }
        if ids.len() != owner.children.len() {
            return Err(INVALID);
        }
        Ok(())
    }

    fn scope(&self, node: &Node) -> Result<&ChildScope> {
        self.owner
            .children
            .iter()
            .find(|child| child.id == node.id)
            .ok_or(INVALID)
    }

    fn contract(&self, child: &ChildScope) -> TaskContract {
        TaskContract {
            scopes: vec![Scope::Read],
            tool: "read".into(),
            action: "read".into(),
            resource: child.resource.clone(),
            denied_resources: vec![],
            data_class: DataClass::Public,
            permitted_text: String::new(),
            expires_at: self.expires,
        }
    }

    fn task(&self, id: &str) -> String {
        format!("{}:{id}", self.parent)
    }

    fn title(&self) -> String {
        format!("Workflow v1 {:x}", self.binding)
    }

    fn prepare(&self, store: &mut SqliteStore) -> Result<(), StorageError> {
        let title = self.title();
        let mut parent = Task {
            id: self.parent.clone(),
            version: 0,
            title: title.clone(),
        };
        // Publish revision 1 only after every child has its own queue fence.
        match store.task(&self.parent)? {
            None => store.create_task(&parent, "workflow_staging", &[])?,
            Some(saved) if saved == parent => {}
            _ => return Err(StorageError::OperationFailed),
        }
        for child in &self.owner.children {
            let task = Task {
                id: self.task(&child.id),
                version: 1,
                title: title.clone(),
            };
            match store.task(&task.id)? {
                None => store.create_task(&task, "workflow_child", &[])?,
                Some(saved) if saved == task => {}
                _ => return Err(StorageError::OperationFailed),
            }
            match store.queue_inspect(&task.id)? {
                None => store.enqueue_task(&task.id, &child.resource)?,
                Some((state, Some(1))) if state == "waiting_event" => continue,
                Some((state, Some(1))) if state == "queued" => {}
                _ => return Err(StorageError::OperationFailed),
            }
            store.set_task_policy(&task.id, Some(self.owner.expires_unix as i64), false, 1)?;
            store.queue_wait(&task.id, 1, &self.parent, None)?;
        }
        parent.version = 1;
        let reserved: u32 = self
            .plan
            .waves
            .iter()
            .flatten()
            .map(|n| 2 + 2 * n.retries)
            .sum();
        let event = json!({"type":"workflow_ready","reserved_calls":reserved});
        store.update_task(&parent, &event.to_string())
    }

    fn parent_state(&self, store: &SqliteStore) -> Result<Task> {
        store
            .task(&self.parent)
            .map_err(|_| STORAGE)?
            .filter(|t| match t.version {
                1 => t.title == self.title(),
                2 => t.title == self.title() || t.title == format!("Cancelled {}", self.title()),
                _ => false,
            })
            .ok_or(INVALID)
    }

    fn cancel(&self, store: &mut SqliteStore) -> Result<()> {
        let mut parent = self.parent_state(store)?;
        if parent.version == 2 && parent.title == self.title() {
            return Err("workflow_finished");
        }
        if parent.version == 1 {
            parent.version = 2;
            parent.title = format!("Cancelled {}", self.title());
            store
                .update_task(&parent, "workflow_cancelled")
                .map_err(|_| STORAGE)?;
        }
        for child in &self.owner.children {
            let id = self.task(&child.id);
            let Some((state, Some(1))) = store.queue_inspect(&id).map_err(|_| STORAGE)? else {
                return Err(UNKNOWN);
            };
            if !matches!(state.as_str(), "closed" | "cancelled") {
                store.queue_cancel(&id, 1).map_err(|_| STORAGE)?;
            }
        }
        Ok(())
    }

    fn stopped(&self, store: &SqliteStore) -> Result<bool> {
        Ok(self.cancelled.load(Ordering::Relaxed)
            || SystemTime::now() >= self.expires
            || self.parent_state(store)?.version != 1)
    }

    fn open(&self, action: &str) -> Result<(SqliteStore, File)> {
        let store = SqliteStore::open(&self.owner.store).map_err(|_| STORAGE)?;
        let lock = File::open(&self.owner.store).map_err(|_| STORAGE)?;
        if action != "cancel" {
            lock.try_lock().map_err(|_| "workflow_busy")?;
        }
        Ok((store, lock))
    }

    fn execute(
        &self,
        store: &mut SqliteStore,
        action: &str,
        nodes: &mut schedule::Results,
    ) -> Result<&'static str> {
        if action == "prepare" {
            let remaining = self
                .expires
                .duration_since(SystemTime::now())
                .map_err(|_| INVALID)?;
            if remaining > Duration::from_secs(3600) || self.cancelled.load(Ordering::Relaxed) {
                return Err(INVALID);
            }
            self.prepare(store).map_err(|_| STORAGE)?;
            return Ok("prepared");
        }
        let mut parent = self.parent_state(store)?;
        let cancelled = |store: &mut SqliteStore, nodes: &mut schedule::Results| {
            if action != "runbook" {
                self.cancel(store)?;
                self.completed(store, nodes)?;
            }
            Ok("cancelled")
        };
        if action == "cancel" || parent.title != self.title() {
            return cancelled(store, nodes);
        }
        let finished = parent.version == 2;
        let result = self.schedule(store, nodes, action, finished);
        if !finished && self.stopped(store)? {
            return cancelled(store, nodes);
        }
        let status = match result {
            Err(error @ (UNKNOWN | "blocked")) => {
                self.completed(store, nodes)?;
                return Ok(error);
            }
            other => other?,
        };
        if !finished && status != "paused" {
            // A cancellation and completion compete for the same parent revision.
            parent.version = 2;
            let event = json!({"type":"workflow_join","status":status});
            store
                .update_task(&parent, &event.to_string())
                .map_err(|_| UNKNOWN)?;
        }
        Ok(status)
    }
}

pub(crate) fn runbook(root: &Path, id: &str, max_calls: usize) -> Result<&'static str> {
    if !valid_id(id) || !(1..=64).contains(&max_calls) {
        return Err(INVALID);
    }
    let open = |kind: &str| {
        let path = root.join(format!("{id}.{kind}.json"));
        let file = crate::world::owner_file(&path).map_err(|_| INVALID)?;
        if file.metadata().map_err(|_| INVALID)?.mode() & 0o7777 != 0o600 {
            return Err(INVALID);
        }
        Ok(file)
    };
    let flow = Workflow::compile(input(open("owner")?)?, input(open("plan")?)?)?;
    if flow.owner.id != id
        || flow.owner.store.as_os_str() != root.as_os_str()
        || flow.owner.max_calls > max_calls
        || flow.plan.waves.iter().any(|wave| wave.len() != 1)
    {
        return Err(INVALID);
    }
    let (mut store, _lock) = flow.open("runbook")?;
    flow.execute(&mut store, "runbook", &mut BTreeMap::new())
}

pub(crate) fn run(args: Vec<OsString>) -> Result<()> {
    let [action, owner_flag, owner, plan_flag, plan] = args.as_slice() else {
        return Err(INVALID);
    };
    let action = action.to_str().ok_or(INVALID)?;
    if owner_flag != "--owner"
        || plan_flag != "--plan"
        || !matches!(action, "prepare" | "run" | "step" | "cancel")
    {
        return Err(INVALID);
    }
    let owner = input(crate::open_config(owner).map_err(|_| INVALID)?)?;
    let plan = input(crate::open_config(plan).map_err(|_| INVALID)?)?;
    let flow = Workflow::compile(owner, plan)?;
    let (mut store, lock) = flow.open(action)?;
    for signal in [libc::SIGINT, libc::SIGTERM] {
        signal_hook::flag::register(signal, Arc::clone(&flow.cancelled))
            .map_err(|_| "workflow_signal")?;
    }
    let mut nodes = BTreeMap::new();
    let status = flow.execute(&mut store, action, &mut nodes)?;
    drop(lock);
    let report = json!({"workflow":flow.parent,"status":status,"nodes":nodes});
    writeln!(std::io::stdout(), "{report}").map_err(|_| "output_failed")?;
    match status {
        "prepared" | "verified" | "paused" => Ok(()),
        "cancelled" if action == "cancel" => Ok(()),
        _ => Err(status),
    }
}
