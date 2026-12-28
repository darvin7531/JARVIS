use super::{core, json, number, text, Path, Result, Value, INVALID, IO};
use crate::memory::{formula, owner_host, owner_notes};
use std::os::fd::AsRawFd;

fn digest<'a>(data: &'a Value, key: &str) -> Result<&'a str> {
    let pin = text(data, key)?;
    if pin.len() != 64 || !pin.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(INVALID);
    }
    Ok(pin)
}

fn notes(root: &Path, host: &str, op: &str, data: &Value) -> Result<Value> {
    let call = |args: &[&str]| owner_notes(root, host, args).map_err(|e| e.code());
    match op {
        "ctl.notes" if data.get("query").is_some() => call(&["search", text(data, "query")?]),
        "ctl.notes" => call(&["export", &cursor(data)?]),
        "ctl.note.add" if data["public"] == true => call(&["add", text(data, "text")?]),
        "ctl.note.edit" | "ctl.note.delete" => {
            let id = number(data, "id")?.to_string();
            let rev = number(data, "revision")?.to_string();
            if op == "ctl.note.delete" {
                call(&["forget", &id, &rev])
            } else if data["public"] == true {
                call(&["correct", &id, &rev, text(data, "text")?])
            } else {
                Err(INVALID)
            }
        }
        _ => Err(INVALID),
    }
}

fn cursor(data: &Value) -> Result<String> {
    match data.get("after") {
        Some(_) => Ok(number(data, "after")?.to_string()),
        None => Ok("0".into()),
    }
}

pub(super) fn handle(root: &Path, op: &str, data: &Value) -> Result<Value> {
    let dir = root.to_str().ok_or(INVALID)?;
    let name = text(data, "host")?;
    if name.starts_with('+') || name == "--project" || name.len() > 128 {
        return Err(INVALID);
    }
    if op == "ctl.register" {
        return owner_host(root, &format!("+{name}"))
            .map(Value::String)
            .map_err(|e| e.code());
    }
    let host = owner_host(root, name).map_err(|e| e.code())?;
    if host == "--project" {
        return Err(INVALID);
    }
    if op == "ctl.host" {
        return Ok(Value::String(host));
    }
    // Resolve aliases only on selection. A changed alias cannot redirect an edit.
    if host != name {
        return Err(INVALID);
    }
    let profile = |action| core(&["memory", "persona", dir, name, action]);
    match op {
        "ctl.notes" | "ctl.note.add" | "ctl.note.edit" | "ctl.note.delete" => {
            notes(root, name, op, data)
        }
        "ctl.profile.show" => profile("show"),
        "ctl.profile.enable" => profile("enable"),
        "ctl.profile.disable" => profile("disable"),
        "ctl.profile.consolidate" => profile("consolidate"),
        "ctl.profile.set" | "ctl.profile.forget" => {
            let rev = number(data, "revision")?.to_string();
            let key = match text(data, "key")? {
                key @ ("language" | "detail" | "tone") => key,
                _ => return Err(INVALID),
            };
            if op == "ctl.profile.forget" {
                core(&["memory", "persona", dir, name, "forget", &rev, key])
            } else {
                let value = match text(data, "value")? {
                    v @ ("ru" | "en" | "brief" | "detailed" | "formal" | "casual") => v,
                    _ => return Err(INVALID),
                };
                core(&["memory", "persona", dir, name, "set", &rev, key, value])
            }
        }
        "ctl.audit" => core(&["memory", "audit", dir, name, &cursor(data)?]),
        "ctl.skills" => Ok(json!({
            "skills":core(&["memory","list",dir,name])?,"sandbox":formula::sandbox_available()
        })),
        "ctl.skill.draft" | "ctl.skill.check" => {
            let draft = op == "ctl.skill.draft";
            let file = if draft {
                "panel-skill.json"
            } else {
                "panel-checks.json"
            };
            let input = crate::world::owner_file(&root.join(file)).map_err(|_| IO)?;
            let path = format!("/proc/{}/fd/{}", std::process::id(), input.as_raw_fd());
            if draft {
                core(&["memory", "draft", dir, name, &path])
            } else {
                let pin = digest(data, "digest")?;
                core(&["memory", "test", dir, name, pin, &path])
            }
        }
        _ => skill(dir, name, op, data),
    }
}

fn skill(dir: &str, host: &str, op: &str, data: &Value) -> Result<Value> {
    let pin = digest(data, "digest")?;
    let apply = |action| core(&["memory", action, dir, host, pin]);
    match op {
        "ctl.skill.show" => apply("show"),
        "ctl.skill.manifest" => {
            let mut manifest = apply("manifest")?;
            // JSON numbers can round i64 test vectors in a browser before approval.
            if let Some(checks) = manifest.get_mut("checks") {
                *checks = Value::String(checks.to_string());
            }
            Ok(manifest)
        }
        "ctl.skill.test" => apply("test"),
        "ctl.skill.approve" => apply("approve"),
        "ctl.skill.activate" => apply("activate"),
        "ctl.skill.disable" => apply("disable"),
        "ctl.skill.revoke" => apply("revoke"),
        "ctl.skill.remove" => apply("remove"),
        "ctl.skill.ungrant" => core(&["memory", "ungrant", dir, host, pin, "run-public"]),
        "ctl.skill.grant" => {
            let proof = digest(data, "checks_sha256")?;
            core(&["memory", "grant", dir, host, pin, "run-public", proof])
        }
        "ctl.skill.run" => {
            // The generic memory run verb also accepts owner paths for non-formulas.
            let manifest = apply("manifest")?;
            if manifest["manifest"]["abi"] != "formula-v1" {
                return Err(INVALID);
            }
            let input = text(data, "input")?;
            input.parse::<i64>().map_err(|_| INVALID)?;
            let value = core(&["memory", "run", dir, host, pin, input])?;
            let result = value["value"].as_i64().ok_or(IO)?;
            Ok(Value::String(result.to_string()))
        }
        _ => Err(INVALID),
    }
}
