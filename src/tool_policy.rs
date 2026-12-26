use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::SystemTime;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scope {
    Read,
    Write,
}

pub fn permits(tool: &str, allowed: &[Scope]) -> bool {
    definition(tool).is_some_and(|tool| allowed.contains(&tool.scope))
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DataClass {
    Public,
    Sensitive,
}

#[derive(Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ToolRequest {
    pub tool: String,
    pub action: String,
    pub resource: String,
    pub data_class: DataClass,
    pub arguments: Value,
}

// Constructed and installed by the trusted owner, never deserialized from a request.
// Ownership is moved into the broker; there is no contract mutation API.
pub struct TaskContract {
    pub scopes: Vec<Scope>,
    pub tool: String,
    pub action: String,
    pub resource: String,
    pub denied_resources: Vec<String>,
    pub data_class: DataClass,
    pub permitted_text: String,
    pub expires_at: SystemTime,
}

#[derive(Debug, PartialEq, Eq)]
pub enum BrokerError {
    UnknownTool,
    InvalidResource,
    Denied,
    InvalidArguments,
    Cancelled,
    ReconciliationRequired,
    OutcomeUncertain,
}

/// Execution certainty is distinct from policy and approval decisions. An uncertain
/// result must not be replayed or refunded without trusted reconciliation.
#[derive(Debug, PartialEq, Eq)]
pub enum ExecutionOutcome {
    Executed(Option<String>),
    NotExecuted(BrokerError),
    Uncertain(BrokerError),
}

const INERT_TEXT_MAX_BYTES: usize = 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Executor {
    Echo,
    MockRead,
    RunnerRead,
    MockWrite,
}

struct ToolDefinition {
    name: &'static str,
    purpose: &'static str,
    aliases: &'static str,
    action: &'static str,
    scope: Scope,
    max_text_bytes: usize,
    executor: Executor,
    timeout: &'static str,
    cancellation: &'static str,
    verification: &'static str,
}

// Only the existing synthetic executors belong here. Timeout and cancellation
// describe the actual boundary, not a promise to interrupt SQLite or an effect.
static TOOLS: &[ToolDefinition] = &[
    ToolDefinition {
        name: "inert",
        aliases: "эхо повторить echo repeat",
        purpose: "Echo permitted synthetic text",
        action: "echo",
        scope: Scope::Read,
        max_text_bytes: INERT_TEXT_MAX_BYTES,
        executor: Executor::Echo,
        timeout: "no_hard_execution_timeout",
        cancellation: "pre_dispatch_only",
        verification: "none",
    },
    ToolDefinition {
        name: "read",
        aliases: "читать прочитать чтение проверить состояние статус status inspect",
        purpose: "Read synthetic mock state",
        action: "read",
        scope: Scope::Read,
        max_text_bytes: 0,
        executor: Executor::MockRead,
        timeout: "no_hard_execution_timeout",
        cancellation: "pre_dispatch_only",
        verification: "independent_read",
    },
    ToolDefinition {
        name: "runner_read",
        aliases: "fixture",
        purpose: "Read the isolated runner fixture",
        action: "read",
        scope: Scope::Read,
        max_text_bytes: 64,
        executor: Executor::RunnerRead,
        timeout: "no_hard_execution_timeout",
        cancellation: "pre_dispatch_only",
        verification: "none",
    },
    ToolDefinition {
        name: "write",
        aliases: "запись записать изменить обновить update change",
        purpose: "Write synthetic mock state",
        action: "write",
        scope: Scope::Write,
        max_text_bytes: INERT_TEXT_MAX_BYTES,
        executor: Executor::MockWrite,
        timeout: "no_hard_execution_timeout",
        cancellation: "pre_dispatch_only",
        verification: "independent_read",
    },
];

fn definition(name: &str) -> Option<&'static ToolDefinition> {
    // Only the disposable CI harness registers this tool. Never a runtime switch.
    if name == "runner_read" && option_env!("JARVIS_R07_CI") != Some("fixture") {
        return None;
    }
    TOOLS.iter().find(|tool| {
        tool.name == name
            && matches!(
                (tool.scope, tool.executor, tool.verification),
                (Scope::Read, Executor::Echo, "none")
                    | (Scope::Read, Executor::MockRead, "independent_read")
                    | (Scope::Read, Executor::RunnerRead, "none")
                    | (Scope::Write, Executor::MockWrite, "independent_read")
            )
            && tool.timeout == "no_hard_execution_timeout"
            && tool.cancellation == "pre_dispatch_only"
    })
}

impl ToolDefinition {
    fn schema(&self) -> Value {
        if self.executor == Executor::RunnerRead {
            return serde_json::json!({"type":"object", "required":["text", "endpoint"], "additionalProperties":false, "properties":{"text":{"const":RUNNER_OPERATION_ID}, "endpoint":{"const":RUNNER_ENDPOINT}}});
        }
        serde_json::json!({
            "type": "object",
            "required": ["text"],
            "additionalProperties": false,
            "properties": {"text": {"type": "string", "maxUtf8Bytes": self.max_text_bytes}}
        })
    }

    fn metadata(&self) -> Value {
        use sha2::{Digest, Sha256};
        let example = if self.executor == Executor::RunnerRead {
            serde_json::json!({"text":RUNNER_OPERATION_ID,"endpoint":RUNNER_ENDPOINT})
        } else {
            serde_json::json!({"text":""})
        };
        let mut item = serde_json::json!({
            "id":format!("core.{}",self.name),"aliases":self.aliases,"example":example,
            "output_schema":{"type":["string","null"]},
            "name": self.name, "purpose": self.purpose, "action": self.action,
            "schema": self.schema(), "authorization": "broker_required",
            "risk": match self.scope { Scope::Read => "read", Scope::Write => "write" },
            "effect": match self.executor { Executor::Echo => "none", Executor::MockRead | Executor::RunnerRead => "read", Executor::MockWrite => "mock_write" },
            "resource_dependency": match self.executor { Executor::Echo => "none", Executor::MockRead | Executor::MockWrite => "exclusive_flat_mock", Executor::RunnerRead => "fixed_runner_fixture" },
            "executor": match self.executor { Executor::Echo => "echo", Executor::MockRead => "mock_read", Executor::RunnerRead => "runner_read", Executor::MockWrite => "mock_write" },
            "timeout": self.timeout,
            "cancellation": self.cancellation,
            "verification": {
                "capability": self.verification,
                "performed_by": if self.verification == "independent_read" { "separate_agent_workflow" } else { "none" },
                "broker_verifies": false,
            },
        });
        item["version"] = serde_json::json!(format!("{:x}", Sha256::digest(item.to_string())));
        item
    }
}

/// Informational only: enumeration never grants authority.
pub fn tool_catalog() -> Vec<Value> {
    TOOLS
        .iter()
        .filter(|tool| definition(tool.name).is_some())
        .map(ToolDefinition::metadata)
        .collect()
}

