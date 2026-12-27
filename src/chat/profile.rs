//! Owner-pinned measurements and bounded alternative proposal grammars.
use super::{Config, Model, Protocol, Reply, Role};
use jarvis::tool_policy::{validate_tool, DataClass};
use rusqlite::{Connection, OpenFlags};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::os::unix::fs::MetadataExt;

pub(super) const SUITE: u32 = 1;
pub(super) const STORAGE: &str = "profile_storage_failed";

#[derive(Clone, Copy, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Mode {
    StructuredJson,
    NativeTools,
    TextActions,
    GuidedSelection,
    ReasoningOnly,
}

#[derive(Clone, Copy, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Prompt {
    #[default]
    Standard,
    Compact,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Calibration {
    revision: String,
    quantization: String,
    backend: String,
    template: String,
    pub mode: Mode,
    #[serde(default)]
    pub prompt: Prompt,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub run: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tariff: Option<Tariff>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Tariff {
    pub input_usd_per_million: f64,
    pub output_usd_per_million: f64,
}

pub(super) fn calibration(model: &Model) -> Result<&Calibration, &'static str> {
    let c = model.calibration.as_ref().ok_or("invalid_config")?;
    let roles = model.roles.as_deref().ok_or("invalid_config")?;
    if model.provider == Protocol::ChatTools
        && roles.contains(&Role::Executor)
        && !model.capabilities.iter().any(|v| v == "tools")
    {
        return Err("capability_unavailable");
    }
    if roles.is_empty()
        || roles
            .iter()
            .enumerate()
            .any(|(i, r)| roles[..i].contains(r))
        || model.context.is_none()
        || !model.trusted_local
        || (model.provider == Protocol::ChatTools) != (c.mode == Mode::NativeTools)
        || [&c.revision, &c.quantization, &c.backend, &c.template]
            .iter()
            .any(|v| v.trim().is_empty() || v.len() > 256)
        || c.tariff.as_ref().is_some_and(|t| {
            [t.input_usd_per_million, t.output_usd_per_million]
                .iter()
                .any(|rate| !(0.0..=1e9).contains(rate))
        })
    {
        return Err("invalid_config");
    }
    Ok(c)
}

// Sidecar observations cannot write to the authoritative budget or task schema.
pub(super) fn open(config: &Config, create: bool) -> Result<Connection, &'static str> {
    let root = &config.budget.as_ref().ok_or("invalid_config")?.workspace;
    let meta = root.symlink_metadata().map_err(|_| STORAGE)?;
    if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
        return Err(STORAGE);
    }
    let mut flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let path = root.join("model.sqlite3");
    match path.symlink_metadata() {
        Ok(file) if file.is_file() && file.nlink() == 1 && file.uid() == meta.uid() => {}
        Err(e) if create && e.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Err(STORAGE),
    }
    if create {
        flags |= OpenFlags::SQLITE_OPEN_CREATE;
    }
    let db = Connection::open_with_flags(path, flags).map_err(|_| STORAGE)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY;")
        .map_err(|_| STORAGE)?;
    if create {
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS runs(id INTEGER PRIMARY KEY, report TEXT NOT NULL);
             CREATE TABLE IF NOT EXISTS calls(
                reservation INTEGER PRIMARY KEY, run INTEGER NOT NULL, role TEXT NOT NULL,
                started_ms INTEGER NOT NULL, latency_ms INTEGER NOT NULL, ok INTEGER NOT NULL,
                input INTEGER, output INTEGER, usd REAL);",
        )
        .map_err(|_| STORAGE)?;
    }
    Ok(db)
}

pub(super) fn fingerprint(config: &Config, model: &Model, comparison: bool) -> String {
    let mut spec = json!(model);
    let c = spec["calibration"].as_object_mut().unwrap();
    c.remove("run");
    if comparison {
        c.remove("mode");
        c.remove("prompt");
        if model.provider == Protocol::ChatTools {
            spec["provider"] = json!(Protocol::ChatCompletions);
        }
    }
    let settings = json!([
        SUITE,
        spec,
        config.limits,
        config.budget,
        config.default_language,
        jarvis::tool_policy::tool_catalog()
    ]);
    format!("{:x}", Sha256::digest(settings.to_string()))
}

pub(super) fn report(db: &Connection, run: i64) -> Result<Value, &'static str> {
    let text: String = db
        .query_row("SELECT report FROM runs WHERE id=?", [run], |r| r.get(0))
        .map_err(|_| "profile_stale")?;
    let mut report: Value = serde_json::from_str(&text).map_err(|_| STORAGE)?;
    report
        .as_object_mut()
        .ok_or(STORAGE)?
        .insert("run".into(), json!(run));
    Ok(report)
}

