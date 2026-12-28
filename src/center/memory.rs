use super::{ask, path, render, safe, show, Result, INVALID};
use crate::memory::{formula, owner_host, owner_notes};
use std::path::{Path, PathBuf};

fn field(prompt: &str) -> Result<String> {
    let value = ask(prompt)?;
    if value.is_empty() {
        return Err("memory_back");
    }
    Ok(value)
}

pub(super) fn run(root: &Path) -> Result<()> {
    match page(root) {
        Err("memory_back") => Ok(()),
        other => other,
    }
}

fn page(root: &Path) -> Result<()> {
    println!("\nПамять владельца · ↵ назад на любом шаге");
    let name = field("Хост или псевдоним · +имя для регистрации нового хоста:")?;
    let host = owner_host(root, &name).map_err(|e| e.code())?;
    println!(
        "{} · Заметки и инструкции не дают прав доступа.",
        safe(&host)
    );
    println!("[l] записи   [/] поиск   [+] добавить   [e] исправить   [d] удалить");
    let op = field("[p] профиль   [s] навыки, плагины и песочница ›")?;
    let notes = |args: &[&str]| owner_notes(root, &host, args).map_err(|e| e.code());
    match op.as_str() {
        "l" | "/" => {
            let mut rows = if op == "/" {
                notes(&["search", &field("Фраза для поиска в актуальных записях:")?])?
            } else {
                notes(&["export", "0"])?
            };
            loop {
                let page = rows.as_array().ok_or(INVALID)?;
                if page.is_empty() {
                    println!("Нет записей");
                }
                for row in page {
                    let stale = if row["stale"] == true {
                        " · устарела"
                    } else {
                        ""
                    };
                    println!(
                        "#{} · ревизия {} · {} · {}{stale}\n  {}",
                        row["id"],
                        row["revision"],
                        safe(row["kind"].as_str().ok_or(INVALID)?),
                        safe(row["source"].as_str().ok_or(INVALID)?),
                        safe(row["text"].as_str().ok_or(INVALID)?)
                    );
                }
                if page.len() != 32 || ask("[>] дальше · ↵ назад")? != ">" {
                    return Ok(());
                }
                rows = notes(&["export", &page[31]["id"].to_string()])?;
            }
        }
        "+" | "e" | "d" => {
            let (id, rev) = if op == "+" {
                println!("Новая публичная заметка на 30 дней.");
                (String::new(), String::new())
            } else {
                (field("ID записи:")?, field("Ревизия из списка:")?)
            };
            if op == "d" {
                println!(
                    "Удалить #{} (ревизия {}) и зависимые версии навыков?",
                    safe(&id),
                    safe(&rev)
                );
                if ask("Для удаления введите delete:")? == "delete" {
                    notes(&["forget", &id, &rev])?;
                    println!("Запись удалена");
                }
            } else {
                let text = field("Текст без секретов, до 2048 байт:")?;
                if ask("Подтвердите публичный класс данных: введите public")? == "public"
                {
                    let saved = if op == "+" {
                        notes(&["add", &text])?
                    } else {
                        notes(&["correct", &id, &rev, &text])?
                    };
                    println!("Запись сохранена");
                    render(&saved);
                }
            }
            Ok(())
        }
        "p" if host != "--project" => profile(path(root)?, &host),
        "s" if host != "--project" => skills(root, &host),
        _ => Err(INVALID),
    }
}

