//! Owner-only health observations. No model, task creation or actuator.
mod graph;
mod journal;
mod probe;

use crate::Error;
pub(crate) use journal::incidents;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::ffi::OsString;
use std::fs::File;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

type Result<T> = std::result::Result<T, Error>;
const DENIED: Error = Error::Chat("world_denied");
const BUSY: Error = Error::Chat("world_busy");
const MAX_ENTITIES: usize = 64;

pub(crate) fn available_kib() -> Option<u64> {
    probe::linux().metric
}

pub(crate) struct Incident {
    pub(crate) entity: String,
    pub(crate) id: String,
    pub(crate) observed_ms: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Source {
    Linux {},
    Http {
        port: u16,
    },
    Monitor {},
    Node {
        capability: crate::nodes::Capability,
    },
    Docker {},
    Pve {},
}

impl Source {
    fn name(self) -> &'static str {
        match self {
            Self::Linux {} => "linux",
            Self::Http { .. } => "http",
            Self::Monitor {} => "monitor",
            Self::Node { .. } => "node",
            Self::Docker {} => "docker",
            Self::Pve {} => "pve",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum State {
    Up,
    Down,
    Unknown,
    Stale,
}

struct Reading {
    state: State,
    metric: Option<u64>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Entity {
    id: String,
    source: Source,
    ttl_ms: u64,
    #[serde(default)]
    depends_on: Vec<String>,
    #[serde(default)]
    public: bool,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Inventory {
    entities: Vec<Entity>,
    #[serde(default)]
    debounce_ms: u64,
    #[serde(default)]
    cooldown_ms: u64,
}

impl Inventory {
    fn index(&self, id: &str) -> Result<usize> {
        self.entities
            .binary_search_by(|e| e.id.as_str().cmp(id))
            .map_err(|_| DENIED)
    }

    fn validate(&mut self) -> Result<Vec<Vec<usize>>> {
        if self.entities.is_empty() || self.entities.len() > MAX_ENTITIES {
            return Err(BUSY);
        }
        self.entities.sort_by(|a, b| a.id.cmp(&b.id));
        let mut edges = Vec::new();
        for (i, entity) in self.entities.iter().enumerate() {
            if entity.id.is_empty()
                || entity.id.len() > 48
                || !entity
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b))
                || self.index(&entity.id)? != i
                || !(1..=86_400_000).contains(&entity.ttl_ms)
                || self.debounce_ms.max(self.cooldown_ms) >= entity.ttl_ms
                || matches!(entity.source, Source::Http { port: 0..=1023 })
                || entity.depends_on.len() >= MAX_ENTITIES
            {
                return Err(DENIED);
            }
            edges.push(
                entity
                    .depends_on
                    .iter()
                    .map(|id| self.index(id))
                    .collect::<Result<Vec<_>>>()?,
            );
        }
        graph::validate(&edges).then_some(edges).ok_or(DENIED)
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Sample {
    observed_ms: u64,
    state: State,
    metric: Option<u64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    id: String,
    observed_ms: u64,
    state: State,
    metric: Option<u64>,
}

fn now() -> Result<u64> {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .map_err(|_| DENIED)
}

pub(super) fn owner_file(path: &Path) -> Result<File> {
    let file = File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(path)
        .map_err(|_| DENIED)?;
    let m = file.metadata().map_err(|_| DENIED)?;
    if !m.is_file()
        || m.nlink() != 1
        || m.uid() != unsafe { libc::geteuid() }
        || m.mode() & 0o077 != 0
    {
        return Err(DENIED);
    }
    Ok(file)
}

fn input<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let mut bytes = Vec::new();
    owner_file(path)?
        .take(crate::MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| DENIED)?;
    if bytes.len() as u64 > crate::MAX_CONFIG_BYTES {
        return Err(BUSY);
    }
    serde_json::from_slice(&bytes).map_err(|_| DENIED)
}

fn read_monitor(root: &Path, config: &Inventory) -> Result<Vec<(usize, Sample)>> {
    let records: Vec<Input> = input(&root.join("monitor.json"))?;
    if records.is_empty() || records.len() > MAX_ENTITIES {
        return Err(BUSY);
    }
    let mut seen = [false; MAX_ENTITIES];
    let mut batch = Vec::new();
    for record in records {
        let i = config.index(&record.id)?;
        if seen[i]
            || !matches!(config.entities[i].source, Source::Monitor {})
            || record.state == State::Stale
        {
            return Err(DENIED);
        }
        seen[i] = true;
        batch.push((
            i,
            Sample {
                state: record.state,
                observed_ms: record.observed_ms,
                metric: record.metric,
            },
        ));
    }
    Ok(batch)
}

fn sample(root: &Path, config: &Inventory) -> Result<Vec<(usize, Sample)>> {
    let mut batch = Vec::new();
    for (i, entity) in config.entities.iter().enumerate() {
        let reading = match entity.source {
            Source::Monitor {} | Source::Node { .. } => continue,
            Source::Linux {} => probe::linux(),
            Source::Http { port } => probe::http(port),
            Source::Docker {} | Source::Pve {} => {
                let ready =
                    crate::diagnostics::watch(root, matches!(entity.source, Source::Docker {}))?;
                Reading {
                    state: match ready {
                        Some(true) => State::Up,
                        Some(false) => State::Down,
                        None => State::Unknown,
                    },
                    metric: None,
                }
            }
        };
        batch.push((
            i,
            Sample {
                observed_ms: now()?,
                state: reading.state,
                metric: reading.metric,
            },
        ));
    }
    Ok(batch)
}

fn inventory(root: &Path) -> Result<(Inventory, Vec<Vec<usize>>)> {
    let meta = root.symlink_metadata().map_err(|_| DENIED)?;
    if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
        return Err(DENIED);
    }
    let mut config: Inventory = input(&root.join("world.json"))?;
    let edges = config.validate()?;
    Ok((config, edges))
}

pub(crate) fn run(args: Vec<OsString>) -> Result<()> {
    let [action, dir, tail @ ..] = args.as_slice() else {
        return Err(Error::InvalidArguments);
    };
    let root = Path::new(dir);
    let (config, edges) = inventory(root)?;
    let mut db = journal::open(root)?;
    let output = match (action.to_str(), tail) {
        (Some("remember"), [id]) => {
            let id = id.to_str().ok_or(DENIED)?;
            let note = journal::remember(&mut db, &config, root, id)?;
            json!({"note":note})
        }
        (Some(op @ ("sample" | "ingest" | "show")), []) => {
            journal::update(&mut db, &config, &edges, root, op)?
        }
        _ => return Err(Error::InvalidArguments),
    };
    writeln!(std::io::stdout().lock(), "{output}").map_err(|_| Error::OutputFailed)
}