/// Absence or an unsupported verification method is never a verification grant.
pub fn supports_independent_verification(name: &str) -> bool {
    definition(name).is_some_and(|tool| tool.verification == "independent_read")
}

/// Argument schema; maxUtf8Bytes counts UTF-8 bytes, not Unicode characters.
pub fn tool_schema(name: &str) -> Option<Value> {
    definition(name).map(ToolDefinition::schema)
}

fn inert_text(arguments: &Value, max_text_bytes: usize) -> Option<&str> {
    let object = arguments.as_object()?;
    if object.len() != 1 {
        return None;
    }
    let text = object.get("text")?.as_str()?;
    (text.len() <= max_text_bytes).then_some(text)
}

#[derive(Debug, PartialEq, Eq)]
pub enum RegisteredTool {
    Inert { text: String },
    Read { text: String },
    RunnerRead { text: String },
    Write { text: String },
}

pub fn validate_tool(name: &str, arguments: &Value) -> Result<RegisteredTool, BrokerError> {
    let definition = definition(name).ok_or(BrokerError::UnknownTool)?;
    let text = if definition.executor == Executor::RunnerRead {
        let object = arguments.as_object().ok_or(BrokerError::InvalidArguments)?;
        if object.len() != 2
            || object.get("endpoint").and_then(Value::as_str) != Some(RUNNER_ENDPOINT)
        {
            return Err(BrokerError::InvalidArguments);
        }
        object
            .get("text")
            .and_then(Value::as_str)
            .ok_or(BrokerError::InvalidArguments)?
    } else {
        inert_text(arguments, definition.max_text_bytes).ok_or(BrokerError::InvalidArguments)?
    }
    .to_owned();
    if definition.executor == Executor::RunnerRead && text != RUNNER_OPERATION_ID {
        return Err(BrokerError::InvalidArguments);
    }
    Ok(match definition.executor {
        Executor::Echo => RegisteredTool::Inert { text },
        Executor::MockRead => RegisteredTool::Read { text },
        Executor::RunnerRead => RegisteredTool::RunnerRead { text },
        Executor::MockWrite => RegisteredTool::Write { text },
    })
}

pub(crate) fn valid_action(tool: &str, action: &str) -> bool {
    definition(tool).is_some_and(|tool| tool.action == action)
}

pub(crate) fn valid_target(tool: &str, resource: &str) -> bool {
    definition(tool).is_some_and(|tool| match tool.executor {
        Executor::RunnerRead => resource == "fixture/item",
        Executor::Echo => !resource.is_empty() && resource.len() <= 128,
        Executor::MockRead | Executor::MockWrite => crate::storage::flat_mock(resource),
    })
}

pub fn validate_request(
    contract: &TaskContract,
    request: &ToolRequest,
) -> Result<RegisteredTool, BrokerError> {
    let tool = validate_tool(&request.tool, &request.arguments)?;
    if !valid_target(&request.tool, &request.resource) {
        return Err(BrokerError::InvalidResource);
    }
    if SystemTime::now() >= contract.expires_at
        || !permits(&request.tool, &contract.scopes)
        || request.tool != contract.tool
        || !valid_action(&request.tool, &request.action)
        || request.action != contract.action
        || request.resource != contract.resource
        || contract.denied_resources.contains(&request.resource)
        || request.data_class != contract.data_class
        || (request.tool == "runner_read" && request.data_class != DataClass::Public)
    {
        return Err(BrokerError::Denied);
    }
    let text = match &tool {
        RegisteredTool::Inert { text }
        | RegisteredTool::Read { text }
        | RegisteredTool::RunnerRead { text }
        | RegisteredTool::Write { text } => text,
    };
    if text != &contract.permitted_text {
        return Err(BrokerError::Denied);
    }
    Ok(tool)
}

/// Informational metadata for the single tool selected by the trusted contract.
/// Discovery does not issue or consume an approval.
pub fn discover_tools(contract: &TaskContract) -> Vec<Value> {
    let request = ToolRequest {
        tool: contract.tool.clone(),
        action: contract.action.clone(),
        resource: contract.resource.clone(),
        data_class: contract.data_class,
        arguments: if contract.tool == "runner_read" {
            serde_json::json!({"text": contract.permitted_text, "endpoint": RUNNER_ENDPOINT})
        } else {
            serde_json::json!({"text": contract.permitted_text})
        },
    };
    if validate_request(contract, &request).is_err() {
        return vec![];
    }
    match tool_schema(&contract.tool) {
        Some(schema) => vec![serde_json::json!({
            "name": contract.tool,
            "action": contract.action,
            "arguments": schema,
        })],
        None => vec![],
    }
}

// The owner must keep broker construction outside the untrusted request path.
// This in-process boundary does not authenticate callers or isolate processes.
pub struct Broker {
    contract: TaskContract,
    approval: Option<(crate::storage::SqliteStore, String, String, i64)>,
    executions: usize,
    claim: Option<crate::storage::WorkerClaim>,
    diagnostic_grant: bool,
}

impl Broker {
    pub fn new(contract: TaskContract) -> Self {
        Self {
            contract,
            approval: None,
            executions: 0,
            claim: None,
            diagnostic_grant: false,
        }
    }

    // The owner installs the trusted task identity and selects an issued approval.
    pub fn with_approval(
        contract: TaskContract,
        store: crate::storage::SqliteStore,
        id: String,
        task: String,
        revision: i64,
    ) -> Self {
        Self {
            contract,
            approval: Some((store, id, task, revision)),
            executions: 0,
            claim: None,
            diagnostic_grant: false,
        }
    }

    pub fn with_diagnostic_grant(mut self) -> Self {
        self.diagnostic_grant = true;
        self
    }

    pub fn with_claim(mut self, claim: crate::storage::WorkerClaim) -> Self {
        self.claim = Some(claim);
        self
    }

    pub fn executions(&self) -> usize {
        self.executions
    }

    pub fn execute(&mut self, request: &ToolRequest) -> ExecutionOutcome {
        self.execute_cancellable(request, &std::sync::atomic::AtomicBool::new(false))
    }