fn profile(root: &str, host: &str) -> Result<()> {
    show(&["memory", "persona", root, host, "show"])?;
    println!("[on] включить   [off] отключить и очистить   [set] задать   [forget] забыть");
    let op = field("[consolidate] предпочтения, предложения и конфликты ›")?;
    match op.as_str() {
        "on" => show(&["memory", "persona", root, host, "enable"]),
        "off" => {
            if ask("Очистить профиль? Введите clear:")? == "clear" {
                show(&["memory", "persona", root, host, "disable"])?;
            }
            Ok(())
        }
        "consolidate" => show(&["memory", "persona", root, host, "consolidate"]),
        "set" | "forget" => {
            let rev = field("Ревизия профиля:")?;
            let key = field("Параметр: language (язык), detail (подробность), tone (тон):")?;
            let choices = match key.as_str() {
                "language" => "ru / en",
                "detail" => "brief / detailed",
                "tone" => "formal / casual",
                _ => return Err(INVALID),
            };
            if op == "forget" {
                return show(&["memory", "persona", root, host, "forget", &rev, &key]);
            }
            let value = field(&format!("Значение: {choices}:"))?;
            show(&["memory", "persona", root, host, "set", &rev, &key, &value])
        }
        _ => Err(INVALID),
    }
}

fn owner_json(root: &Path) -> Result<PathBuf> {
    let name = field("Имя приватного JSON-файла в рабочем каталоге (0600):")?;
    if name.contains('/') {
        return Err(INVALID);
    }
    let file = root.join(name);
    crate::world::owner_file(&file).map_err(|_| INVALID)?;
    Ok(file)
}

fn digest(prompt: &str) -> Result<String> {
    let pin = field(prompt)?;
    if pin.len() != 64 || !pin.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(INVALID);
    }
    Ok(pin)
}

fn skills(root: &Path, host: &str) -> Result<()> {
    let status = if formula::sandbox_available() {
        "доступна"
    } else {
        "недоступна"
    };
    println!("Песочница formula-v1: {status} · seccomp · без сети и файлов");
    let dir = path(root)?;
    show(&["memory", "list", dir, host])?;
    println!("[draft] импорт JSON   [show] содержимое   [manifest] проверки и права");
    println!("[test] тест навыка   [check] тест формулы   [approve] одобрить");
    println!("[run] вычислить по активной формуле с манифестом");
    println!("[grant / ungrant] выдать / отозвать run-public   [activate] включить или откатить");
    println!("[disable] выключить   [revoke] отозвать навсегда   [remove] удалить плагин");
    let op = field("Действие ›")?;
    match op.as_str() {
        "draft" => return show(&["memory", "draft", dir, host, path(&owner_json(root)?)?]),
        "show" | "manifest" | "test" | "check" | "approve" | "grant" | "ungrant" | "activate"
        | "disable" | "revoke" | "remove" | "run" => (),
        _ => return Err(INVALID),
    }
    let pin = digest("Полный digest версии:")?;
    match op.as_str() {
        "show" | "manifest" | "test" => show(&["memory", &op, dir, host, &pin]),
        "check" => {
            let checks = owner_json(root)?;
            show(&["memory", "test", dir, host, &pin, path(&checks)?])
        }
        "run" => {
            // The same CLI verb also accepts read contracts. Pin a manifest formula first.
            show(&["memory", "manifest", dir, host, &pin])?;
            let input = field("Публичное целое число для расчёта:")?;
            input.parse::<i64>().map_err(|_| INVALID)?;
            show(&["memory", "run", dir, host, &pin, &input])
        }
        _ => {
            if matches!(op.as_str(), "approve" | "activate") {
                show(&["memory", "show", dir, host, &pin])?;
            }
            let proof = if op == "grant" {
                show(&["memory", "manifest", dir, host, &pin])?;
                digest("Введите checks_sha256 проверенных примеров:")?
            } else {
                String::new()
            };
            println!("{} · {} · {op}", safe(host), safe(&pin));
            if ask(&format!("Для подтверждения введите {op}:"))? != op {
                return Ok(());
            }
            match op.as_str() {
                "grant" => show(&["memory", "grant", dir, host, &pin, "run-public", &proof]),
                "ungrant" => show(&["memory", "ungrant", dir, host, &pin, "run-public"]),
                _ => show(&["memory", &op, dir, host, &pin]),
            }
        }
    }
}
