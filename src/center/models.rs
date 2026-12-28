use super::{ask, safe, show, Result, Value, INVALID, IO, STALE};
use crate::chat::center_config;
use serde_json::json;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

const CONFIG: &str = "invalid_config";

fn snapshot(root: &Path) -> Result<Vec<u8>> {
    let file = crate::world::owner_file(&root.join("models.json")).map_err(|_| CONFIG)?;
    if file.metadata().map_err(|_| IO)?.mode() & 0o7777 != 0o600 {
        return Err(CONFIG);
    }
    let mut bytes = Vec::new();
    file.take(crate::MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| IO)?;
    Ok(bytes)
}

fn current(root: &Path, original: &[u8]) -> Result<()> {
    if snapshot(root)? != original {
        return Err(STALE);
    }
    Ok(())
}

fn save(root: &Path, original: &[u8], updated: &[u8]) -> Result<()> {
    // Lock the directory: replacement changes the inode of models.json.
    let dir = File::open(root).map_err(|_| IO)?;
    dir.try_lock().map_err(|_| STALE)?;
    let tmp = root.join(format!(".models-{}.tmp", std::process::id()));
    let mut file = File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)
        .map_err(|_| IO)?;
    let result = (|| {
        file.write_all(updated).map_err(|_| IO)?;
        file.sync_all().map_err(|_| IO)?;
        current(root, original)?;
        fs::rename(&tmp, root.join("models.json")).map_err(|_| IO)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result?;
    dir.sync_all().map_err(|_| "center_sync_failed")?;
    println!("Настройки сохранены");
    Ok(())
}

fn describe(model: &Value) -> Result<()> {
    let name = model["name"].as_str().ok_or(CONFIG)?;
    let tier = model["tier"].as_str().ok_or(CONFIG)?.to_ascii_uppercase();
    let provider = model["provider"].as_str().unwrap_or("ollama");
    let roles = if model["roles"].is_null() {
        "все".to_owned()
    } else {
        safe(&model["roles"].to_string())
    };
    println!("{tier}  {} · {provider} :{}", safe(name), model["port"]);
    println!(
        "    Роли: {roles} · Данные: {} · Возможности: {}",
        model["allowed_data"], model["capabilities"]
    );
    Ok(())
}

fn edit(root: &Path, original: &[u8], mut config: Value, index: usize, op: &str) -> Result<()> {
    let model = &mut config["models"][index];
    // Removing a measured tier/role can admit an unmeasured fallback in that route.
    if !model["calibration"].is_null() && op != "p" {
        return Err("calibration_required");
    }
    let (key, prompt) = match op {
        "t" => ("tier", "Новый уровень: t1 / t2 / t3"),
        "r" => (
            "roles",
            "Оставить роли через пробел (например, conversation planner). Минус — убрать все:",
        ),
        "p" => (
            "allowed_data",
            "Оставить классы через пробел: public internal sensitive. Минус — убрать все:",
        ),
        _ => return Err(INVALID),
    };
    let input = ask(prompt)?;
    if input.is_empty() {
        return Ok(());
    }
    let new = if key == "tier" {
        json!(input.to_ascii_lowercase())
    } else {
        let mut keep = Vec::new();
        if input != "-" {
            for item in input.split_whitespace() {
                let value = json!(item);
                if keep.contains(&value)
                    || model[key].as_array().is_some_and(|v| !v.contains(&value))
                {
                    return Err(INVALID);
                }
                keep.push(value);
            }
        }
        Value::Array(keep)
    };
    if model[key] == new {
        return Ok(());
    }
    model[key] = new;
    if let Some(calibration) = model.get_mut("calibration").and_then(Value::as_object_mut) {
        if calibration.remove("run").is_some() {
            println!("Привязка к отчёту будет снята. До новой калибровки модель недоступна.");
        }
    }
    let updated = serde_json::to_vec(&config).map_err(|_| CONFIG)?;
    center_config(root, &updated).map_err(|_| INVALID)?;
    println!("После изменения:");
    describe(&config["models"][index])?;
    if ask("Введите save для записи · ↵ назад:")? == "save" {
        save(root, original, &updated)?;
    }
    Ok(())
}

pub(super) fn run(root: &Path) -> Result<()> {
    let original = snapshot(root)?;
    center_config(root, &original)?;
    let config: Value = serde_json::from_slice(&original).map_err(|_| CONFIG)?;
    let models = config["models"].as_array().ok_or(CONFIG)?;
    println!("\nЛокальные модели  /  T1 обычные запросы · T2 код · T3 сложные задачи");
    for (i, model) in models.iter().enumerate() {
        print!("{:>2}  ", i + 1);
        describe(model)?;
    }
    let choice = ask("Номер модели · ↵ назад:")?;
    if choice.is_empty() {
        return Ok(());
    }
    let index = choice
        .parse::<usize>()
        .ok()
        .and_then(|i| i.checked_sub(1))
        .ok_or(INVALID)?;
    let model = models.get(index).ok_or(INVALID)?;
    let name = model["name"].as_str().ok_or(CONFIG)?;
    let calibrated = !model["calibration"].is_null();
    println!("[i] список провайдера   [p] приватность");
    if calibrated {
        println!(
            "[b] отчёт bench   [u] расход по ролям   [smoke] быстрая проверка   [full] полная"
        );
    } else {
        println!("[t] уровень   [r] ограничить роли   Для bench нужен профиль калибровки.");
    }
    let action = ask("Действие · ↵ назад:")?;
    let command = match action.as_str() {
        "" => return Ok(()),
        op @ ("t" | "r" | "p") => return edit(root, &original, config, index, op),
        "i" => "models",
        "b" if calibrated => "show",
        "u" if calibrated => "stats",
        op @ ("smoke" | "full") if calibrated => {
            println!(
                "Bench {op}: {} · синтетические запросы расходуют токены.",
                safe(name)
            );
            if ask("Введите run для запуска · ↵ назад:")? != "run" {
                return Ok(());
            }
            op
        }
        _ => return Err(INVALID),
    };
    current(root, &original)?;
    // Pass the reviewed bytes to the child, never a path that can change after confirmation.
    let mut copy = File::options()
        .write(true)
        .custom_flags(libc::O_TMPFILE)
        .mode(0o600)
        .open(root)
        .map_err(|_| IO)?;
    copy.write_all(&original).map_err(|_| IO)?;
    let path = format!("/proc/{}/fd/{}", std::process::id(), copy.as_raw_fd());
    if command == "models" {
        show(&["models", "--config", &path, "--model", name])
    } else {
        show(&["bench", "--config", &path, "--model", name, command])
    }
}
