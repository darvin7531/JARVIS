//! Only explicitly submitted public turns. No implicit context or executable responses.
mod batch;
mod stream;
#[cfg(test)]
mod tests;
mod tools;
mod transport;

use jarvis::inference::{route, Capability, DataClass, ModelProfile, Tier};
use jarvis::secret_store::{CredentialRef, Secret, SecretStore};
use jarvis::storage::SqliteStore;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

const INVALID: &str = "invalid_provider";
const FAILED: &str = "provider_failed";
const BUDGET: &str = "budget_exhausted";
const FILE: &str = "provider.json";
type Result<T> = std::result::Result<T, &'static str>;

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Settings {
    kind: String,
    base_url: String,
    models: Models,
    limit: u64,
    max_output: u32,
    allow_public: bool,
    #[serde(default)]
    direct_send: bool,
    #[serde(default)]
    gentle: bool,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Models {
    t1: String,
    t2: String,
    t3: String,
}

#[derive(Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Saved {
    settings: Settings,
    reference: Option<String>,
}

pub(super) fn local_only(root: &Path) -> bool {
    !matches!(root.join("local-only").symlink_metadata(), Err(e) if e.kind() == ErrorKind::NotFound)
        || crate::world::owner_file(&root.join("panel-public")).is_err()
}

impl Settings {
    fn validate(&self) -> Result<()> {
        transport::endpoint(&self.kind, &self.base_url)?;
        let models = &self.models;
        if (self.direct_send && (!self.allow_public || self.kind == "local"))
            || !(1..=9_007_199_254_740_991).contains(&self.limit)
            || !(1..=32768).contains(&self.max_output)
            || [&models.t1, &models.t2, &models.t3]
                .iter()
                .any(|name| !valid_model(name))
        {
            return Err(INVALID);
        }
        Ok(())
    }

    fn binding(&self) -> String {
        format!("panel-v1\n{}\n{}\n", self.kind, self.base_url)
    }

    fn key<'a>(&self, secret: &'a Secret) -> Result<&'a [u8]> {
        let key = secret
            .expose()
            .strip_prefix(self.binding().as_bytes())
            .ok_or(INVALID)?;
        check_key(key)?;
        Ok(key)
    }

    fn blocked(&self, root: &Path) -> bool {
        self.kind != "local" && local_only(root)
    }
}

fn valid_model(name: &str) -> bool {
    (1..=160).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/' | b':'))
}

fn catalog(root: &Path, secrets: &Path, data: &Value) -> Result<Value> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct Query {
        kind: String,
        base_url: String,
        key: Option<String>,
    }
    let Query {
        kind,
        base_url,
        key,
    } = serde_json::from_value(data.clone()).map_err(|_| INVALID)?;
    if kind != "local" && local_only(root) {
        return Err("local_only");
    }
    let pin = transport::prepare(&kind, &base_url)?;
    let secret;
    let credential = match (kind.as_str(), key.as_deref()) {
        ("local", None) => None,
        ("local", _) => return Err(INVALID),
        (_, Some(k)) => {
            check_key(k.as_bytes())?;
            Some(k.as_bytes())
        }
        (_, None) => {
            let saved = load(root)?.ok_or(INVALID)?;
            if saved.settings.kind != kind || saved.settings.base_url != base_url {
                return Err(INVALID);
            }
            secret = saved.secret(secrets)?.ok_or(INVALID)?;
            Some(saved.settings.key(&secret)?)
        }
    };
    if kind != "local" && local_only(root) {
        return Err("local_only");
    }
    transport::catalog(&kind, &base_url, pin.as_deref(), credential)
}

fn check_key(key: &[u8]) -> Result<()> {
    if !(1..=1024).contains(&key.len())
        || !key.iter().all(|&b| {
            b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'+' | b'/' | b'=')
        })
    {
        return Err(INVALID);
    }
    Ok(())
}

impl Saved {
    fn secret(&self, secrets: &Path) -> Result<Option<Secret>> {
        if self.settings.kind == "local" {
            return self.reference.is_none().then_some(None).ok_or(INVALID);
        }
        let name = self.reference.as_deref().ok_or(INVALID)?;
        if !name.starts_with("panel-") {
            return Err(INVALID);
        }
        let reference = CredentialRef::parse(name).map_err(|_| INVALID)?;
        let secret = SecretStore::open(secrets)
            .and_then(|store| store.read(&reference))
            .map_err(|_| INVALID)?;
        self.settings.key(&secret)?;
        Ok(Some(secret))
    }

