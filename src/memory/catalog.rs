use super::*;
use jarvis::tool_policy::{discover_tools, tool_catalog};

// Only already-visible definitions enter the ranking corpus or cursor fingerprint.
fn core(visible: &[Value]) -> Vec<Value> {
    tool_catalog()
        .into_iter()
        .filter(|item| visible.iter().any(|tool| tool["name"] == item["name"]))
        .map(|item| {
            let name = item["name"].as_str().unwrap_or_default();
            let aliases = match name {
                "read" => "читать прочитать чтение проверить состояние статус status inspect",
                "write" => "запись записать изменить обновить update change",
                "inert" => "эхо повторить echo repeat",
                _ => "",
            };
            json!({"id":format!("core.{name}"),"name":name,"version":digest(item.to_string()),
                "category":item["risk"],"description":item["purpose"],"aliases":aliases})
        })
        .collect()
}

fn rank(items: &[Value], query: &str) -> Result<Vec<Value>> {
    let literal = phrase(query)?;
    let db = Connection::open_in_memory()?;
    db.execute_batch("CREATE VIRTUAL TABLE idx USING fts5(name,description,aliases)")?;
    let mut insert =
        db.prepare("INSERT INTO idx(rowid,name,description,aliases) VALUES(?,?,?,?)")?;
    for (i, item) in items.iter().enumerate() {
        insert.execute(params![
            i as i64,
            item["name"].as_str(),
            item["description"].as_str(),
            item["aliases"].as_str(),
        ])?;
    }
    let mut stmt =
        db.prepare("SELECT rowid FROM idx WHERE idx MATCH ? ORDER BY bm25(idx,8,2,1),rowid")?;
    let mut found = Vec::new();
    let query = query.trim().to_lowercase();
    let exact = items
        .iter()
        .position(|item| item["id"] == query || item["name"] == query);
    if let Some(i) = exact {
        found.push(items[i].clone());
    }
    for row in stmt.query_map([literal], |row| row.get::<_, i64>(0))? {
        let i = row? as usize;
        if Some(i) != exact {
            found.push(items[i].clone());
        }
    }
    Ok(found)
}

pub(crate) fn select(visible: &mut Vec<Value>, query: &str) -> Result<Value> {
    let cards = core(visible);
    let mut hits = rank(&cards, query)?;
    let fallback = hits.is_empty();
    if fallback {
        hits = cards;
    }
    visible.retain(|tool| hits.iter().any(|item| item["name"] == tool["name"]));
    Ok(json!({"items":hits,"fallback":fallback}))
}

pub(super) fn browse(db: &Connection, host: &str, args: &[&str]) -> Result<Value> {
    let mut cards = core(&discover_tools(&skills::read_contract(host)));
    let mut stmt = db.prepare(
        "SELECT digest FROM bundles WHERE host=? AND state='active' ORDER BY name LIMIT 1025",
    )?;
    for (n, row) in stmt
        .query_map([host], |r| r.get::<_, String>(0))?
        .enumerate()
    {
        if n == 1024 {
            return Err(Error::Chat("catalog_incomplete"));
        }
        let version = row?;
        let bundle = match skills::load(db, host, &version) {
            Ok((b, _)) => b,
            Err(Error::Chat("memory_denied")) => continue,
            Err(error) => return Err(error),
        };
        let (name, description) = bundle.metadata()?;
        cards.push(
            json!({"id":format!("skill.{name}"),"name":name,"version":version,
            "category":"skills","description":description,"untrusted":true}),
        );
    }
    match args {
        ["categories"] => {
            let mut counts = std::collections::BTreeMap::new();
            for card in &cards {
                *counts
                    .entry(card["category"].as_str().ok_or(DENIED)?)
                    .or_insert(0) += 1;
            }
            Ok(json!(counts))
        }
        ["inspect" | "load", id, version] => {
            let card = cards
                .iter()
                .find(|c| c["id"] == *id && c["version"] == *version)
                .ok_or(DENIED)?;
            if card["category"] == "skills" {
                skills::instructions(db, host, version)
            } else {
                tool_catalog()
                    .into_iter()
                    .find(|item| item["name"] == card["name"])
                    .ok_or(DENIED)
            }
        }
        [op @ ("search" | "list"), filter, rest @ ..] => {
            let limit = rest.first().unwrap_or(&"8").parse().map_err(|_| DENIED)?;
            if rest.len() > 2 || !(1..=32).contains(&limit) {
                return Err(DENIED);
            }
            let binding = digest(json!([db.path(), host, op, filter, limit, cards]).to_string());
            if *op == "search" {
                cards = rank(&cards, filter)?;
            } else if *filter != "all" {
                cards.retain(|c| c["category"] == *filter);
            }
            let start = match rest.get(1) {
                None => 0,
                Some(cursor) => {
                    let (pos, tag) = cursor.split_once(':').ok_or(DENIED)?;
                    if digest(format!("{binding}:{pos}")) != tag {
                        return Err(DENIED);
                    }
                    pos.parse::<usize>().map_err(|_| DENIED)?
                }
            };
            let mut end = start;
            let mut bytes = 0;
            for card in cards.get(start..).ok_or(DENIED)?.iter().take(limit) {
                bytes += card.to_string().len();
                if bytes > 7800 {
                    break;
                }
                end += 1;
            }
            if end == start && end < cards.len() {
                return Err(Error::Chat("catalog_incomplete"));
            }
            let next = (end < cards.len()).then(|| {
                let tag = digest(format!("{binding}:{end}"));
                format!("{end}:{tag}")
            });
            Ok(json!({"items":cards[start..end],"end":next.is_none(),"next_cursor":next}))
        }
        _ => Err(Error::InvalidArguments),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_identifier_beats_aliases_in_large_catalog() {
        let cards: Vec<_> = (0..256)
            .map(|i| json!({"name":format!("tool{i}"),"description":"tool255"}))
            .collect();
        let hits = rank(&cards, "tool255").unwrap();
        assert_eq!(hits.len(), 256);
        assert_eq!(hits[0]["name"], "tool255");
    }
}
