use super::{ask, render, safe, Result, SqliteStore, Value, INVALID, IO, STALE};
use crate::{agent, worker};
use jarvis::storage::Task;
use std::path::Path;

fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("—")
}

pub(super) fn summary(number: usize, row: &Value) {
    let state = match text(&row["state"]) {
        "new" => "Новая",
        "queued" => "В очереди",
        "running" => "В работе",
        "waiting_approval" if row["proposal"].is_string() => "Нужно решение",
        "waiting_approval" => "Ожидает закрытия",
        "paused" => "Пауза",
        "waiting_event" => "Ждёт события",
        "cancelled" => "Отменена",
        "closed" => "Закрыта",
        _ => "Проверить",
    };
    println!(
        "{number:>2}  {state:<17}  {} · v{}  {}",
        safe(text(&row["id"])),
        row["revision"],
        safe(text(&row["title"]))
    );
}

fn describe(plan: &Value) {
    println!("Цель: {}", safe(text(&plan["goal"])));
    println!(
        "Режим: {}   Ресурс: {}   Лимит шагов: {}",
        safe(text(&plan["mode"])),
        safe(text(&plan["resource"])),
        plan["steps"]
    );
}

pub(super) fn add(root: &Path, db: &mut SqliteStore) -> Result<()> {
    let id = ask("ID задачи из worker.json (ревизия 1):")?;
    if id.is_empty() {
        return Ok(());
    }
    let plan = worker::plan(root, &id)?.review(1)?;
    describe(&plan);
    let title = ask("Краткое название для истории, без секретов (↵ назад):")?;
    if title.is_empty() {
        return Ok(());
    }
    if title.len() > 256 || safe(&title) != title {
        return Err(INVALID);
    }
    db.create_task(
        &Task {
            id,
            version: 1,
            title,
        },
        "created",
        &[],
    )
    .map_err(|_| STALE)?;
    println!("Задача создана. Откройте её для запуска.");
    Ok(())
}

fn decide(root: &Path, db: &mut SqliteStore, id: &str, revision: i64, key: &str) -> Result<()> {
    let p = db.tool_proposal(key).map_err(|_| IO)?.ok_or(STALE)?;
    if p.task != id || p.revision != revision || p.status != "pending" {
        return Err(STALE);
    }
    let request: Value = serde_json::from_str(&p.request).map_err(|_| STALE)?;
    let contract: Value = serde_json::from_str(&p.contract).map_err(|_| STALE)?;
    let plan = worker::plan(root, id)?.review(revision)?;
    if contract["owner_binding_v1"] != plan["binding"] || request["data_class"] != "public" {
        return Err("center_private_or_changed");
    }
    describe(&plan);
    println!(
        "\nРешение по {} · v{revision} · до {} Unix",
        safe(&p.id),
        p.expires
    );
    println!(
        "Цель действия: {} · {}",
        safe(&request["resource"].to_string()),
        safe(&request["action"].to_string())
    );
    if request["action"] == "write" {
        println!("Сравнение с разрешённым текстом:");
        let allowed = contract["permitted_text"].to_string();
        let proposed = request["arguments"]["text"].to_string();
        println!("  контракт    {}", agent::approval_text(&allowed));
        println!("  предложение {}", agent::approval_text(&proposed));
        if allowed != proposed {
            return Err(STALE);
        }
        println!("Точное совпадение с контрактом.");
    }
    println!("Запрос целиком: {}", agent::approval_text(&p.request));
    println!(
        "Область: {} · запреты: {}",
        agent::approval_text(&contract["scopes"].to_string()),
        agent::approval_text(&contract["denied_resources"].to_string())
    );
    let approve = match ask("approve — разрешить один раз · deny — отказать · ↵ назад:")?.as_str()
    {
        "approve" => true,
        "deny" => false,
        "" => return Ok(()),
        _ => return Err(INVALID),
    };
    if approve && worker::plan(root, id)?.review(revision)? != plan {
        return Err(STALE);
    }
    db.decide_tool_proposal(&p, approve).map_err(|_| STALE)?;
    println!(
        "{}",
        if approve {
            "Разрешено. Задача возвращена в очередь."
        } else {
            "Отклонено. Для завершения отмените задачу."
        }
    );
    Ok(())
}

