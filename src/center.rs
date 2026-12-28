//! Local owner console. Core owns the queue, policy, approvals and execution.
mod memory;
mod models;
mod tasks;

use jarvis::storage::SqliteStore;
use serde_json::Value;
use std::ffi::OsString;
use std::io::{self, BufRead, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::process::{Command, Stdio};

type Result<T> = std::result::Result<T, &'static str>;
const IO: &str = "center_io";
const INVALID: &str = "invalid_arguments";
const STALE: &str = "center_stale";
const EXIT: &str = "center_exit";

fn path(root: &Path) -> Result<&str> {
    root.to_str().ok_or(INVALID)
}

fn safe(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if c.is_control()
            || matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}')
        {
            out.extend(c.escape_unicode());
        } else {
            out.push(c);
        }
    }
    out
}

fn ask(prompt: &str) -> Result<String> {
    print!("{prompt} ");
    io::stdout().flush().map_err(|_| IO)?;
    let mut line = String::new();
    io::stdin()
        .lock()
        .take(4098)
        .read_line(&mut line)
        .map_err(|_| IO)?;
    if !line.ends_with('\n') || line.len() > 4097 {
        return Err(EXIT);
    }
    Ok(line.trim().to_owned())
}

fn render(value: &Value) {
    if let Some(rows) = value.as_array() {
        if rows.is_empty() {
            println!("  Нет записей");
        }
        for row in rows {
            println!("  {}", safe(&row.to_string()));
        }
    } else if let Some(fields) = value.as_object() {
        for (key, field) in fields {
            if field.is_array() && field[0].is_object() {
                println!("{}", safe(key));
                render(field);
            } else {
                println!("  {}: {}", safe(key), safe(&field.to_string()));
            }
        }
    } else {
        println!("  {}", safe(&value.to_string()));
    }
}

// Only fixed, noninteractive Core subcommands. Never forward diagnostics verbatim.
fn show(args: &[&str]) -> Result<()> {
    let mut child = Command::new(std::env::current_exe().map_err(|_| IO)?)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| IO)?;
    let mut data = Vec::new();
    let read = child
        .stdout
        .take()
        .ok_or(IO)?
        .take(1_048_577)
        .read_to_end(&mut data);
    if read.is_err() || data.len() > 1_048_576 {
        let _ = child.kill();
        let _ = child.wait();
        return Err("center_output_limit");
    }
    if !child.wait().map_err(|_| IO)?.success() {
        return Err("center_unavailable");
    }
    if !data.is_empty() {
        render(&serde_json::from_slice(&data).map_err(|_| IO)?);
    }
    Ok(())
}

fn budgets(store: &mut SqliteStore) -> Result<()> {
    let usage = store.center_usage().map_err(|_| IO)?;
    for (name, kind) in [("Вызовы инструментов", "tool"), ("Токены", "inference")]
    {
        let item = &usage[kind];
        println!(
            "{name}: {} / {}",
            item["used"],
            item["limit"]
                .as_u64()
                .map_or_else(|| "не задан".into(), |n| n.to_string())
        );
    }
    let kind = match ask("Лимит: [t] вызовы  [i] токены  [↵] назад")?.as_str()
    {
        "t" => "tool",
        "i" => "inference",
        "" => return Ok(()),
        _ => return Err(INVALID),
    };
    let old = usage[kind]["limit"]
        .as_u64()
        .ok_or("budget_not_initialized")?;
    let new = ask("Новый общий лимит:")?
        .parse::<u64>()
        .map_err(|_| INVALID)?;
    if ask(&format!("{kind} · {old} → {new}. Введите save для записи:"))? == "save"
    {
        store
            .update_budget(kind, old, new)
            .map_err(|_| "budget_update_failed")?;
        println!("Лимит сохранён");
    }
    Ok(())
}