    pub fn execute_cancellable(
        &mut self,
        request: &ToolRequest,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> ExecutionOutcome {
        match self.call_inner(request, cancelled) {
            Ok(value) => ExecutionOutcome::Executed(value),
            Err(error @ (BrokerError::OutcomeUncertain | BrokerError::ReconciliationRequired)) => {
                ExecutionOutcome::Uncertain(error)
            }
            Err(
                error @ (BrokerError::UnknownTool
                | BrokerError::InvalidResource
                | BrokerError::Denied
                | BrokerError::InvalidArguments
                | BrokerError::Cancelled),
            ) => ExecutionOutcome::NotExecuted(error),
        }
    }

    pub fn call(&mut self, request: &ToolRequest) -> Result<String, BrokerError> {
        self.call_cancellable(request, &std::sync::atomic::AtomicBool::new(false))
    }

    pub fn call_cancellable(
        &mut self,
        request: &ToolRequest,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<String, BrokerError> {
        match self.execute_cancellable(request, cancelled) {
            ExecutionOutcome::Executed(value) => Ok(value.unwrap_or_default()),
            ExecutionOutcome::NotExecuted(error) | ExecutionOutcome::Uncertain(error) => Err(error),
        }
    }

    /// A read preserves absence separately from an existing empty value.
    pub fn read_cancellable(
        &mut self,
        request: &ToolRequest,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<Option<String>, BrokerError> {
        if request.tool != "read" {
            return Err(BrokerError::Denied);
        }
        match self.execute_cancellable(request, cancelled) {
            ExecutionOutcome::Executed(value) => Ok(value),
            ExecutionOutcome::NotExecuted(error) | ExecutionOutcome::Uncertain(error) => Err(error),
        }
    }

    fn call_inner(
        &mut self,
        request: &ToolRequest,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<Option<String>, BrokerError> {
        use std::sync::atomic::Ordering;
        if cancelled.load(Ordering::Relaxed) {
            return Err(BrokerError::Cancelled);
        }
        let tool = validate_request(&self.contract, request)?;
        let definition = definition(&request.tool).ok_or(BrokerError::UnknownTool)?;
        // This mode is deliberately read-only. Never fall back to the in-process
        // mock if isolation was requested but provisioning or transport fails.
        let executor_socket = std::env::var_os("JARVIS_EXECUTOR_SOCKET");
        let executor_uid = std::env::var_os("JARVIS_EXECUTOR_UID");
        if executor_socket.is_some() != executor_uid.is_some()
            || (executor_socket.is_some() && !matches!(tool, RegisteredTool::Read { .. }))
        {
            return Err(BrokerError::Denied);
        }
        if matches!(tool, RegisteredTool::RunnerRead { .. })
            && (!runner_isolated() || !runner_socket_trusted())
        {
            return Err(BrokerError::Denied);
        }
        let contract = &self.contract;
        let (store, id, task, revision) = self.approval.as_mut().ok_or(BrokerError::Denied)?;
        let mut execution_id = id.clone();
        let admitted = if self.diagnostic_grant {
            store.consume_tool_authority(
                id,
                task,
                *revision,
                request,
                contract.expires_at,
                self.claim.as_ref(),
                cancelled,
                true,
                &mut execution_id,
            )
        } else {
            store.consume_tool_approval(
                id,
                task,
                *revision,
                request,
                contract.expires_at,
                self.claim.as_ref(),
                cancelled,
            )
        };
        match admitted {
            Ok(Some(true)) => {}
            Ok(None) => return Err(BrokerError::ReconciliationRequired),
            Ok(Some(false)) if cancelled.load(Ordering::Relaxed) => {
                return Err(BrokerError::Cancelled)
            }
            _ => return Err(BrokerError::Denied),
        }
        #[cfg(test)]
        tests::pause_after_intent();
        // A consumed approval remains pending on a failed freshness check; the
        // owner must reconcile the durable intent before any further call.
        if !store.tool_approval_is_fresh(&execution_id).unwrap_or(false)
            || !store
                .dispatch_claim_authorized(task, *revision, self.claim.as_ref())
                .unwrap_or(false)
            || SystemTime::now() >= contract.expires_at
            || cancelled.load(Ordering::Relaxed)
        {
            return Err(BrokerError::ReconciliationRequired);
        }
        self.executions += 1;
        let result = match (definition.executor, tool) {
            (Executor::Echo, RegisteredTool::Inert { text }) => Some(text),
            (Executor::MockRead, RegisteredTool::Read { .. }) => {
                if let Some(path) = executor_socket.as_deref() {
                    isolated_read(
                        path,
                        executor_uid.as_deref().ok_or(BrokerError::Denied)?,
                        request,
                        || {
                            store.tool_approval_is_fresh(&execution_id).unwrap_or(false)
                                && store
                                    .dispatch_claim_authorized(task, *revision, self.claim.as_ref())
                                    .unwrap_or(false)
                                && SystemTime::now() < contract.expires_at
                                && !cancelled.load(Ordering::Relaxed)
                        },
                    )
                    .map_err(|_| BrokerError::OutcomeUncertain)?
                } else {
                    store
                        .mock_read(&request.resource, request.data_class)
                        .map_err(|_| BrokerError::OutcomeUncertain)?
                }
            }
            (Executor::RunnerRead, RegisteredTool::RunnerRead { .. }) => {
                if !runner_socket_trusted() {
                    return Err(BrokerError::OutcomeUncertain);
                }
                isolated_read(
                    std::ffi::OsStr::new(RUNNER_ENDPOINT),
                    std::ffi::OsStr::new("22001"),
                    request,
                    || {
                        runner_isolated()
                            && store.tool_approval_is_fresh(&execution_id).unwrap_or(false)
                            && store
                                .dispatch_claim_authorized(task, *revision, self.claim.as_ref())
                                .unwrap_or(false)
                            && SystemTime::now() < contract.expires_at
                            && !cancelled.load(Ordering::Relaxed)
                    },
                )
                .map_err(|_| BrokerError::OutcomeUncertain)?
            }
            (Executor::MockWrite, RegisteredTool::Write { text }) => {
                store
                    .mock_write(&request.resource, &text, request.data_class)
                    .map_err(|_| BrokerError::OutcomeUncertain)?;
                Some(text)
            }
            _ => return Err(BrokerError::ReconciliationRequired),
        };
        #[cfg(test)]
        tests::pause_after_write(cancelled);
        store
            .record_tool_outcome(&execution_id, task, *revision)
            .map_err(|_| BrokerError::OutcomeUncertain)?;
        Ok(result)
    }
}

/// Verify the one synthetic external fixture independently of the executor.
/// The trusted provisioner maps mock/item to a root-owned immutable file.
pub fn verify_isolated_evidence(resource: &str, class: DataClass, observed: &str) -> bool {
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    use std::path::{Component, PathBuf};

    if std::env::var_os("JARVIS_EXECUTOR_SOCKET").is_none()
        && std::env::var_os("JARVIS_EXECUTOR_UID").is_none()
    {
        return true;
    }
    if resource != "mock/item" || class != DataClass::Public {
        return false;
    }
    let Some(path) = std::env::var_os("JARVIS_VERIFIER_FILE") else {
        return false;
    };
    let path = std::path::Path::new(&path);
    if !path.is_absolute() {
        return false;
    }
    let mut current = PathBuf::new();
    for component in path.components() {
        match component {
            Component::RootDir | Component::Normal(_) => current.push(component.as_os_str()),
            _ => return false,
        }
        let Ok(meta) = std::fs::symlink_metadata(&current) else {
            return false;
        };
        let uid = unsafe { libc::geteuid() };
        if meta.file_type().is_symlink() || (meta.uid() != 0 && meta.uid() != uid) {
            return false;
        }
        if current != path
            && (!meta.is_dir() || (meta.mode() & 0o022 != 0 && meta.mode() & 0o1000 == 0))
        {
            return false;
        }
    }
    let Ok(file) = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open(path)
    else {
        return false;
    };
    let Ok(meta) = file.metadata() else {
        return false;
    };
    if !meta.is_file() || meta.uid() != 0 || meta.mode() & 0o222 != 0 || meta.len() > 4096 {
        return false;
    }
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes).is_ok()
        && bytes.len() <= 4096
        && bytes == observed.as_bytes()
}

/// Verify only the fixed CI fixture against root-provisioned, read-only evidence.
/// Root and the dedicated service account are trusted; this is not attestation.
pub fn verify_runner_evidence(request: &ToolRequest, observed: &str) -> Option<String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for key in ["CapEff:", "CapPrm:", "CapAmb:"] {
        let value = status.lines().find_map(|line| line.strip_prefix(key))?;
        if u64::from_str_radix(value.trim(), 16).ok()? != 0 {
            return None;
        }
    }
    if unsafe { libc::geteuid() } != 22002
        || request.tool != "runner_read"
        || request.action != "read"
        || request.resource != "fixture/item"
        || request.data_class != DataClass::Public
        || request.arguments
            != serde_json::json!({"text": RUNNER_OPERATION_ID, "endpoint": RUNNER_ENDPOINT})
    {
        return None;
    }
    for path in ["/", "/run", "/run/jarvis-r07-evidence"] {
        let meta = std::fs::symlink_metadata(path).ok()?;
        if !meta.is_dir() || meta.uid() != 0 || meta.mode() & 0o022 != 0 {
            return None;
        }
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC)
        .open("/run/jarvis-r07-evidence/fixture.json")
        .ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() || meta.uid() != 0 || meta.mode() & 0o222 != 0 || meta.len() > 4096 {
        return None;
    }
    let mut bytes = Vec::new();
    file.take(4097).read_to_end(&mut bytes).ok()?;
    if bytes.len() > 4096 {
        return None;
    }
    let expected = serde_json::json!({"tool":"runner_read", "action":"read", "resource":"fixture/item", "data_class":"public", "endpoint":RUNNER_ENDPOINT, "operation":RUNNER_OPERATION_ID, "value":observed});
    if serde_json::from_slice::<serde_json::Value>(&bytes).ok()? != expected {
        return None;
    }
    Some(format!("{:x}", Sha256::digest(&bytes)))
}

// This constant binds the approved request to an operation; it is not authentication.
pub const RUNNER_ENDPOINT: &str = "/run/jarvis-r07-read/service.sock";
pub const RUNNER_OPERATION_ID: &str =
    "afea7a84688dc7f85f56fbff7dd8b4add5701e48c1b88a0f78b3dda844634275";

fn runner_socket_trusted() -> bool {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    ["/", "/run", "/run/jarvis-r07-read"].iter().all(|path| {
        std::fs::symlink_metadata(path)
            .is_ok_and(|m| m.is_dir() && m.uid() == 0 && m.mode() & 0o022 == 0)
    }) && std::fs::symlink_metadata(RUNNER_ENDPOINT).is_ok_and(|m| {
        m.file_type().is_socket() && m.uid() == 0 && m.gid() == 22002 && m.mode() & 0o7777 == 0o660
    })
}

fn runner_isolated() -> bool {
    let Ok(links) = std::fs::read_to_string("/proc/self/net/dev") else {
        return false;
    };
    let mut interfaces = links
        .lines()
        .skip(2)
        .filter_map(|line| line.split_once(':').map(|(name, _)| name.trim()));
    let mut limit = unsafe { std::mem::zeroed::<libc::rlimit>() };
    (unsafe {
        libc::geteuid() == 22002
            && libc::getgroups(0, std::ptr::null_mut()) == 0
            && libc::getrlimit(libc::RLIMIT_CORE, &mut limit) == 0
            && limit.rlim_cur == 0
            && limit.rlim_max == 0
    }) && unsafe { libc::prctl(libc::PR_GET_NO_NEW_PRIVS, 0, 0, 0, 0) == 1 }
        && interfaces.next() == Some("lo")
        && interfaces.next().is_none()
}

// Linux peer credentials authenticate the dedicated executor account, not its
// output. The caller treats all returned content as untrusted observation data.
fn connect_executor(path: &std::ffi::OsStr) -> Result<std::os::unix::net::UnixStream, ()> {
    use std::os::fd::{AsRawFd, FromRawFd};
    use std::os::unix::{ffi::OsStrExt, net::UnixStream};
    let bytes = path.as_bytes();
    let mut address: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    if bytes.is_empty() || bytes.len() >= address.sun_path.len() || bytes.contains(&0) {
        return Err(());
    }
    address.sun_family = libc::AF_UNIX as libc::sa_family_t;
    for (dst, src) in address.sun_path.iter_mut().zip(bytes) {
        *dst = *src as libc::c_char;
    }
    let fd = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        )
    };
    if fd < 0 {
        return Err(());
    }
    let stream = unsafe { UnixStream::from_raw_fd(fd) };
    let len = (std::mem::size_of::<libc::sa_family_t>() + bytes.len() + 1) as libc::socklen_t;
    if unsafe { libc::connect(fd, &address as *const _ as *const libc::sockaddr, len) } != 0 {
        let error = std::io::Error::last_os_error().raw_os_error();
        if error != Some(libc::EINPROGRESS) {
            return Err(());
        }
        let mut poll = libc::pollfd {
            fd: stream.as_raw_fd(),
            events: libc::POLLOUT,
            revents: 0,
        };
        if unsafe { libc::poll(&mut poll, 1, 1000) } != 1 {
            return Err(());
        }
        let mut error: libc::c_int = 0;
        let mut len = std::mem::size_of_val(&error) as libc::socklen_t;
        if unsafe {
            libc::getsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_ERROR,
                &mut error as *mut _ as *mut _,
                &mut len,
            )
        } != 0
            || error != 0
        {
            return Err(());
        }
    }
    stream.set_nonblocking(false).map_err(|_| ())?;
    Ok(stream)
}

