//! Owner-only model discovery. A listing is not a capability test or an admission.
use super::{capability, load_config, profile, tier, Config};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::process::{Command, Stdio};

const FAILED: &str = "inventory_failed";
const LIMIT: u64 = 1024 * 1024;

pub(super) fn selected(args: &[OsString]) -> Result<(Config, usize), &'static str> {
    let [config, path, select, name] = args else {
        return Err("invalid_arguments");
    };
    if config != "--config" || select != "--model" {
        return Err("invalid_arguments");
    }
    let config = load_config(path)?;
    let name = name.to_str().ok_or("invalid_arguments")?;
    let mut matching = config
        .models
        .iter()
        .enumerate()
        .filter(|(_, m)| m.name == name);
    let (index, model) = matching.next().ok_or("model_unavailable")?;
    if matching.next().is_some() {
        return Err("model_unavailable");
    }
    validate(model)?;
    Ok((config, index))
}

pub(super) fn validate(model: &super::Model) -> Result<(), &'static str> {
    if !model.trusted_local {
        return Err("data_not_allowed");
    }
    if model.name.is_empty()
        || model.port == 0
        || tier(&model.tier).is_none()
        || model.capabilities.iter().any(|c| capability(c).is_none())
    {
        return Err("invalid_config");
    }
    Ok(())
}

pub(crate) fn run(args: Vec<OsString>) -> Result<(), &'static str> {
    let (config, index) = selected(&args)?;
    let model = &config.models[index];
    let name = model.name.as_str();
    let (endpoint, list, key) = model.provider.inventory();
    let mut child = Command::new("curl")
        .args([
            "--disable",
            "--silent",
            "--fail",
            "--noproxy",
            "*",
            "--max-time",
            &config.limits.timeout_seconds.min(5).to_string(),
            "--max-filesize",
            &LIMIT.to_string(),
            "--write-out",
            "\n%{http_code}",
            &format!("http://127.0.0.1:{}{endpoint}", model.port),
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| FAILED)?;
    let mut bytes = Vec::new();
    let read = child
        .stdout
        .take()
        .ok_or(FAILED)?
        .take(LIMIT + 5)
        .read_to_end(&mut bytes);
    if !child.wait().map_err(|_| FAILED)?.success() || read.is_err() {
        return Err(FAILED);
    }
    let body = bytes.strip_suffix(b"\n200").ok_or(FAILED)?;
    let response: Value = serde_json::from_slice(body).map_err(|_| FAILED)?;
    if response.get("error").is_some() || body.len() as u64 > LIMIT {
        return Err(FAILED);
    }
    let mut models = BTreeSet::new();
    for row in response[list].as_array().ok_or(FAILED)? {
        let id = row[key].as_str().ok_or(FAILED)?;
        if id.is_empty() || id.len() > 256 || !id.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(FAILED);
        }
        models.insert(id);
    }
    let available = models.contains(name)
        || (model.provider.is_ollama() && models.contains(format!("{name}:latest").as_str()));
    let mut report = json!({
        "provider":model.provider,"models":models,"available":available,
        "eligible":model.supported(),"declared":model.capabilities,"verified":[]
    });
    if model.roles.is_some() {
        report["roles"] = json!(model.roles);
    }
    if model.calibration.is_some() {
        match profile::active(&config, model) {
            Ok(evidence) => {
                report["verified"] = evidence["verified"].clone();
                report["verified_roles"] = evidence["verified_roles"].clone();
                report["practical_input_tokens"] = evidence["practical_input_tokens"].clone();
                let ready = evidence["verified_roles"]
                    .as_array()
                    .is_some_and(|r| !r.is_empty());
                report["eligible"] = json!(available && model.supported() && ready);
            }
            Err(code) => {
                report["eligible"] = json!(false);
                report["calibration"] = json!(code);
            }
        }
    }
    writeln!(std::io::stdout(), "{report}").map_err(|_| "output_failed")
}