fn privacy(root: &Path) -> Result<()> {
    let marker = root.join("local-only");
    let state = match marker.symlink_metadata() {
        Ok(_) => "исходящие запросы заблокированы",
        Err(e) if e.kind() == io::ErrorKind::NotFound => "для отправки нужен отдельный допуск",
        _ => return Err(IO),
    };
    println!("Шлюз диагностики · {state}");
    match ask("[l] запретить отправку  [p] предпросмотр  [r] отозвать  [↵] назад")?.as_str()
    {
        "l" => {
            std::fs::File::options()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(marker)
                .map_err(|_| IO)?;
            println!("Отправка через шлюз заблокирована");
            Ok(())
        }
        op @ ("p" | "r") => {
            let file = ask("Файл диагностического запроса или ответа в рабочем каталоге:")?;
            if file.is_empty() || file.contains('/') {
                return Err(INVALID);
            }
            let file = root.join(file);
            crate::world::owner_file(&file).map_err(|_| INVALID)?;
            let action = if op == "p" { "preview" } else { "revoke" };
            if op == "r"
                && ask("Отозвать всю область сессии из файла? Введите revoke:")? != "revoke"
            {
                return Ok(());
            }
            show(&["privacy", action, path(root)?, path(&file)?])
        }
        "" => Ok(()),
        _ => Err(INVALID),
    }
}

fn inbox(root: &str) -> Result<()> {
    show(&["proactive", "inbox", root])?;
    let answer = ask("Номер прочитанного уведомления · pause / resume для правил · ↵ назад:")?;
    match answer.as_str() {
        "" => Ok(()),
        op @ ("pause" | "resume") => show(&["proactive", op, root]),
        id if id.parse::<u64>().is_ok() => show(&["proactive", "ack", root, id]),
        _ => Err(INVALID),
    }
}

fn home(root: &Path, db: &mut SqliteStore) -> Result<()> {
    let mut offset = 0u32;
    loop {
        let page = db.center_tasks(offset).map_err(|_| IO)?;
        let rows = page.as_array().ok_or(IO)?;
        println!(
            "\nJARVIS  /  Задачи и история    ·    {}",
            safe(path(root)?)
        );
        if rows.is_empty() {
            println!("  Задач нет. Введите + для добавления по плану worker.json.");
        }
        for (i, row) in rows.iter().enumerate() {
            tasks::summary(i + 1, row);
        }
        println!("\n[номер] открыть   [+] добавить   [↵] обновить   [< >] страницы");
        println!("[n] память и навыки    [m] модели    [c] контекст   [t] инструменты");
        println!("[w] узлы    [i] уведомления    [b] бюджеты    [p] приватность    [q] выход");
        let selection = ask("Выбор ›")?;
        let action = match selection.as_str() {
            "q" => return Ok(()),
            "" => continue,
            "<" => {
                offset = offset.saturating_sub(20);
                continue;
            }
            ">" if rows.len() == 20 => {
                offset = offset.saturating_add(20);
                continue;
            }
            "+" => {
                offset = 0;
                tasks::add(root, db)
            }
            "b" => budgets(db),
            "m" => models::run(root),
            "n" => memory::run(root),
            "p" => privacy(root),
            "c" => show(&["context", "inspect", path(root)?]),
            "w" => show(&["world", "show", path(root)?]),
            "i" => inbox(path(root)?),
            "t" => {
                for tool in jarvis::tool_policy::tool_catalog() {
                    println!(
                        "  {} · {} · {} · {}",
                        tool["id"], tool["risk"], tool["executor"], tool["purpose"]
                    );
                }
                println!("Вызовы проверяет брокер Core. Каталог не даёт прав.");
                Ok(())
            }
            n => match n
                .parse::<usize>()
                .ok()
                .and_then(|i| i.checked_sub(1))
                .and_then(|i| rows.get(i))
            {
                Some(row) => tasks::open(root, db, row),
                None => Err(INVALID),
            },
        };
        match action {
            Err(EXIT) => return Ok(()),
            Err(code) => println!("Действие не завершено: {}", safe(code)),
            Ok(()) => (),
        }
    }
}

pub(crate) fn run(args: Vec<OsString>) -> Result<()> {
    let [dir] = args.as_slice() else {
        return Err(INVALID);
    };
    let dir = Path::new(dir);
    let meta = dir.symlink_metadata().map_err(|_| IO)?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
        return Err("center_denied");
    }
    let root = dir.canonicalize().map_err(|_| IO)?;
    let mut db = SqliteStore::open(&root).map_err(|_| "center_storage")?;
    match home(&root, &mut db) {
        Err(EXIT) => Ok(()),
        other => other,
    }
}
