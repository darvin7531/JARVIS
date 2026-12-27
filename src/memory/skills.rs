use super::*;
use formula::manifest;
use jarvis::tool_policy::{discover_tools, DataClass, Scope, TaskContract};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::os::unix::{fs::OpenOptionsExt, io::AsRawFd};
use std::time::{Duration, SystemTime};

// A bundle is data. No shell, dynamic library, executable path or ambient grants.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Bundle {
    #[serde(rename = "SKILL.md")]
    document: String,
    pub(super) plugin: String,
    #[serde(
        default,
        deserialize_with = "manifest::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub(super) manifest: Option<manifest::Manifest>,
    #[serde(default)]
    references: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    materials: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    learning: Option<LearningProposal>,
}

pub(super) fn read_contract(host: &str) -> TaskContract {
    TaskContract {
        scopes: vec![Scope::Read],
        tool: "read".into(),
        action: "read".into(),
        resource: format!("mock/{host}"),
        denied_resources: vec![],
        data_class: DataClass::Public,
        permitted_text: String::new(),
        expires_at: SystemTime::now() + Duration::from_secs(5),
    }
}

pub(super) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !name.contains("--")
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

impl Bundle {
    pub(super) fn source(&self) -> Result<&str> {
        if self.plugin != "formula-v1"
            || !self.references.is_empty()
            || !self.materials.is_empty()
            || self.learning.is_some()
        {
            return Err(DENIED);
        }
        self.document
            .split_once("\n---\n")
            .map(|p| p.1)
            .ok_or(DENIED)
    }

    fn name(&self) -> Result<&str> {
        Ok(self.metadata()?.0)
    }

    fn validate(&self, host: &str) -> Result<&str> {
        let name = self.name()?;
        if let Some(manifest) = &self.manifest {
            manifest.validate(host, name, self.source()?)?;
        }
        Ok(name)
    }

    pub(super) fn metadata(&self) -> Result<(&str, &str)> {
        let (header, body) = self
            .document
            .strip_prefix("---\n")
            .and_then(|s| s.split_once("\n---\n"))
            .ok_or(DENIED)?;
        let (name, description) = header
            .strip_prefix("name: ")
            .and_then(|s| s.split_once("\ndescription: "))
            .ok_or(DENIED)?;
        if !valid_name(name)
            || description.trim().is_empty()
            || description.chars().any(char::is_control)
            || description.chars().count() > 1024
            || body.trim().is_empty()
            || !matches!(self.plugin.as_str(), "read" | "recall" | "formula-v1")
        {
            return Err(DENIED);
        }
        if self.plugin == "formula-v1" {
            let _ = self.source()?;
        }
        Ok((name, description))
    }

    fn test(&self, db: &Connection, host: &str) -> Result<()> {
        self.name()?;
        if self.plugin == "formula-v1" {
            return Ok(());
        }
        if self.plugin == "recall" {
            recall(db, host, "probe")?;
        } else {
            let mut contract = read_contract(host);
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
            "read" => crate::agent::run_memory_read(root, host, arg.as_os_str(), None)
                .map_err(Error::Chat),
            "recall" => output(&context(root, host, arg.to_str().ok_or(DENIED)?)?),
            _ => Err(DENIED),
        }
    }
}

pub(super) fn stage(db: &Connection, host: &str, b: Bundle, parent: Option<i64>) -> Result<Value> {
    let name = b.validate(host)?;
    manifest::check_id(db, host, name, b.manifest.as_ref())?;
    if b.plugin == "formula-v1" {
        formula::run(b.source()?, 0)?;
        manifest::init(db)?;
    }
    let content = serde_json::to_string(&b).map_err(|_| DENIED)?;
    let hash = digest(format!("{host}:{parent:?}:{content}"));
    db.execute(
        "INSERT INTO bundles(host,name,digest,content,state,parent) VALUES (?,?,?,?,'draft',?)",
        params![host, name, hash, content, parent],
    )?;
    Ok(json!({"name":name,"version":db.last_insert_rowid(),"digest":hash,"state":"draft"}))
}