    fn view(&self, root: &Path, secrets: &Path) -> Result<Value> {
        let mut value = serde_json::to_value(&self.settings).map_err(|_| INVALID)?;
        value["configured"] = true.into();
        value["blocked"] = self.settings.blocked(root).into();
        value["has_key"] = self.secret(secrets).is_ok_and(|s| s.is_some()).into();
        Ok(value)
    }
}

// The saved limit only seeds a new workspace. The ledger rechecks it atomically at admission.
fn core_limit(root: &Path) -> Result<Option<u64>> {
    SqliteStore::inspect(root)
        .and_then(|db| db.panel_limit())
        .map_err(|_| "storage_failed")
}

fn load(root: &Path) -> Result<Option<Saved>> {
    let path = root.join(FILE);
    if matches!(path.symlink_metadata(), Err(e) if e.kind() == ErrorKind::NotFound) {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    crate::world::owner_file(&path)
        .map_err(|_| INVALID)?
        .take(8193)
        .read_to_end(&mut bytes)
        .map_err(|_| INVALID)?;
    if bytes.len() > 8192 {
        return Err(INVALID);
    }
    let saved: Saved = serde_json::from_slice(&bytes).map_err(|_| INVALID)?;
    saved.settings.validate()?;
    Ok(Some(saved))
}

fn save(root: &Path, secrets: &Path, data: &Value) -> Result<Value> {
    let mut fields = data.as_object().ok_or(INVALID)?.clone();
    let key = fields.remove("key");
    let key = match &key {
        None => None,
        Some(Value::String(s)) if s.is_empty() => None,
        Some(Value::String(s)) => Some(s.as_bytes()),
        _ => return Err(INVALID),
    };
    if !data["models"].is_object() {
        return Err(INVALID);
    }
    let mut settings: Settings = serde_json::from_value(fields.into()).map_err(|_| INVALID)?;
    if let Some(limit) = core_limit(root)? {
        // A zero Core cap disables inference but does not invalidate the provider file.
        settings.limit = limit.max(1);
    }
    settings.validate()?;
    let dir = File::open(root).map_err(|_| INVALID)?;
    dir.try_lock().map_err(|_| "provider_busy")?;
    let old = load(root)?;
    let reference = match (settings.kind.as_str(), key) {
        ("local", None) => None,
        ("local", Some(_)) => return Err(INVALID),
        (_, None) => {
            let old = old.ok_or(INVALID)?;
            if old.settings.binding() != settings.binding() {
                return Err(INVALID);
            }
            old.reference
        }
        (_, Some(key)) => {
            check_key(key)?;
            let mut random = [0; 16];
            File::open("/dev/urandom")
                .and_then(|mut file| file.read_exact(&mut random))
                .map_err(|_| INVALID)?;
            let name = format!("panel-{:032x}", u128::from_le_bytes(random));
            let reference = CredentialRef::parse(&name).map_err(|_| INVALID)?;
            let mut value = settings.binding().into_bytes();
            value.extend_from_slice(key);
            SecretStore::open(secrets)
                .map_err(|_| INVALID)?
                .provision(&reference, &value)
                .map_err(|_| "secret_store_failed")?;
            Some(name)
        }
    };
    let saved = Saved {
        settings,
        reference,
    };
    saved.secret(secrets)?;
    let tmp = root.join(format!(".provider-{}.tmp", std::process::id()));
    let mut file = File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|_| INVALID)?;
    let result = file
        .write_all(&serde_json::to_vec(&saved).map_err(|_| INVALID)?)
        .and_then(|_| file.sync_all())
        .and_then(|_| fs::rename(&tmp, root.join(FILE)));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
        return Err(INVALID);
    }
    dir.sync_all().map_err(|_| INVALID)?;
    provider_view(root, secrets)
}

struct Turn<'a> {
    model: String,
    body: String,
    names: Vec<&'a str>,
    input: u64,
    max_output: u64,
}

fn history_messages(history: &Value) -> Result<Vec<Value>> {
    let pairs = history.as_array().ok_or("invalid_prompt")?;
    if !(1..=16).contains(&pairs.len()) {
        return Err("invalid_prompt");
    }
    let mut messages = Vec::with_capacity(2 * pairs.len() + 1);
    let mut bytes = 0;
    for pair in pairs {
        if pair.as_object().ok_or("invalid_prompt")?.len() != 2 {
            return Err("invalid_prompt");
        }
        for (field, role) in [("text", "user"), ("reply", "assistant")] {
            let content = pair[field].as_str().ok_or("invalid_prompt")?;
            bytes += content.len();
            if bytes > 32768 || content.trim().is_empty() {
                return Err("invalid_prompt");
            }
            messages.push(json!({"role":role,"content":content}));
        }
    }
    Ok(messages)
}