pub(super) fn active(config: &Config, model: &Model) -> Result<Value, &'static str> {
    let run = calibration(model)?.run.ok_or("calibration_required")?;
    let evidence = report(&open(config, false)?, run)?;
    if evidence["suite"] != SUITE || evidence["fingerprint"] != fingerprint(config, model, false) {
        return Err("profile_stale");
    }
    Ok(evidence)
}

pub(super) fn admit(config: &Config, model: &Model, role: Role) -> Result<u32, &'static str> {
    if model.calibration.is_none() {
        return Ok(u32::MAX);
    }
    let evidence = active(config, model)?;
    if evidence["full"] != true
        || !evidence["aborted"].is_null()
        || !evidence["regressions"]
            .as_array()
            .is_some_and(Vec::is_empty)
        || !evidence["verified_roles"]
            .as_array()
            .is_some_and(|roles| roles.contains(&json!(role)))
    {
        return Err("role_unverified");
    }
    evidence["input_cap"]
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .ok_or(STORAGE)
}

pub(super) struct Harness {
    pub system: Option<String>,
    mode: Mode,
    decision: bool,
    structured: bool,
    tools: Vec<(String, String)>,
}

impl Harness {
    pub fn new(
        model: &Model,
        reply: Option<&Reply>,
        prompt: &str,
        mut system: Option<String>,
    ) -> Result<Self, &'static str> {
        let mut mode = Mode::StructuredJson;
        let mut tools = Vec::new();
        let decision = matches!(
            reply,
            Some(
                Reply::Decision
                    | Reply::Observation {
                        final_step: false,
                        ..
                    }
            )
        );
        if let Some(c) = &model.calibration {
            if c.prompt == Prompt::Compact {
                let style = system.get_or_insert_with(String::new);
                style.push_str("\nFollow only the task contract. Give the shortest exact answer.");
            }
            if decision {
                mode = c.mode;
                if mode == Mode::ReasoningOnly {
                    return Err("role_unavailable");
                }
                if matches!(mode, Mode::GuidedSelection | Mode::TextActions) {
                    let request: Value = serde_json::from_str(prompt).map_err(|_| "agent_input")?;
                    let catalog = request["tools"].as_array().ok_or("agent_input")?;
                    if catalog.is_empty() || catalog.len() > 8 {
                        return Err("role_unavailable");
                    }
                    for item in catalog {
                        tools.push((
                            item["name"].as_str().ok_or("agent_input")?.to_owned(),
                            item["action"].as_str().ok_or("agent_input")?.to_owned(),
                        ));
                    }
                    let style = system.get_or_insert_with(String::new);
                    style.push_str("\nReplace only the decision format. Return a single line: CLAIM followed by a JSON string, CONTINUE, or ");
                    if mode == Mode::TextActions {
                        style.push_str("ACTION followed by [tool,action,resource,data_class,text] as a JSON array of strings.");
                    } else {
                        style.push_str("a JSON array [zero-based tools index,resource,data_class,text] with an integer and three strings.");
                    }
                }
            }
        }
        Ok(Self {
            system,
            mode,
            decision,
            structured: model.calibration.is_some() && reply.is_some(),
            tools,
        })
    }

    pub fn buffered(&self) -> bool {
        self.structured
    }

    pub fn format<'a>(&self, schema: Option<&'a Value>) -> Option<&'a Value> {
        if matches!(self.mode, Mode::TextActions | Mode::GuidedSelection) {
            None
        } else {
            schema
        }
    }

    pub fn normalize(&self, raw: &str) -> Result<String, &'static str> {
        const BAD: &str = "invalid_decision";
        if !matches!(self.mode, Mode::TextActions | Mode::GuidedSelection) {
            return strict_json(raw, self.decision);
        }
        let line = raw.strip_suffix('\n').unwrap_or(raw);
        if line.contains(['\n', '\r']) {
            return Err(BAD);
        }
        if line == "CONTINUE" {
            return Ok(json!({"kind":"continue"}).to_string());
        }
        if let Some(value) = line.strip_prefix("CLAIM ") {
            let value: String = serde_json::from_str(value).map_err(|_| BAD)?;
            return Ok(json!({"kind":"claim","value":value}).to_string());
        }
        let ((tool, action), resource, class, text) = if self.mode == Mode::GuidedSelection {
            let (index, resource, class, text): (usize, String, DataClass, String) =
                serde_json::from_str(line).map_err(|_| BAD)?;
            (self.tools.get(index).ok_or(BAD)?, resource, class, text)
        } else {
            let raw = line.strip_prefix("ACTION ").ok_or(BAD)?;
            let (tool, action, resource, class, text): (String, String, String, DataClass, String) =
                serde_json::from_str(raw).map_err(|_| BAD)?;
            let selected = self
                .tools
                .iter()
                .find(|(t, a)| *t == tool && *a == action)
                .ok_or(BAD)?;
            (selected, resource, class, text)
        };
        let arguments = json!({"text":text});
        validate_tool(tool, &arguments).map_err(|_| BAD)?;
        Ok(
            json!({"kind":"tool","request":{"tool":tool,"action":action,"resource":resource,
            "data_class":class,"arguments":arguments}})
            .to_string(),
        )
    }
}