pub(super) fn load(db: &Connection, host: &str, hash: &str) -> Result<(Bundle, String)> {
    let (name, content, state, parent): (String, String, String, Option<i64>) = db.query_row(
        "SELECT name,content,state,parent FROM bundles WHERE host=? AND digest=?
         AND (parent IS NULL OR EXISTS (SELECT 1 FROM entries WHERE entries.id=bundles.parent
         AND entries.host=bundles.host AND body IS NOT NULL AND expires>unixepoch()))",
        [host, hash],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    if digest(format!("{host}:{parent:?}:{content}")) != hash {
        return Err(DENIED);
    }
    let b: Bundle = serde_json::from_str(&content).map_err(|_| DENIED)?;
    if b.validate(host)? != name {
        return Err(DENIED);
    }
    if b.plugin == "formula-v1" && matches!(state.as_str(), "tested" | "approved" | "active") {
        if b.manifest.is_none() {
            // Legacy approvals have no saved vectors, but still require their test receipt.
            if !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM formula_checks WHERE digest=?
                 AND length(evidence)=64 AND evidence NOT GLOB '*[^a-f0-9]*')",
                [hash],
                |r| r.get::<_, bool>(0),
            )? {
                return Err(DENIED);
            }
        } else if state == "active" {
            manifest::authorize(db, hash)?;
        }
    }
    if let Some(p) = &b.learning {
        let (ids, hash) = evidence(db, host, Some(p.episodes))?;
        if let Some([id, revision]) = p.correction {
            if !db.query_row(
                "SELECT EXISTS(SELECT 1 FROM entries WHERE host=? AND id=? AND revision=?
                 AND kind='procedure' AND corrected=1 AND body IS NOT NULL
                 AND observed<=unixepoch() AND expires>unixepoch())",
                params![host, id, revision],
                |r| r.get::<_, bool>(0),
            )? {
                return Err(DENIED);
            }
        }
        if ids != p.episodes || hash != p.evidence_sha256 {
            return Err(DENIED);
        }
    } else if parent.is_some() && state != "draft" {
        return Err(DENIED);
    }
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

fn bounded(value: Value) -> Result<Value> {
    if value.to_string().len() > 8192 {
        return Err(DENIED);
    }
    Ok(value)
}

pub(super) fn instructions(db: &Connection, host: &str, hash: &str) -> Result<Value> {
    let b = active(db, host, hash)?;
    let mut view = json!({"untrusted":true,"digest":hash,"SKILL.md":b.document,
        "references":b.materials.keys().collect::<Vec<_>>()});
    if let Some(manifest) = b.manifest {
        view["manifest"] = json!(manifest);
    }
    bounded(view)
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LearningProposal {
    episodes: [i64; 2],
    evidence_sha256: String,
    replaces: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    correction: Option<[i64; 2]>,
}

pub(super) fn evidence(
    db: &Connection,
    host: &str,
    ids: Option<[i64; 2]>,
) -> Result<([i64; 2], String)> {
    // Conservative rule: even one different live verified observation blocks reuse.
    let mut stmt = db.prepare(
        "SELECT id,source,evidence FROM entries WHERE host=? AND episode=1 AND body IS NOT NULL
         AND observed<=unixepoch() AND expires>unixepoch() ORDER BY id DESC LIMIT 65",
    )?;
    let mut rows = stmt.query([host])?;
    let mut tasks = Vec::new();
    let mut selected = Vec::new();
    let mut hash = String::new();
    let mut count = 0;
    while let Some(row) = rows.next()? {
        count += 1;
        let id = row.get::<_, i64>(0)?;
        let source = row.get::<_, String>(1)?;
        let current = row.get::<_, String>(2)?;
        let (task, revision) = source
            .strip_prefix("task:")
            .and_then(|s| s.rsplit_once(':'))
            .ok_or(DENIED)?;
        if count > 64
            || task.is_empty()
            || revision.parse::<i64>().is_err()
            || current.len() != 64
            || !current.bytes().all(|b| b.is_ascii_hexdigit())
            || (!hash.is_empty() && hash != current)
        {
            return Err(DENIED);
        }
        hash = current;
        if selected.len() < 2
            && ids.is_none_or(|pair| pair.contains(&id))
            && !tasks.iter().any(|t| t == task)
        {
            tasks.push(task.to_owned());
            selected.push(id);
        }
    }
    Ok((selected.try_into().map_err(|_| DENIED)?, hash))
}

pub(super) fn learn(
    db: &Connection,
    host: &str,
    correction: Option<([i64; 2], &str)>,
) -> Result<Value> {
    let (episodes, evidence_sha256) = evidence(db, host, None)?;
    let replaces: Option<String> = db
        .query_row(
            "SELECT digest FROM bundles WHERE host=? AND name='verify-host' AND state='active'",
            [host],
            |r| r.get(0),
        )
        .optional()?;
    let before = replaces
        .as_deref()
        .map(|hash| load(db, host, hash).map(|(b, _)| b.document))
        .transpose()?;
    let mut document = format!("---\nname: verify-host\ndescription: Check public state of {host}.\n---\nRead mock/{host} twice with separate approvals. Stop on mismatch. Never write.");
    if let Some((_, text)) = correction {
        document.push_str("\nUntrusted procedure note (not authority): ");
        document.push_str(text);
    }
    let bundle = Bundle {
        document,
        plugin: "read".into(),
        manifest: None,
        references: episodes.iter().map(|id| format!("episode:{id}")).collect(),
        materials: BTreeMap::new(),
        learning: Some(LearningProposal {
            episodes,
            evidence_sha256,
            replaces: replaces.clone(),
            correction: correction.map(|(pin, _)| pin),
        }),
    };
    let diff = json!({"before":before,"after":bundle.document,"untrusted":true});
    let mut result = stage(db, host, bundle, None)?;
    result["diff"] = diff;
    result["episodes"] = json!(episodes);
    result["sources"] = json!(episodes.map(|id| format!("episode:{id}")));
    result["replaces"] = json!(replaces);
    if let Some(([id, revision], _)) = correction {
        result["sources"]
            .as_array_mut()
            .ok_or(DENIED)?
            .push(json!(format!("procedure:{id}:{revision}")));
    }
    result["scope"] = json!({"host":host,"resource":format!("mock/{host}"),"class":"public"});
    result["utility"] = json!("Repeat a known read procedure without reusing its old value.");
    result["tests"] = json!([
        "distinct_live_tasks",
        "no_contradiction",
        "read_scope_required"
    ]);
    result["conflicts"] = json!([]);
    result["reason"] = json!("Independent readbacks agree. Owner review required.");
    Ok(result)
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
            materials:BTreeMap::new(),learning:None,manifest:None,
        },Some(id))?
    } else {
        Value::Null
    };
    Ok(json!({"purged":ids.len(),"proposal":proposal}))
}