fn prepare<'a>(c: &Settings, data: &'a Value, batch: bool) -> Result<Turn<'a>> {
    let history = data.get("history");
    if history.is_some() && (batch || c.kind != "local") {
        return Err("invalid_prompt");
    }
    let observations = data.get("observations");
    let tools = data.get("tools");
    if observations.is_some() && (!batch || tools.is_none() || data["class"] != "public") {
        return Err("invalid_prompt");
    }
    if !c.allow_public || data["class"] != "public" {
        return Err("public_required");
    }
    let text = data["text"].as_str().ok_or("invalid_prompt")?;
    let fields = data.as_object().ok_or(INVALID)?;
    let required = 4 + usize::from(batch);
    let optional = usize::from(tools.is_some())
        + usize::from(observations.is_some())
        + usize::from(history.is_some());
    if fields.len() != required + optional || text.trim().is_empty() || text.len() > 32768 {
        return Err("invalid_prompt");
    }
    let max_output = if batch {
        data["max_output"]
            .as_u64()
            .filter(|n| (1..=u64::from(c.max_output)).contains(n))
            .ok_or("invalid_prompt")?
    } else {
        u64::from(c.max_output)
    };
    let tier = match data["tier"].as_str() {
        Some("t1") => Tier::T1,
        Some("t2") => Tier::T2,
        Some("t3") => Tier::T3,
        _ => return Err(INVALID),
    };
    let capability = if tools.is_some() {
        Capability::Tools
    } else {
        Capability::Text
    };
    let models = [
        (Tier::T1, c.models.t1.as_str()),
        (Tier::T2, c.models.t2.as_str()),
        (Tier::T3, c.models.t3.as_str()),
    ]
    .map(|(tier, name)| ModelProfile {
        name,
        tier,
        capabilities: std::slice::from_ref(&capability),
        allowed_data: &[DataClass::Public],
    });
    let model = route(&models, tier, None, capability, DataClass::Public)
        .map_err(|_| INVALID)?
        .name;
    let destination = json!({"kind":c.kind,"base_url":c.base_url,"model":model});
    if data["destination"] != destination {
        return Err("provider_changed");
    }
    let mut messages = history
        .map(history_messages)
        .transpose()?
        .unwrap_or_default();
    messages.push(json!({"role":"user","content":text}));
    let mut body = json!({"model":model,"stream":true});
    body["messages"] = messages.into();
    let anthropic = c.kind == "anthropic";
    let names = match tools {
        Some(list) => tools::attach(&mut body, list, anthropic)?,
        None => Vec::new(),
    };
    if let Some(items) = observations {
        tools::replay(&mut body, items, &names, anthropic)?;
    }
    if c.kind == "openai" && c.base_url == "https://api.openai.com/v1" {
        body["max_completion_tokens"] = max_output.into();
        body["store"] = false.into();
    } else {
        body["max_tokens"] = max_output.into();
    }
    if !anthropic {
        body["stream_options"] = json!({"include_usage":true});
    }
    let body = body.to_string();
    let input = body.len() as u64 + 256;
    if input + max_output > c.limit {
        return Err(BUDGET);
    }
    Ok(Turn {
        model: model.to_owned(),
        body,
        names,
        input,
        max_output,
    })
}

fn provider_view(root: &Path, secrets: &Path) -> Result<Value> {
    let mut view = match load(root)? {
        Some(saved) => saved.view(root, secrets)?,
        None => json!({
            "kind":"openai","base_url":"https://api.openai.com/v1",
            "models":{"t1":"gpt-4.1-nano","t2":"gpt-4.1-mini","t3":"gpt-4.1"},
            "limit":100000,"max_output":1024,"allow_public":false,"direct_send":false,"gentle":false,
            "configured":false,"has_key":false,"blocked":local_only(root)
        }),
    };
    let limit = core_limit(root)?;
    view["limit_locked"] = limit.is_some().into();
    if let Some(limit) = limit {
        view["limit"] = limit.into();
    }
    Ok(view)
}

pub(super) fn handle(root: &Path, secrets: &Path, op: &str, data: &Value) -> Result<Value> {
    match op {
        "provider" => provider_view(root, secrets),
        "provider_models" => catalog(root, secrets, data),
        "save_provider" => save(root, secrets, data),
        "chat" | "panel.batch" => batch::run(root, secrets, data, op == "panel.batch"),
        _ => Err(INVALID),
    }
}
