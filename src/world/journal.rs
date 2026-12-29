//! One bounded, atomic projection. Never hold the Core task DB during observation.
use super::*;
use rusqlite::{Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use serde_json::Value;
use std::collections::VecDeque;

const HISTORY: usize = 128;
const IO: Error = Error::Chat("world_storage");

#[derive(Default, Deserialize, Serialize)]
struct Slot {
    last: Option<Sample>,
    down_since: Option<u64>,
    incident: Option<String>,
    closed_ms: Option<u64>,
}

impl Slot {
    fn state(&self, entity: &Entity, now: u64) -> State {
        match self.last {
            None => State::Unknown,
            Some(s) if now < s.observed_ms || now - s.observed_ms >= entity.ttl_ms => State::Stale,
            Some(s) => s.state,
        }
    }

    fn apply(&mut self, next: Sample, entity: &Entity, now: u64) -> Result<bool> {
        if next.observed_ms == 0 || next.observed_ms > now {
            return Err(DENIED);
        }
        if let Some(old) = self.last {
            if next.observed_ms < old.observed_ms {
                return Err(DENIED);
            }
            if next.observed_ms == old.observed_ms {
                if next.state != old.state || next.metric != old.metric {
                    return Err(DENIED);
                }
                return Ok(false);
            }
        }
        if next.state != State::Down {
            self.down_since = None;
        } else if self.state(entity, next.observed_ms) != State::Down {
            self.down_since = Some(next.observed_ms);
        }
        self.last = Some(next);
        Ok(true)
    }
}

#[derive(Serialize, Deserialize)]
struct Event {
    id: String,
    schema_version: u8,
    source: String,
    entity: String,
    observed_ms: u64,
    received_ms: u64,
    severity: String,
    classification: String,
    correlation_id: String,
    transition: String,
    affected: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct World {
    slots: Vec<Slot>,
    events: VecDeque<Event>,
}

fn connect(path: &Path, mode: OpenFlags) -> Result<Connection> {
    owner_file(path)?;
    let flags = mode | OpenFlags::SQLITE_OPEN_NOFOLLOW;
    let db = Connection::open_with_flags(path, flags).map_err(|_| IO)?;
    db.busy_timeout(std::time::Duration::ZERO).map_err(|_| IO)?;
    db.execute_batch("PRAGMA trusted_schema=OFF;")
        .map_err(|_| IO)?;
    Ok(db)
}

pub(super) fn open(root: &Path) -> Result<Connection> {
    let path = root.join("world.sqlite3");
    match File::options()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)
    {
        Ok(_) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
        Err(_) => return Err(DENIED),
    }
    let db = connect(&path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    db.execute_batch(
        "PRAGMA secure_delete=ON;
         CREATE TABLE IF NOT EXISTS world_v1 (
           single INTEGER PRIMARY KEY CHECK(single=1), inventory TEXT NOT NULL, snapshot TEXT NOT NULL
         );",
    )
    .map_err(|_| BUSY)?;
    Ok(db)
}

fn load(db: &Connection, config: &Inventory) -> Result<(String, World)> {
    let key = serde_json::to_string(config).map_err(|_| IO)?;
    let snapshot: Option<Option<String>> = db
        .query_row(
            "SELECT CASE WHEN inventory=? AND length(snapshot)<=1048576 THEN snapshot END FROM world_v1",
            [&key],
            |r| r.get(0),
        )
        .optional()
        .map_err(|_| IO)?;
    let world: World = match snapshot {
        Some(Some(raw)) => serde_json::from_str(&raw).map_err(|_| IO)?,
        Some(None) => return Err(Error::Chat("world_inventory_changed")),
        None => World {
            slots: config.entities.iter().map(|_| Slot::default()).collect(),
            events: VecDeque::new(),
        },
    };
    if world.slots.len() != config.entities.len() || world.events.len() > HISTORY {
        return Err(IO);
    }
    Ok((key, world))
}

impl World {
    fn projection(
        &self,
        config: &Inventory,
        edges: &[Vec<usize>],
        at: u64,
    ) -> (Vec<State>, Vec<Option<usize>>) {
        let states: Vec<_> = self
            .slots
            .iter()
            .zip(&config.entities)
            .map(|(slot, e)| slot.state(e, at))
            .collect();
        let causes = graph::causes(edges, &states);
        (states, causes)
    }

    fn correlate(
        &mut self,
        db: &Connection,
        config: &Inventory,
        edges: &[Vec<usize>],
        states: &[State],
        causes: &[Option<usize>],
        now: u64,
    ) -> Result<()> {
        for (i, entity) in config.entities.iter().enumerate() {
            let slot = &self.slots[i];
            let Some(sample) = slot.last else { continue };
            let mut observed_ms = sample.observed_ms;
            let transition = match (slot.incident.is_some(), states[i], causes[i]) {
                (true, State::Up, _) => "recovered",
                (true, State::Down, Some(j)) if j != i => {
                    // A partial batch can complete the chain at an intermediate dependency.
                    let mut seen = [false; MAX_ENTITIES];
                    let mut stack = vec![i];
                    while let Some(node) = stack.pop() {
                        for &dep in &edges[node] {
                            if !seen[dep] && causes[dep] == Some(j) {
                                seen[dep] = true;
                                let failure = self.slots[dep].last.ok_or(IO)?;
                                observed_ms = observed_ms.max(failure.observed_ms);
                                stack.push(dep);
                            }
                        }
                    }
                    "merged"
                }
                (false, State::Down, Some(j)) if j == i => {
                    let elapsed = sample
                        .observed_ms
                        .saturating_sub(slot.down_since.ok_or(IO)?);
                    if elapsed < config.debounce_ms
                        || slot.closed_ms.is_some_and(|t| {
                            sample.observed_ms.saturating_sub(t) < config.cooldown_ms
                        })
                    {
                        continue;
                    }
                    "opened"
                }
                _ => continue,
            };
            let id: String = db
                .query_row("SELECT lower(hex(randomblob(16)))", [], |r| r.get(0))
                .map_err(|_| IO)?;
            let slot = &mut self.slots[i];
            let correlation_id = if transition == "opened" {
                slot.incident = Some(id.clone());
                id.clone()
            } else {
                slot.closed_ms = Some(observed_ms);
                slot.incident.take().ok_or(IO)?
            };
            let members: Vec<_> = config
                .entities
                .iter()
                .enumerate()
                .filter(|(j, _)| *j == i || causes[*j] == Some(i))
                .map(|(_, e)| e)
                .collect();
            let public = members.iter().all(|e| e.public);
            self.events.push_back(Event {
                id,
                schema_version: 1,
                source: entity.source.name().into(),
                entity: entity.id.clone(),
                observed_ms,
                received_ms: now,
                severity: if transition == "opened" {
                    "error"
                } else {
                    "info"
                }
                .into(),
                classification: if public { "public" } else { "internal" }.into(),
                correlation_id,
                transition: transition.into(),
                affected: members.iter().map(|e| e.id.clone()).collect(),
            });
            if self.events.len() > HISTORY {
                self.events.pop_front();
            }
        }
        Ok(())
    }
}

pub(crate) fn incidents(root: &Path) -> Result<Vec<Incident>> {
    let (config, edges) = inventory(root)?;
    let db = connect(
        &root.join("world.sqlite3"),
        OpenFlags::SQLITE_OPEN_READ_ONLY,
    )?;
    let (_, world) = load(&db, &config)?;
    let (_, causes) = world.projection(&config, &edges, now()?);
    let mut active = Vec::new();
    // The opening event can expire from history while its slot remains open.
    for (i, slot) in world.slots.into_iter().enumerate() {
        if causes[i] != Some(i) {
            continue;
        }
        let Some(id) = slot.incident else { continue };
        if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(IO);
        }
        active.push(Incident {
            entity: config.entities[i].id.clone(),
            id,
            observed_ms: slot.last.ok_or(IO)?.observed_ms,
        });
    }
    Ok(active)
}

pub(super) fn update(
    db: &mut Connection,
    config: &Inventory,
    edges: &[Vec<usize>],
    root: &Path,
    op: &str,
) -> Result<Value> {
    // One writer, no unbounded backlog. Readers can inspect the last committed projection.
    let mode = if op == "show" {
        TransactionBehavior::Deferred
    } else {
        TransactionBehavior::Immediate
    };
    let tx = db.transaction_with_behavior(mode).map_err(|_| BUSY)?;
    let (key, mut world) = load(&tx, config)?;
    let batch = match op {
        "sample" => sample(root, config)?,
        "ingest" => read_monitor(root, config)?,
        _ => Vec::new(),
    };
    let at = now()?;
    let mut changed = false;
    for (i, observation) in batch {
        changed |= world.slots[i].apply(observation, &config.entities[i], at)?;
    }
    let (states, causes) = world.projection(config, edges, at);
    if changed {
        world.correlate(&tx, config, edges, &states, &causes, at)?;
        let snapshot = serde_json::to_string(&world).map_err(|_| IO)?;
        if snapshot.len() > 1_048_576 {
            return Err(BUSY);
        }
        tx.execute(
            "INSERT OR REPLACE INTO world_v1 VALUES (1,?,?)",
            [&key, &snapshot],
        )
        .map_err(|_| IO)?;
    }
    tx.commit().map_err(|_| BUSY)?;
    // Never persist remote values twice. Revocation must hide them on the next view,
    // including `show`, without an extra poll or a cross-database cleanup job.
    let mut states = states;
    for (i, entity) in config.entities.iter().enumerate() {
        if let Source::Node { capability } = entity.source {
            let slot = &mut world.slots[i];
            slot.last = crate::nodes::observation(root, &entity.id, capability)
                .ok()
                .flatten()
                .map(|(observed_ms, value)| Sample {
                    observed_ms,
                    state: State::Up,
                    metric: Some(value),
                });
            states[i] = slot.state(entity, at);
        }
    }
    let entities: Vec<_> = config
        .entities
        .iter()
        .enumerate()
        .map(|(i, e)| {
            let slot = &world.slots[i];
            json!({
                "id":e.id,"source":e.source.name(),"state":states[i],"ttl_ms":e.ttl_ms,
                "depends_on":e.depends_on,"observed_ms":slot.last.map(|s| s.observed_ms),
                "expires_ms":slot.last.map(|s| s.observed_ms.saturating_add(e.ttl_ms)),
                "metric":slot.last.and_then(|s| s.metric),
                "cause":causes[i].map(|j| &config.entities[j].id),
                "correlation_id":causes[i].and_then(|j| world.slots[j].incident.as_ref())
            })
        })
        .collect();
    Ok(json!({"as_of_ms":at,"entities":entities,"events":world.events}))
}

pub(super) fn remember(
    db: &mut Connection,
    config: &Inventory,
    root: &Path,
    id: &str,
) -> Result<i64> {
    let (_, world) = load(db, config)?;
    let event = world.events.iter().find(|e| e.id == id).ok_or(DENIED)?;
    if event.transition != "opened" || event.classification != "public" {
        return Err(DENIED);
    }
    crate::memory::outage(root, &event.entity, &event.id, event.observed_ms)
}