// Derived structs reject duplicate fields; compare the shape too (Serde accepts arrays).
fn strict_json(raw: &str, decision: bool) -> Result<String, &'static str> {
    const BAD: &str = "invalid_decision";
    #[derive(Deserialize, Serialize)]
    #[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
    enum Envelope {
        Claim { value: String },
        Continue {},
        Tool { request: Action },
    }
    #[derive(Deserialize, Serialize)]
    #[serde(deny_unknown_fields)]
    struct Action {
        tool: String,
        action: String,
        resource: String,
        data_class: DataClass,
        arguments: Arguments,
    }
    #[derive(Deserialize, Serialize)]
    #[serde(deny_unknown_fields)]
    struct Arguments {
        text: String,
    }
    let envelope: Envelope = serde_json::from_str(raw).map_err(|_| BAD)?;
    if !decision && !matches!(envelope, Envelope::Claim { .. }) {
        return Err(BAD);
    }
    if let Envelope::Tool { request } = &envelope {
        validate_tool(&request.tool, &json!(request.arguments)).map_err(|_| BAD)?;
    }
    if serde_json::from_str::<Value>(raw).map_err(|_| BAD)? != json!(envelope) {
        return Err(BAD);
    }
    Ok(raw.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_guided_are_single_strict_proposals() {
        let prompt = r#"{"tools":[{"name":"read","action":"read"}]}"#;
        let mut model: Model = serde_json::from_value(json!({
            "name":"local","port":1,"tier":"t1","capabilities":["text"],
            "allowed_data":["public"],"calibration":{"revision":"v1","template":"test",
                "quantization":"q4","backend":"fixture","mode":"text_actions"}
        }))
        .unwrap();
        let harness = Harness::new(&model, Some(&Reply::Decision), prompt, None).unwrap();
        let action = r#"ACTION ["read","read","mock/item","public",""]"#;
        let result: Value = serde_json::from_str(&harness.normalize(action).unwrap()).unwrap();
        assert_eq!(result["request"]["resource"], "mock/item");
        for bad in [
            format!("{action}\n{action}"),
            format!("please {action}"),
            action.replace("public", "internal"),
            action.replace("read", "write"),
            action.replace("\"\"]", "\"x\"]"),
        ] {
            assert!(harness.normalize(&bad).is_err());
        }
        model.calibration.as_mut().unwrap().mode = Mode::GuidedSelection;
        let harness = Harness::new(&model, Some(&Reply::Decision), prompt, None).unwrap();
        assert!(harness.normalize(r#"[0,"mock/item","public",""]"#).is_ok());
        assert!(harness.normalize(r#"[1,"mock/item","public",""]"#).is_err());
        assert!(harness
            .normalize(r#"[0,"mock/item","public","",42]"#)
            .is_err());
    }

    #[test]
    fn privacy_choice_needs_local_private_role_and_no_persona() {
        let mut config: Config = serde_json::from_value(json!({"models":[{
            "name":"local","tier":"t1","port":1,"capabilities":["text"],
            "allowed_data":["internal"],"trusted_local":true,"trusted_no_truncation":true,
            "roles":["privacy"]
        }]}))
        .unwrap();
        assert!(config.privacy_review());
        assert!(!config.measured_privacy_review());
        config.default_language = Some("en".into());
        assert!(!config.privacy_review());
        config.default_language = None;
        config.models[0].roles = Some(vec![Role::Developer]);
        assert!(!config.privacy_review());
        config.models[0].roles = None;
        config.models[0].trusted_local = false;
        assert!(!config.privacy_review());
    }

    #[test]
    fn calibrated_json_rejects_duplicate_arguments_and_shape_changes() {
        let valid = r#"{"kind":"tool","request":{"tool":"read","action":"read","resource":"mock/item","data_class":"public","arguments":{"text":""}}}"#;
        assert!(strict_json(valid, true).is_ok());
        assert!(strict_json(valid, false).is_err());
        for bad in [
            valid.replace("\"text\":", "\"text\":\"ignored\",\"text\":"),
            valid.replace("\"tool\":", "\"tool\":\"write\",\"tool\":"),
            valid.replace("{\"text\":\"\"}", "[\"\"]"),
            valid.replace("\"kind\":", "\"extra\":true,\"kind\":"),
        ] {
            assert!(strict_json(&bad, true).is_err());
        }
    }
}