fn isolated_read(
    path: &std::ffi::OsStr,
    executor_uid: &std::ffi::OsStr,
    request: &ToolRequest,
    fresh: impl FnOnce() -> bool,
) -> Result<Option<String>, ()> {
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::time::{Duration, Instant};

    let uid: libc::uid_t = executor_uid.to_str().ok_or(())?.parse().map_err(|_| ())?;
    if uid == 0 || uid == unsafe { libc::geteuid() } {
        return Err(());
    }
    let mut socket = connect_executor(path)?;
    let mut peer: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    if unsafe {
        libc::getsockopt(
            socket.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            &mut peer as *mut _ as *mut _,
            &mut len,
        )
    } != 0
        || len as usize != std::mem::size_of::<libc::ucred>()
        || peer.uid != uid
    {
        return Err(());
    }
    socket
        .set_read_timeout(Some(Duration::from_secs(1)))
        .map_err(|_| ())?;
    socket
        .set_write_timeout(Some(Duration::from_secs(1)))
        .map_err(|_| ())?;
    let payload = serde_json::to_vec(request).map_err(|_| ())?;
    #[cfg(test)]
    tests::pause_after_executor_connect();
    if !fresh() {
        return Err(());
    }
    socket.write_all(&payload).map_err(|_| ())?;
    socket.shutdown(std::net::Shutdown::Write).map_err(|_| ())?;
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut response = Vec::new();
    loop {
        let remaining = deadline.checked_duration_since(Instant::now()).ok_or(())?;
        if remaining.is_zero() {
            return Err(());
        }
        socket.set_read_timeout(Some(remaining)).map_err(|_| ())?;
        let mut buf = [0; 1024];
        let n = socket.read(&mut buf).map_err(|_| ())?;
        if n == 0 {
            break;
        }
        response.extend_from_slice(&buf[..n]);
        if response.len() > 4096 {
            return Err(());
        }
    }
    serde_json::from_slice(&response).map_err(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires disposable Actions namespace fixture"]
    fn runner_service_auth() {
        let valid = std::env::var("VALID").unwrap() == "1";
        assert_eq!(runner_socket_trusted(), valid);
        if valid {
            let request = ToolRequest {
                tool: "runner_read".into(),
                action: "read".into(),
                resource: "fixture/item".into(),
                data_class: DataClass::Public,
                arguments: serde_json::json!({"text": RUNNER_OPERATION_ID, "endpoint": RUNNER_ENDPOINT}),
            };
            assert_eq!(
                isolated_read(RUNNER_ENDPOINT.as_ref(), "22001".as_ref(), &request, || {
                    true
                }),
                Ok(Some("fixture value".into()))
            );
        }
    }
    use crate::storage::{ReconciliationOutcome, SqliteStore, Task};
    use std::io::{Read, Write};
    use std::os::fd::AsRawFd;
    use std::process::{Command, Stdio};
    use std::time::Duration;

    thread_local! {
        static AFTER_INTENT: std::cell::RefCell<Option<std::sync::Arc<std::sync::Barrier>>> = const { std::cell::RefCell::new(None) };
        static AFTER_EXECUTOR_CONNECT: std::cell::RefCell<Option<(std::sync::mpsc::SyncSender<()>, std::sync::mpsc::Receiver<()>)>> = const { std::cell::RefCell::new(None) };
    }

    pub(super) fn pause_after_intent() {
        AFTER_INTENT.with(|hook| {
            if let Some(barrier) = hook.borrow().as_ref() {
                barrier.wait();
                barrier.wait();
            }
        });
    }

    pub(super) fn pause_after_executor_connect() {
        AFTER_EXECUTOR_CONNECT.with(|hook| {
            if let Some((ready, resume)) = hook.borrow().as_ref() {
                ready.send(()).unwrap();
                resume.recv_timeout(Duration::from_secs(15)).unwrap();
            }
        });
    }

    #[test]
    #[ignore = "requires provisioned disposable separate-UID executor"]
    fn isolated_cancel_or_expiry_after_connect_never_dispatches() {
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            mpsc, Arc,
        };
        for cancel in [true, false] {
            let root = std::env::temp_dir().join(format!(
                "jarvis-connect-fresh-{}-{cancel}",
                std::process::id()
            ));
            let mut store = SqliteStore::create(&root).unwrap();
            store
                .create_task(
                    &Task {
                        id: "task".into(),
                        version: 1,
                        title: "fixture".into(),
                    },
                    "created",
                    &[],
                )
                .unwrap();
            store.initialize_tool_budget(1).unwrap();
            let resource = format!("mock/fresh-{cancel}");
            let request = ToolRequest {
                tool: "read".into(),
                action: "read".into(),
                resource: resource.clone(),
                data_class: DataClass::Public,
                arguments: serde_json::json!({"text":""}),
            };
            let expiry = SystemTime::now() + Duration::from_secs(8);
            store
                .issue_tool_approval("one", "task", 1, &request, expiry)
                .unwrap();
            let contract = TaskContract {
                scopes: vec![Scope::Read],
                tool: "read".into(),
                action: "read".into(),
                resource: resource.clone(),
                denied_resources: vec![],
                data_class: DataClass::Public,
                permitted_text: "".into(),
                expires_at: expiry,
            };
            let (ready_tx, ready_rx) = mpsc::sync_channel(0);
            let (resume_tx, resume_rx) = mpsc::channel();
            let cancelled = Arc::new(AtomicBool::new(false));
            let worker_cancelled = cancelled.clone();
            let worker = std::thread::spawn(move || {
                AFTER_EXECUTOR_CONNECT.with(|h| *h.borrow_mut() = Some((ready_tx, resume_rx)));
                let mut broker =
                    Broker::with_approval(contract, store, "one".into(), "task".into(), 1);
                broker.call_cancellable(&request, &worker_cancelled)
            });
            ready_rx
                .recv_timeout(Duration::from_secs(5))
                .expect("broker did not connect");
            if cancel {
                cancelled.store(true, Ordering::SeqCst);
            } else {
                std::thread::sleep(
                    expiry.duration_since(SystemTime::now()).unwrap_or_default()
                        + Duration::from_millis(100),
                );
            }
            resume_tx.send(()).unwrap();
            assert_eq!(worker.join().unwrap(), Err(BrokerError::OutcomeUncertain));
            let db = rusqlite::Connection::open(root.join("jarvis.sqlite3")).unwrap();
            let state: (i64, i64) = db.query_row("SELECT (SELECT consumed FROM tool_approvals WHERE id='one'), (SELECT pending FROM tool_executions WHERE approval_id='one')", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
            assert_eq!(state, (1, 1));
            drop(db);
            let request = ToolRequest {
                tool: "read".into(),
                action: "read".into(),
                resource: resource.clone(),
                data_class: DataClass::Public,
                arguments: serde_json::json!({"text":""}),
            };
            let contract = TaskContract {
                scopes: vec![Scope::Read],
                tool: "read".into(),
                action: "read".into(),
                resource: resource.clone(),
                denied_resources: vec![],
                data_class: DataClass::Public,
                permitted_text: "".into(),
                expires_at: SystemTime::now() + Duration::from_secs(60),
            };
            let mut reopened = Broker::with_approval(
                contract,
                SqliteStore::open(&root).unwrap(),
                "one".into(),
                "task".into(),
                1,
            );
            assert!(matches!(
                reopened.call(&request),
                Err(BrokerError::ReconciliationRequired | BrokerError::Denied)
            ));
            drop(reopened);
            // Synchronize with the single-threaded fixture after the tested connection.
            let mut probe = std::os::unix::net::UnixStream::connect(
                std::env::var_os("JARVIS_EXECUTOR_SOCKET").unwrap(),
            )
            .unwrap();
            probe
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            probe.write_all(b"{\"probe\":\"sync\"}").unwrap();
            probe.shutdown(std::net::Shutdown::Write).unwrap();
            let mut ignored = Vec::new();
            probe.read_to_end(&mut ignored).unwrap();
            let log =
                std::fs::read_to_string(std::env::var_os("JARVIS_EXECUTOR_REQUEST_LOG").unwrap())
                    .unwrap();
            assert!(
                log.contains("sync"),
                "fixture did not process synchronization probe"
            );
            assert!(!log.contains(&resource), "stale request reached executor");
        }
    }

    #[test]
    fn killed_diagnostic_read_keeps_consumed_intent_and_blocks_replay() {
        use std::sync::atomic::AtomicBool;
        let request: ToolRequest = serde_json::from_value(serde_json::json!({"tool":"read","action":"read","resource":"mock/item","data_class":"public","arguments":{"text":""}})).unwrap();
        let contract = || TaskContract {
            scopes: vec![Scope::Read],
            tool: "read".into(),
            action: "read".into(),
            resource: "mock/item".into(),
            denied_resources: vec![],
            data_class: DataClass::Public,
            permitted_text: String::new(),
            expires_at: SystemTime::now() + Duration::from_secs(300),
        };
        if let Some(path) = std::env::var_os("JARVIS_CRASH_CHILD") {
            let store = SqliteStore::open(std::path::Path::new(&path)).unwrap();
            let mut broker = Broker::with_approval(contract(), store, "g".into(), "task".into(), 1)
                .with_diagnostic_grant();
            let _ = broker.call(&request);
            panic!("expected to be killed");
        }
        let path = std::env::temp_dir().join(format!("jarvis-grant-crash-{}", std::process::id()));
        let mut store = SqliteStore::create(&path).unwrap();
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
        store.initialize_tool_budget(2).unwrap();
        store
            .issue_diagnostic_grant(
                "g",
                "task",
                1,
                &request,
                SystemTime::now() + Duration::from_secs(300),
                2,
                &AtomicBool::new(false),
            )
            .unwrap();
        drop(store);
        let mut child = Command::new(std::env::current_exe().unwrap()).args(["--exact", "tool_policy::tests::killed_diagnostic_read_keeps_consumed_intent_and_blocks_replay", "--nocapture"]).env("JARVIS_CRASH_CHILD", &path).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let mut poll = libc::pollfd {
            fd: stderr.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut poll, 1, 30_000) };
        if ready != 1 {
            let _ = child.kill();
            let _ = child.wait();
            panic!("child did not reach post-read boundary");
        }
        let mut signal = [0];
        stderr.read_exact(&mut signal).unwrap();
        assert_eq!(&signal, b"!");
        child.kill().unwrap();
        child.wait().unwrap();
        let db = rusqlite::Connection::open(path.join("jarvis.sqlite3")).unwrap();
        let state = || -> (i64, i64, i64, i64) {
            db.query_row("SELECT (SELECT remaining FROM diagnostic_grants WHERE id='g'),(SELECT used FROM tool_budget),(SELECT count(*) FROM tool_executions WHERE pending=1),(SELECT count(*) FROM events WHERE event LIKE '%tool_execution_outcome%')", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap()
        };
        assert_eq!(state(), (1, 1, 1, 0));
        let store = SqliteStore::open(&path).unwrap();
        let mut broker = Broker::with_approval(contract(), store, "g".into(), "task".into(), 1)
            .with_diagnostic_grant();
        assert_eq!(
            broker.call(&request),
            Err(BrokerError::ReconciliationRequired)
        );
        assert_eq!(state(), (1, 1, 1, 0));
        drop(broker);
        drop(db);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn revocation_after_admission_preserves_intent_but_blocks_later_calls() {
        use std::sync::{atomic::AtomicBool, Arc, Barrier};
        let path =
            std::env::temp_dir().join(format!("jarvis-revoke-inflight-{}", std::process::id()));
        let mut store = SqliteStore::create(&path).unwrap();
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
        store.initialize_tool_budget(2).unwrap();
        let request: ToolRequest = serde_json::from_value(serde_json::json!({"tool":"read","action":"read","resource":"mock/item","data_class":"public","arguments":{"text":""}})).unwrap();
        store
            .issue_diagnostic_grant(
                "g",
                "task",
                1,
                &request,
                SystemTime::now() + Duration::from_secs(300),
                2,
                &AtomicBool::new(false),
            )
            .unwrap();
        drop(store);
        let barrier = Arc::new(Barrier::new(2));
        let child_barrier = barrier.clone();
        let child_path = path.clone();
        let child_request: ToolRequest =
            serde_json::from_value(serde_json::to_value(&request).unwrap()).unwrap();
        let worker = std::thread::spawn(move || {
            AFTER_INTENT.with(|hook| *hook.borrow_mut() = Some(child_barrier));
            let contract = TaskContract {
                scopes: vec![Scope::Read],
                tool: "read".into(),
                action: "read".into(),
                resource: "mock/item".into(),
                denied_resources: vec![],
                data_class: DataClass::Public,
                permitted_text: String::new(),
                expires_at: SystemTime::now() + Duration::from_secs(300),
            };
            let mut broker = Broker::with_approval(
                contract,
                SqliteStore::open(&child_path).unwrap(),
                "g".into(),
                "task".into(),
                1,
            )
            .with_diagnostic_grant();
            broker.call(&child_request)
        });
        barrier.wait();
        let mut store = SqliteStore::open(&path).unwrap();
        let revoked = store.revoke_diagnostic_grant("g", "task", 1, &AtomicBool::new(false));
        barrier.wait();
        assert!(revoked.is_ok());
        assert!(worker.join().unwrap().is_ok());
        drop(store);
        let contract = TaskContract {
            scopes: vec![Scope::Read],
            tool: "read".into(),
            action: "read".into(),
            resource: "mock/item".into(),
            denied_resources: vec![],
            data_class: DataClass::Public,
            permitted_text: String::new(),
            expires_at: SystemTime::now() + Duration::from_secs(300),
        };
        let mut broker = Broker::with_approval(
            contract,
            SqliteStore::open(&path).unwrap(),
            "g".into(),
            "task".into(),
            1,
        )
        .with_diagnostic_grant();
        assert_eq!(broker.call(&request), Err(BrokerError::Denied));
        drop(broker);
        let db = rusqlite::Connection::open(path.join("jarvis.sqlite3")).unwrap();
        let state: (i64,i64,i64,i64) = db.query_row("SELECT (SELECT remaining FROM diagnostic_grants WHERE id='g'),(SELECT used FROM tool_budget),(SELECT count(*) FROM tool_executions WHERE pending=0),(SELECT count(*) FROM events WHERE event LIKE '%diagnostic_grant_revoked%')", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?))).unwrap();
        assert_eq!(state, (0, 1, 1, 1));
        drop(db);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn cancellation_or_expiry_after_intent_quarantines_without_dispatch() {
        for cancel in [true, false] {
            let path = std::env::temp_dir().join(format!(
                "jarvis-queue-intent-{}-{cancel}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            let mut store = SqliteStore::create(&path).unwrap();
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
            store.initialize_tool_budget(2).unwrap();
            store.enqueue_task("task", "mock/item").unwrap();
            store
                .issue_tool_approval(
                    "one",
                    "task",
                    1,
                    &request(),
                    SystemTime::now() + Duration::from_secs(600),
                )
                .unwrap();
            let claim = store.claim_task_identity("task").unwrap().unwrap();
            drop(store);
            let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
            let worker_barrier = barrier.clone();
            let worker_path = path.clone();
            let worker = std::thread::spawn(move || {
                AFTER_INTENT.with(|hook| *hook.borrow_mut() = Some(worker_barrier));
                let store = SqliteStore::open(&worker_path).unwrap();
                let mut broker =
                    Broker::with_approval(contract(), store, "one".into(), "task".into(), 1)
                        .with_claim(claim);
                let result = broker.call(&request());
                (result, broker.executions())
            });
            barrier.wait();
            if cancel {
                SqliteStore::open(&path)
                    .unwrap()
                    .queue_cancel("task", 1)
                    .unwrap();
            } else {
                let db = rusqlite::Connection::open(path.join("jarvis.sqlite3")).unwrap();
                db.execute("UPDATE task_queue SET deadline=1 WHERE task_id='task'", [])
                    .unwrap();
            }
            barrier.wait();
            assert_eq!(
                worker.join().unwrap(),
                (Err(BrokerError::ReconciliationRequired), 0)
            );
            let db = rusqlite::Connection::open(path.join("jarvis.sqlite3")).unwrap();
            let state: (i64, i64, i64, i64) = db.query_row("SELECT (SELECT count(*) FROM mock_state), (SELECT pending FROM tool_executions WHERE approval_id='one'), (SELECT consumed FROM tool_approvals WHERE id='one'), (SELECT count(*) FROM task_resource_locks WHERE task_id='task')", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap();
            assert_eq!(state, (0, 1, 1, 1));
            drop(db);
            let mut store = SqliteStore::open(&path).unwrap();
            assert!(!store.recover_task("task").unwrap());
            assert!(store
                .close_recovered_task("task", crate::storage::RecoveryOutcome::Failed, "checked")
                .is_err());
            drop(store);
            std::fs::remove_dir_all(path).unwrap();
        }
    }

    pub(super) fn pause_after_write(cancelled: &std::sync::atomic::AtomicBool) {
        if std::env::var_os("JARVIS_CRASH_CHILD").is_some()
            || std::env::var_os("JARVIS_CANCEL_CHILD").is_some()
        {
            std::io::stderr().write_all(b"!").unwrap();
            std::io::stderr().flush().unwrap();
            let mut byte = [0];
            std::io::stdin().read_exact(&mut byte).unwrap();
            if std::env::var_os("JARVIS_CANCEL_CHILD").is_some() {
                cancelled.store(true, std::sync::atomic::Ordering::SeqCst);
            }
        }
    }

    fn request() -> ToolRequest {
        serde_json::from_value(serde_json::json!({
            "tool": "write", "action": "write", "resource": "mock/item",
            "data_class": "public", "arguments": {"text": "written"}
        }))
        .unwrap()
    }

    fn contract() -> TaskContract {
        TaskContract {
            scopes: vec![Scope::Write],
            tool: "write".into(),
            action: "write".into(),
            resource: "mock/item".into(),
            denied_resources: vec![],
            data_class: DataClass::Public,
            permitted_text: "written".into(),
            expires_at: SystemTime::now() + Duration::from_secs(600),
        }
    }

    #[test]
    fn cancellation_after_write_records_outcome_and_prevents_replay() {
        use std::sync::atomic::AtomicBool;
        if let Some(path) = std::env::var_os("JARVIS_CANCEL_CHILD") {
            let store = SqliteStore::open(std::path::Path::new(&path)).unwrap();
            let mut broker =
                Broker::with_approval(contract(), store, "one".into(), "task".into(), 1);
            let cancelled = AtomicBool::new(false);
            assert_eq!(
                broker.call_cancellable(&request(), &cancelled),
                Ok("written".into())
            );
            assert!(cancelled.load(std::sync::atomic::Ordering::SeqCst));
            return;
        }
        let path = std::env::temp_dir().join(format!("jarvis-cancel-write-{}", std::process::id()));
        let mut store = SqliteStore::create(&path).unwrap();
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
        store.initialize_tool_budget(2).unwrap();
        store
            .issue_tool_approval(
                "one",
                "task",
                1,
                &request(),
                SystemTime::now() + Duration::from_secs(600),
            )
            .unwrap();
        drop(store);
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tool_policy::tests::cancellation_after_write_records_outcome_and_prevents_replay",
                "--nocapture",
            ])
            .env("JARVIS_CANCEL_CHILD", &path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let mut poll = libc::pollfd {
            fd: stderr.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        if unsafe { libc::poll(&mut poll, 1, 30_000) } != 1 {
            let _ = child.kill();
            let _ = child.wait();
            panic!("child did not reach post-write boundary");
        }
        let mut marker = [0];
        stderr.read_exact(&mut marker).unwrap();
        assert_eq!(&marker, b"!");
        child.stdin.take().unwrap().write_all(b"!").unwrap();
        assert!(child.wait().unwrap().success());
        let db = rusqlite::Connection::open(path.join("jarvis.sqlite3")).unwrap();
        let state: (String, i64, i64, i64, i64) = db.query_row("SELECT (SELECT value FROM mock_state WHERE resource = 'mock/item'), (SELECT consumed FROM tool_approvals WHERE id = 'one'), (SELECT used FROM tool_budget), (SELECT pending FROM tool_executions WHERE approval_id = 'one'), (SELECT count(*) FROM events WHERE event LIKE '%tool_execution_outcome%')", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap();
        assert_eq!(state, ("written".into(), 1, 1, 0, 1));
        let store = SqliteStore::open(&path).unwrap();
        let mut broker = Broker::with_approval(contract(), store, "one".into(), "task".into(), 1);
        assert_eq!(broker.call(&request()), Err(BrokerError::Denied));
        assert_eq!(broker.executions(), 0);
        drop(broker);
        drop(db);
        std::fs::remove_dir_all(path).unwrap();
    }

    #[test]
    fn killed_after_write_requires_owner_reconciliation() {
        let path = std::env::temp_dir().join(format!("jarvis-killed-write-{}", std::process::id()));
        if let Some(child_path) = std::env::var_os("JARVIS_CRASH_CHILD") {
            let mut store = SqliteStore::open(std::path::Path::new(&child_path)).unwrap();
            let claim = store.claim_task_identity("task").unwrap().unwrap();
            let mut broker =
                Broker::with_approval(contract(), store, "one".into(), "task".into(), 1)
                    .with_claim(claim);
            let _ = broker.call(&request());
            panic!("child was not killed at the post-write boundary");
        }
        let mut store = SqliteStore::create(&path).unwrap();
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
        store.initialize_tool_budget(2).unwrap();
        store.set_task_capacity(3).unwrap();
        for (id, resource) in [("retry", "mock/retry"), ("close", "mock/close")] {
            store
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
            store.enqueue_task(id, resource).unwrap();
            assert!(store.claim_task(id).unwrap());
        }
        store.enqueue_task("task", "mock/item").unwrap();
        assert!(store.claim_task("task").unwrap());
        store
            .create_task(
                &Task {
                    id: "other".into(),
                    version: 1,
                    title: "other".into(),
                },
                "created",
                &[],
            )
            .unwrap();
        store.enqueue_task("other", "mock/item").unwrap();
        assert!(!store.claim_task("other").unwrap());
        assert!(store.recover_task("task").unwrap());
        for id in ["one", "two"] {
            store
                .issue_tool_approval(
                    id,
                    "task",
                    1,
                    &request(),
                    SystemTime::now() + Duration::from_secs(600),
                )
                .unwrap();
        }
        drop(store);
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "tool_policy::tests::killed_after_write_requires_owner_reconciliation",
                "--nocapture",
            ])
            .env("JARVIS_CRASH_CHILD", &path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut stderr = child.stderr.take().unwrap();
        let mut poll = libc::pollfd {
            fd: stderr.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut poll, 1, 30_000) };
        if ready != 1 {
            let _ = child.kill();
            let _ = child.wait();
            panic!("child did not reach post-write boundary: {ready}");
        }
        let mut signal = [0];
        stderr.read_exact(&mut signal).unwrap();
        assert_eq!(&signal, b"!");
        child.kill().unwrap();
        assert!(!child.wait().unwrap().success());

        let db = rusqlite::Connection::open(path.join("jarvis.sqlite3")).unwrap();
        let snapshot = || -> (String, i64, i64, i64, i64, i64) {
            db.query_row("SELECT (SELECT value FROM mock_state WHERE resource = 'mock/item'), (SELECT consumed FROM tool_approvals WHERE id = 'one'), (SELECT consumed FROM tool_approvals WHERE id = 'two'), (SELECT used FROM tool_budget), (SELECT pending FROM tool_executions WHERE approval_id = 'one'), (SELECT count(*) FROM events WHERE event LIKE '%tool_execution_outcome%')", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))).unwrap()
        };
        assert_eq!(snapshot(), ("written".into(), 1, 0, 1, 1, 0));
        let store = SqliteStore::open(&path).unwrap();
        let mut broker = Broker::with_approval(contract(), store, "two".into(), "task".into(), 1);
        assert_eq!(
            broker.call(&request()),
            Err(BrokerError::ReconciliationRequired)
        );
        assert_eq!(broker.executions(), 0);
        drop(broker);
        assert_eq!(snapshot(), ("written".into(), 1, 0, 1, 1, 0));
        let mut store = SqliteStore::open(&path).unwrap();
        assert!(!store.recover_task("task").unwrap());
        assert!(!store.claim_task("other").unwrap());
        let original: String = db
            .query_row(
                "SELECT request FROM tool_approvals WHERE id='one'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        db.execute("UPDATE tool_approvals SET request='{}' WHERE id='one'", [])
            .unwrap();
        assert!(!store.recover_task("retry").unwrap());
        assert!(store
            .close_recovered_task("close", crate::storage::RecoveryOutcome::Failed, "checked")
            .is_err());
        db.execute(
            "UPDATE tool_approvals SET request=?1, task_id='legacy' WHERE id='one'",
            [&original],
        )
        .unwrap();
        assert!(!store.recover_task("retry").unwrap());
        assert!(store
            .close_recovered_task("close", crate::storage::RecoveryOutcome::Failed, "checked")
            .is_err());
        db.execute(
            "UPDATE tool_approvals SET task_id='task' WHERE id='one'",
            [],
        )
        .unwrap();
        assert!(store.recover_task("retry").unwrap());
        store
            .close_recovered_task("close", crate::storage::RecoveryOutcome::Failed, "checked")
            .unwrap();
        assert!(store
            .close_recovered_task(
                "task",
                crate::storage::RecoveryOutcome::Succeeded,
                "observed write"
            )
            .is_err());
        let holder: String = db
            .query_row(
                "SELECT task_id FROM task_resource_locks WHERE resource='mock/item'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(holder, "task");
        store
            .reconcile_tool_execution("one", ReconciliationOutcome::Succeeded)
            .unwrap();
        assert!(!store.recover_task("task").unwrap());
        assert!(store
            .close_recovered_task("task", crate::storage::RecoveryOutcome::Unknown, "")
            .is_err());
        store
            .close_recovered_task(
                "task",
                crate::storage::RecoveryOutcome::Succeeded,
                "observed write",
            )
            .unwrap();
        assert!(store.enqueue_task("task", "mock/item").is_err());
        assert!(store
            .reconcile_tool_execution("one", ReconciliationOutcome::Succeeded)
            .is_err());
        drop(store);
        assert_eq!(snapshot(), ("written".into(), 1, 0, 1, 0, 0));
        let events: i64 = db.query_row("SELECT count(*) FROM events WHERE task_id = 'task' AND revision = 1 AND CASE WHEN json_valid(event) THEN json_extract(event, '$.type') = 'tool_execution_reconciliation' AND json_extract(event, '$.approval_id') = 'one' AND json_extract(event, '$.outcome') = 'succeeded' ELSE 0 END", [], |r| r.get(0)).unwrap();
        assert_eq!(events, 1);
        let store = SqliteStore::open(&path).unwrap();
        let mut broker = Broker::with_approval(contract(), store, "one".into(), "task".into(), 1);
        assert_eq!(broker.call(&request()), Err(BrokerError::Denied));
        assert_eq!(broker.executions(), 0);
        drop(broker);
        assert_eq!(snapshot(), ("written".into(), 1, 0, 1, 0, 0));
        let mut store = SqliteStore::open(&path).unwrap();
        assert!(store.claim_task("other").unwrap());
        drop(store);
        drop(db);
        std::fs::remove_dir_all(path).unwrap();
    }
}
