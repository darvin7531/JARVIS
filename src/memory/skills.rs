use super::*;
use jarvis::tool_policy::{discover_tools, DataClass, Scope, TaskContract};
use std::time::{Duration, SystemTime};

// A bundle is data. No shell, dynamic library, executable path or ambient grants.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Bundle {
    #[serde(rename = "SKILL.md")]
    document: String,
    plugin: String,
    #[serde(default)]
    references: Vec<String>,
}

impl Bundle {
    fn name(&self) -> Result<&str> {
        let (header, body) = self
            .document
            .strip_prefix("---\n")
            .and_then(|s| s.split_once("\n---\n"))
            .ok_or(DENIED)?;
        let (name, description) = header
            .strip_prefix("name: ")
            .and_then(|s| s.split_once("\ndescription: "))
            .ok_or(DENIED)?;
        if name.is_empty()
            || name.len() > 64
            || name.starts_with('-')
            || name.ends_with('-')
            || name.contains("--")
            || !name
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            || description.trim().is_empty()
            || description.chars().any(char::is_control)
            || description.chars().count() > 1024
            || body.trim().is_empty()
            || !matches!(self.plugin.as_str(), "read" | "recall")
        {
            return Err(DENIED);
        }
        Ok(name)
    }

    fn test(&self, db: &Connection, host: &str) -> Result<()> {
        self.name()?;
        if self.plugin == "recall" {
            recall(db, host, "probe")?;
        } else {
            let mut contract = TaskContract {
                scopes: vec![Scope::Read],
                tool: "read".into(),
                action: "read".into(),
                resource: format!("mock/{host}"),
                denied_resources: vec![],
                data_class: DataClass::Public,
                permitted_text: String::new(),
                expires_at: SystemTime::now() + Duration::from_secs(5),
            };
            if discover_tools(&contract).len() != 1 {
                return Err(DENIED);
            }
            contract.scopes.clear();
            if !discover_tools(&contract).is_empty() {
                return Err(DENIED);
            }
        }
        Ok(())
    }

    pub(super) fn run(&self, root: &Path, host: &str, arg: &Path) -> Result<()> {
        match self.plugin.as_str() {
            "read" => {
                crate::agent::run_memory_read(root, host, arg.as_os_str()).map_err(Error::Chat)
            }
            "recall" => output(&context(root, host, arg.to_str().ok_or(DENIED)?)?),
            _ => Err(DENIED),
        }
    }
}

fn stage(db: &Connection, host: &str, b: Bundle, parent: Option<i64>) -> Result<Value> {
    let name = b.name()?;
    let content = serde_json::to_string(&b).map_err(|_| DENIED)?;
    let hash = digest(format!("{host}:{parent:?}:{content}"));
    db.execute(
        "INSERT INTO bundles(host,name,digest,content,state,parent) VALUES (?,?,?,?,'draft',?)",
        params![host, name, hash, content, parent],
    )?;
    Ok(json!({"name":name,"version":db.last_insert_rowid(),"digest":hash,"state":"draft"}))
}