fn history(detail: &Value) {
    let progress = &detail["progress"];
    if let Some(limit) = progress["max_steps"].as_u64() {
        println!(
            "Шаги: {} / {limit}   Ошибки: {}",
            progress["steps"], progress["failures"]
        );
    }
    if progress["pending"] == true || progress["quarantined"] == true {
        println!("Исход действия не подтверждён. Проверьте состояние перед повтором.");
    }
    for (field, title) in [
        ("proposals", "Решения"),
        ("executions", "Исполнение"),
        ("evidence", "Свидетельства"),
    ] {
        if detail[field][0].is_object() {
            println!("{title}");
            render(&detail[field]);
        }
    }
    println!("Журнал · новые события сверху");
    if let Some(events) = detail["events"].as_array() {
        for event in events {
            let kind = text(&event["type"]);
            let label = match kind {
                "checkpoint" => "Проверка",
                "created" => "Задача создана",
                "tool_execution_intent" => "Запуск инструмента",
                "tool_execution_outcome" => "Результат инструмента",
                "other" => "Содержимое скрыто",
                _ => kind,
            };
            let result = event["status"]
                .as_str()
                .or_else(|| event["outcome"].as_str())
                .unwrap_or("");
            println!(
                "  {}   {label}  {result}",
                safe(text(&event["occurred_at"]))
            );
            if event["verification"].is_object() {
                render(&event["verification"]);
            }
            if event["outcomes"].is_array() {
                println!("    Наблюдения: {}", event["outcomes"]);
            }
        }
    }
}

pub(super) fn open(root: &Path, db: &mut SqliteStore, row: &Value) -> Result<()> {
    let id = row["id"].as_str().ok_or(STALE)?;
    let revision = row["revision"].as_i64().ok_or(STALE)?;
    let detail = db.center_detail(id, revision).map_err(|_| STALE)?;
    println!(
        "\n{}  /  {} · v{revision}",
        safe(text(&row["title"])),
        safe(id)
    );
    let plan = worker::plan(root, id).and_then(|owner| owner.review(revision));
    if let Ok(ref value) = plan {
        describe(value);
    } else {
        println!("План worker.json отсутствует, недоступен или устарел.");
    }
    history(&detail);
    let state = text(&row["state"]);
    let decision = row["proposal"].as_str();
    let mut actions = Vec::new();
    if state == "new" && plan.is_ok() {
        actions.push("[s] запуск");
    }
    if state == "waiting_approval" && decision.is_some() {
        actions.push("[a] решение");
    }
    if state == "queued" {
        actions.push("[p] пауза");
    }
    if state == "paused" {
        actions.push("[r] продолжить");
    }
    let cancellable = matches!(
        state,
        "queued" | "paused" | "running" | "waiting_event" | "waiting_approval"
    );
    if cancellable {
        actions.push("[x] отменить");
    }
    if plan.is_ok() {
        actions.push("[?] отдельный вопрос");
    }
    actions.push("[↵] назад");
    match ask(&actions.join("   "))?.as_str() {
        "" => Ok(()),
        "s" if state == "new" => {
            let shown = plan?;
            if ask("Передать задачу исполнителю? Введите start:")? != "start"
            {
                return Ok(());
            }
            if worker::plan(root, id)?.review(revision)? != shown {
                return Err(STALE);
            }
            db.enqueue_revision(id, text(&shown["resource"]), Some(revision))
                .map_err(|_| STALE)?;
            println!("В очереди. Задачу подхватит worker.");
            Ok(())
        }
        "a" if state == "waiting_approval" => {
            decide(root, db, id, revision, decision.ok_or(STALE)?)
        }
        "p" if state == "queued" => db.queue_pause(id, revision, "owner").map_err(|_| STALE),
        "r" if state == "paused" => db.queue_resume(id, revision).map_err(|_| STALE),
        "x" if cancellable => {
            if ask("Уже выполненные действия не откатятся. Введите cancel:")? == "cancel"
            {
                db.queue_cancel(id, revision).map_err(|_| STALE)?;
                println!("Отменено. Проверьте незавершённые операции перед повтором.");
            }
            Ok(())
        }
        "?" => {
            let snapshot = worker::plan(root, id)?;
            if snapshot.review(revision)? != plan? {
                return Err(STALE);
            }
            let question = ask("Отдельный вопрос без инструментов · общий бюджет (↵ назад):")?;
            if !question.is_empty() {
                let reply = agent::side::question(&snapshot, &question)?;
                println!("Модель · {}", safe(text(&reply["answer"]["text"])));
                if reply["answer"]["truncated"] == true {
                    println!("Ответ сокращён");
                }
            }
            Ok(())
        }
        _ => Err(INVALID),
    }
}