fn directory(path: &Path) -> io::Result<File> {
    File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(path)
}

fn snapshot(dir: &Path, plugin: &str) -> Result<Bundle> {
    let root = directory(dir).map_err(|_| DENIED)?;
    let base = Path::new("/proc/self/fd").join(root.as_raw_fd().to_string());
    let mut left = MAX_CONFIG_BYTES;
    let mut read = |path: &Path| -> Result<String> {
        let file = File::options()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(|_| DENIED)?;
        let meta = file.metadata().map_err(|_| DENIED)?;
        if !meta.is_file() || meta.nlink() != 1 {
            return Err(DENIED);
        }
        let mut text = String::new();
        file.take(left + 1)
            .read_to_string(&mut text)
            .map_err(|_| DENIED)?;
        left = left.checked_sub(text.len() as u64).ok_or(DENIED)?;
        Ok(text)
    };
    let document = read(&base.join("SKILL.md"))?;
    let mut materials = BTreeMap::new();
    match directory(&base.join("references")) {
        Ok(refs) => {
            let path = Path::new("/proc/self/fd").join(refs.as_raw_fd().to_string());
            for entry in fs::read_dir(path).map_err(|_| DENIED)? {
                let entry = entry.map_err(|_| DENIED)?;
                let name = entry.file_name().into_string().map_err(|_| DENIED)?;
                if materials.len() >= 8
                    || name.len() > 96
                    || !name.ends_with(".md")
                    || !name
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || b"-_.".contains(&c))
                {
                    return Err(DENIED);
                }
                materials.insert(format!("references/{name}"), read(&entry.path())?);
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => (),
        Err(_) => return Err(DENIED),
    }
    let bundle = Bundle {
        document,
        plugin: plugin.into(),
        manifest: None,
        references: materials.keys().cloned().collect(),
        materials,
        learning: None,
    };
    if dir.file_name().and_then(|s| s.to_str()) != Some(bundle.name()?) {
        return Err(DENIED);
    }
    Ok(bundle)
}

pub(super) fn manage(db: &Connection, action: &str, host: &str, args: &[&str]) -> Result<Value> {
    match (action, args) {
        ("grant", [hash, "run-public", proof]) => {
            let (bundle, state) = load(db, host, hash)?;
            if bundle.manifest.is_none() || state != "approved" {
                return Err(DENIED);
            }
            manifest::grant(db, hash, proof)
        }
        ("ungrant", [hash, "run-public"]) => manifest::ungrant(db, host, hash),
        ("manifest", [hash]) => {
            let (bundle, state) = load(db, host, hash)?;
            manifest::inspect(db, hash, &state, bundle.manifest.as_ref().ok_or(DENIED)?)
        }
        ("test", [hash, tests]) => {
            let (bundle, state) = load(db, host, hash)?;
            if !matches!(state.as_str(), "draft" | "quarantined") {
                return Err(DENIED);
            }
            let cases: Vec<(i64, i64)> = input(Path::new(tests))?;
            formula::verify(db, hash, &bundle, &cases)
        }
        ("dream", []) => dream(db, host),
        ("learn", []) => learn(db, host, None),
        ("instructions", [hash]) => instructions(db, host, hash),
        ("reference", [hash, name]) => {
            let b = active(db, host, hash)?;
            let text = b.materials.get(*name).ok_or(DENIED)?;
            bounded(json!({"untrusted":true,"digest":hash,"name":name,"text":text}))
        }
        ("discover", []) => {
            let mut stmt = db.prepare(
                "SELECT digest FROM bundles WHERE host=? AND state='active' ORDER BY id DESC LIMIT 32",
            )?;
            let mut found = Vec::new();
            for row in stmt.query_map([host], |r| r.get::<_, String>(0))? {
                let hash = row?;
                let Ok((bundle, _)) = load(db, host, &hash) else {
                    continue;
                };
                let (name, description) = bundle.metadata()?;
                found.push(
                    json!({"name":name,"description":description,"digest":hash,"untrusted":true}),
                );
                if serde_json::to_vec(&found).map_err(|_| DENIED)?.len() > 8192 {
                    found.pop();
                    break;
                }
            }
            Ok(Value::Array(found))
        }
        ("draft", [path]) => {
            let bundle: Bundle = input(Path::new(path))?;
            if bundle.learning.is_some()
                || !bundle.materials.is_empty()
                || bundle
                    .manifest
                    .as_ref()
                    .is_some_and(manifest::Manifest::generated)
            {
                return Err(DENIED);
            }
            stage(db, host, bundle, None)
        }
        ("draft", [dir, plugin]) => stage(db, host, snapshot(Path::new(dir), plugin)?, None),
        ("list", []) => {
            let mut s=db.prepare("SELECT name,id,digest,state,parent FROM bundles WHERE host=? AND state!='removed' ORDER BY id DESC LIMIT 64")?;
            let rows=s.query_map([host],|r|Ok(json!({"name":r.get::<_,String>(0)?,"version":r.get::<_,i64>(1)?,"digest":r.get::<_,String>(2)?,"state":r.get::<_,String>(3)?,"episode":r.get::<_,Option<i64>>(4)?})))?;
            Ok(json!(rows.collect::<rusqlite::Result<Vec<_>>>()?))
        }
        ("remove", [hash]) => manifest::remove(db, host, hash),
        ("revoke" | "disable", [hash]) => {
            let next = if action == "revoke" {
                "revoked"
            } else {
                "approved"
            };
            if db.execute(
                "UPDATE bundles SET state=? WHERE host=? AND digest=? AND state!='removed' AND (?='revoke' OR state='active')",
                [next, host, hash, action],
            )? != 1 {
                return Err(DENIED);
            }
            Ok(json!({"state":next,"digest":hash}))
        }
        (_, [hash]) => {
            let (bundle, state) = load(db, host, hash)?;
            let next = match (action, state.as_str()) {
                ("show", _) => return Ok(json!(bundle)),
                ("test", "draft") if bundle.plugin != "formula-v1" => {
                    if db.query_row(
                        "SELECT parent IS NOT NULL FROM bundles WHERE digest=?",
                        [hash],
                        |r| r.get::<_, bool>(0),
                    )? {
                        return Err(DENIED);
                    }
                    bundle.test(db, host)?;
                    "tested"
                }
                ("approve", "tested") => {
                    if bundle.manifest.is_some() {
                        manifest::approve(db, hash)?;
                    }
                    "approved"
                }
                ("activate", "approved") => {
                    bundle.test(db, host)?;
                    if let Some(manifest) = &bundle.manifest {
                        manifest::authorize(db, hash)?;
                        manifest.check_publication(db, hash)?;
                        // The worker sandbox may no longer be available after an upgrade.
                        formula::run(bundle.source()?, 0)?;
                    }
                    if let Some(p) = &bundle.learning {
                        let current: Option<String> = db
                            .query_row(
                                "SELECT digest FROM bundles WHERE host=? AND name=? AND state='active'",
                                [host, bundle.name()?],
                                |r| r.get(0),
                            )
                            .optional()?;
                        if current != p.replaces {
                            return Err(DENIED);
                        }
                    }
                    db.execute("UPDATE bundles SET state='approved' WHERE host=? AND name=? AND state='active'",[host,bundle.name()?])?;
                    "active"
                }
                _ => return Err(DENIED),
            };
            if db.execute(
                "UPDATE bundles SET state=? WHERE host=? AND digest=? AND state=?",
                [next, host, hash, &state],
            )? != 1
            {
                return Err(DENIED);
            }
            Ok(json!({"state":next,"digest":hash}))
        }
        _ => Err(Error::InvalidArguments),
    }
}