fn load(db: &Connection, host: &str, hash: &str) -> Result<(Bundle, String)> {
    let (content,state,parent):(String,String,Option<i64>)=db.query_row("SELECT content,state,parent FROM bundles WHERE host=? AND digest=? AND (parent IS NULL OR EXISTS (SELECT 1 FROM entries WHERE entries.id=bundles.parent AND entries.host=bundles.host AND body IS NOT NULL AND expires>unixepoch()))",[host,hash],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    if digest(format!("{host}:{parent:?}:{content}")) != hash {
        return Err(DENIED);
    }
    let b: Bundle = serde_json::from_str(&content).map_err(|_| DENIED)?;
    b.name()?;
    Ok((b, state))
}

pub(super) fn active(db: &Connection, host: &str, hash: &str) -> Result<Bundle> {
    let (b, state) = load(db, host, hash)?;
    if state != "active" {
        return Err(DENIED);
    }
    b.test(db, host)?;
    Ok(b)
}

fn dream(db: &Connection, host: &str) -> Result<Value> {
    let mut stale=db.prepare("SELECT id FROM entries WHERE host=? AND body IS NOT NULL AND expires<=unixepoch() LIMIT 32")?;
    let ids = stale
        .query_map([host], |r| r.get::<_, i64>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    for id in &ids {
        forget(db, host, *id)?;
    }
    let parent:Option<i64>=db.query_row("SELECT id FROM entries WHERE host=? AND episode=1 AND body IS NOT NULL AND expires>unixepoch() AND NOT EXISTS (SELECT 1 FROM bundles WHERE parent=entries.id) ORDER BY observed DESC,id DESC LIMIT 1",[host],|r|r.get(0)).optional()?;
    let proposal = if let Some(id) = parent {
        stage(db,host,Bundle{
            document:format!("---\nname: verify-host\ndescription: Verify current public state of {host} with a fresh read.\n---\nRead mock/{host} and verify against a second approved read. Stop on mismatch. No writes."),
            plugin:"read".into(),references:vec![format!("episode:{id}")],
        },Some(id))?
    } else {
        Value::Null
    };
    Ok(json!({"purged":ids.len(),"proposal":proposal}))
}

pub(super) fn manage(db: &Connection, action: &str, host: &str, args: &[&str]) -> Result<Value> {
    match (action, args) {
        ("dream", []) => dream(db, host),
        ("draft", [path]) => stage(db, host, input(Path::new(path))?, None),
        ("draft", [directory, plugin]) => {
            let dir = Path::new(directory);
            let file = dir.join("SKILL.md");
            if !file.symlink_metadata().is_ok_and(|m| m.is_file()) {
                return Err(DENIED);
            }
            let mut document = String::new();
            open_config(file)
                .and_then(|f| f.take(MAX_CONFIG_BYTES + 1).read_to_string(&mut document))
                .map_err(|_| DENIED)?;
            let bundle = Bundle {
                document,
                plugin: plugin.to_string(),
                references: Vec::new(),
            };
            if bundle.document.len() as u64 > MAX_CONFIG_BYTES
                || dir.file_name().and_then(|s| s.to_str()) != Some(bundle.name()?)
            {
                return Err(DENIED);
            }
            stage(db, host, bundle, None)
        }
        ("list", []) => {
            let mut s=db.prepare("SELECT name,id,digest,state,parent FROM bundles WHERE host=? ORDER BY id DESC LIMIT 64")?;
            let rows=s.query_map([host],|r|Ok(json!({"name":r.get::<_,String>(0)?,"version":r.get::<_,i64>(1)?,"digest":r.get::<_,String>(2)?,"state":r.get::<_,String>(3)?,"episode":r.get::<_,Option<i64>>(4)?})))?;
            Ok(json!(rows.collect::<rusqlite::Result<Vec<_>>>()?))
        }
        (_, [hash]) => {
            let (bundle, state) = load(db, host, hash)?;
            let next = match (action, state.as_str()) {
                ("show", _) => return Ok(json!(bundle)),
                ("test", "draft") => {
                    bundle.test(db, host)?;
                    "tested"
                }
                ("approve", "tested") => "approved",
                ("activate", "approved") => {
                    bundle.test(db, host)?;
                    db.execute("UPDATE bundles SET state='approved' WHERE host=? AND name=? AND state='active'",[host,bundle.name()?])?;
                    "active"
                }
                ("disable", "active") => "approved",
                ("revoke", _) => "revoked",
                _ => return Err(DENIED),
            };
            db.execute("UPDATE bundles SET state=? WHERE digest=?", [next, hash])?;
            Ok(json!({"state":next,"digest":hash}))
        }
        _ => Err(Error::InvalidArguments),
    }
}
