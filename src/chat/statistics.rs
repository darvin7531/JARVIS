//! Keep only reservation IDs and counters. Resolve task outcomes from Core at read time.
use super::profile::{self, Calibration, STORAGE};
use super::{Config, Model, Role};
use crate::provider::Usage;
use rusqlite::{params, Connection, OpenFlags};
use serde_json::{json, Value};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

pub(super) fn cost(c: &Calibration, usage: Option<(u64, u64)>) -> Option<f64> {
    let (input, output) = usage?;
    let t = c.tariff.as_ref()?;
    Some((input as f64 * t.input_usd_per_million + output as f64 * t.output_usd_per_million) / 1e6)
}

pub(super) fn record(
    config: &Config,
    model: &Model,
    role: Role,
    reservation: i64,
    started: Instant,
    usage: Option<&Usage>,
    ok: bool,
) -> Result<(), &'static str> {
    let c = profile::calibration(model)?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| STORAGE)?;
    let elapsed = started.elapsed();
    let usage = usage.map(|u| (u.input_tokens, u.output_tokens));
    let db = profile::open(config, false)?;
    db.execute(
        "INSERT INTO calls(reservation,run,role,started_ms,latency_ms,ok,input,output,usd)
         VALUES (?,?,?,?,?,?,?,?,?)",
        params![
            reservation,
            c.run,
            json!(role).as_str(),
            now.saturating_sub(elapsed).as_millis() as i64,
            elapsed.as_millis() as i64,
            ok,
            usage.map(|u| u.0 as i64),
            usage.map(|u| u.1 as i64),
            cost(c, usage),
        ],
    )
    .map_err(|_| STORAGE)?;
    Ok(())
}

pub(super) fn summary(config: &Config, model: &Model) -> Result<Value, &'static str> {
    let active = profile::active(config, model)?;
    let run = active["run"].as_i64().ok_or(STORAGE)?;
    let root = &config.budget.as_ref().ok_or("invalid_config")?.workspace;
    let db = Connection::open_with_flags(
        root.join("jarvis.sqlite3"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| STORAGE)?;
    let path = root.join("model.sqlite3");
    db.execute(
        "ATTACH DATABASE ? AS observations",
        [path.to_str().ok_or(STORAGE)?],
    )
    .map_err(|_| STORAGE)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA temp_store=MEMORY; PRAGMA query_only=ON;")
        .map_err(|_| STORAGE)?;
    let text: String = db
        .query_row(SUMMARY, [run], |r| r.get(0))
        .map_err(|_| STORAGE)?;
    let groups: Value = serde_json::from_str(&text).map_err(|_| STORAGE)?;
    Ok(
        json!({"model":model.name,"tier":model.tier,"run":run,"fingerprint":active["fingerprint"],
        "groups":groups,"cache_tokens":null,"peak_ram_bytes":null,"peak_vram_bytes":null}),
    )
}

pub(crate) fn scheduled_stats(root: &std::path::Path, model: &str) -> Result<Value, &'static str> {
    use std::os::unix::fs::MetadataExt;

    let path = root.join("models.json");
    let file = crate::world::owner_file(&path).map_err(|_| "invalid_config")?;
    if file.metadata().map_err(|_| "invalid_config")?.mode() & 0o7777 != 0o600 {
        return Err("invalid_config");
    }
    let config = super::read_config(file)?;
    if !config.budget_is_in(root) {
        return Err("invalid_config");
    }
    let mut matching = config.models.iter().filter(|m| m.name == model);
    let selected = matching.next().ok_or("model_unavailable")?;
    if matching.next().is_some() || model.is_empty() {
        return Err("model_unavailable");
    }
    if selected.port == 0
        || super::tier(&selected.tier).is_none()
        || selected
            .capabilities
            .iter()
            .any(|c| super::capability(c).is_none())
    {
        return Err("invalid_config");
    }
    let report = summary(&config, selected)?;
    let groups = report["groups"].as_array().ok_or(STORAGE)?;
    // Role and peak are the only fields that can carry raw text from the sidecar.
    for group in groups {
        serde_json::from_value::<Role>(group["role"].clone()).map_err(|_| STORAGE)?;
        if !group["core_peak_kib"].is_null() && !group["core_peak_kib"].is_u64() {
            return Err(STORAGE);
        }
    }
    Ok(json!({"groups":groups}))
}

// A role participates once per revision. Include all inference for that revision in
// its cost, including failed attempts and reviewers. Groups therefore overlap.
const SUMMARY: &str = "
WITH peaks AS (
    SELECT json_extract(sample,'$.reservation') AS reservation,
           max(json_extract(sample,'$.core_peak_kib')) AS peak
    FROM observations.context_log GROUP BY 1
), ledger AS (
    SELECT b.id, b.task_id, b.revision, b.pending, b.tokens, json_extract(r.report,'$.tier') AS tier,
           c.run, c.role, c.started_ms, c.latency_ms, c.ok, c.input, c.output, c.usd, p.peak
    FROM inference_budget b LEFT JOIN observations.calls c ON c.reservation=b.id
    LEFT JOIN peaks p ON p.reservation=b.id
    LEFT JOIN observations.runs r ON r.id=c.run WHERE b.id>=0
), attempts AS (
    SELECT *, lag(tier) OVER (PARTITION BY task_id,revision ORDER BY id) AS prior FROM ledger
), cohort AS (
    SELECT role, task_id, revision, CASE WHEN task_id IS NULL THEN id END AS standalone,
           count(*) AS calls, sum(NOT ok) AS errors, sum(input) AS input, sum(output) AS output,
           sum(input IS NULL) AS missing, sum(latency_ms) AS latency, max(peak) AS peak
    FROM ledger WHERE run=?1 GROUP BY role,task_id,revision,standalone
), tasks_used AS (
    SELECT task_id, revision, min(started_ms) AS start, sum(tokens) AS tokens,
           sum(usd) AS usd, sum(usd IS NULL) AS unpriced, sum(pending) AS pending,
           sum(input IS NULL OR input+output!=tokens) AS incomplete,
           sum(coalesce(tier>prior,0)) AS escalations
    FROM attempts WHERE task_id IS NOT NULL GROUP BY task_id,revision
), reworks AS (
    SELECT task_id, revision, count(*) AS retries FROM events WHERE CASE WHEN json_valid(event) THEN
        json_extract(event,'$.type')='checkpoint' AND json_extract(event,'$.status')='rework_requested' END
    GROUP BY task_id,revision
), outcomes AS (
    SELECT c.*, t.tokens, t.usd, t.unpriced, t.incomplete, t.start, t.escalations,
           CASE WHEN a.task_id IS NOT NULL THEN coalesce(w.retries,0) END AS retries,
           CASE WHEN c.task_id IS NULL THEN 'standalone' ELSE 'agent' END AS class,
           CASE WHEN a.terminal=1 AND a.pending=0 AND t.pending=0 THEN
              json_extract(e.event,'$.status') END AS status,
           CAST(unixepoch(e.occurred_at,'subsec')*1000 AS INTEGER) AS finish,
           a.failures
    FROM cohort c LEFT JOIN tasks_used t USING(task_id,revision)
    LEFT JOIN agent_runtime a ON a.task_id=c.task_id AND a.revision=c.revision
    LEFT JOIN reworks w ON w.task_id=c.task_id AND w.revision=c.revision
    LEFT JOIN events e ON e.id=(SELECT max(id) FROM events
       WHERE task_id=c.task_id AND revision=c.revision AND CASE WHEN json_valid(event) THEN
          json_extract(event,'$.type')='checkpoint' AND json_extract(event,'$.status')
          IN ('verified','verification_failed','denied_or_failed') END)
), totals AS (
    SELECT role, class, count(*) AS n, sum(calls) AS calls, sum(errors) AS errors, max(peak) AS peak,
           sum(status IS 'verified') AS verified, sum(status IS NULL) AS unfinished,
           sum(status IS 'denied_or_failed') AS denied, sum(failures) AS failures,
           sum(retries) AS retries, CASE WHEN sum(incomplete)=0 THEN sum(escalations) END AS escalations,
           sum(input) AS input, sum(output) AS output, sum(missing) AS missing, sum(latency) AS latency,
           CASE WHEN sum(incomplete)=0 THEN sum(tokens) END AS tokens,
           CASE WHEN sum(incomplete)=0 AND sum(unpriced)=0 THEN sum(usd) END AS usd,
           avg(CASE WHEN status='verified' AND finish>=start THEN finish-start END) AS verified_ms
    FROM outcomes GROUP BY role,class ORDER BY role,class
)
SELECT json_group_array(json_object(
    'role',role,'class',class,'samples',n,'calls',calls,'errors',errors,'core_peak_kib',peak,
    'verified',verified,'unfinished',unfinished,'denied_or_failed',denied,'agent_failures',failures,
    'verified_fraction',1.0*verified/nullif(n-unfinished,0),
    'input_tokens',input,'output_tokens',output,'missing_usage',missing,'latency_ms',latency,
    'mean_ms_to_verified',verified_ms,'tokens_per_verified',1.0*tokens/nullif(verified,0),
    'usd_per_verified',usd/nullif(verified,0),'retries',retries,'escalations',escalations)) FROM totals";

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn scheduled_report_requires_private_local_config_and_only_exposes_groups() {
        let root = std::env::temp_dir().join(format!("scheduled-stats-{}", std::process::id()));
        let mut store = jarvis::storage::SqliteStore::create(&root).unwrap();
        let id = store.reserve_tokens(1000, 100).unwrap().unwrap();
        store.settle_tokens(id, 12).unwrap();
        let config: Config = serde_json::from_value(json!({
            "models":[{"name":"small","tier":"t1","port":1,"trusted_local":true,
                "trusted_no_truncation":true,"allowed_data":["public"],"capabilities":["text"],
                "roles":["conversation"],"context":{"window_tokens":1024,"template_tokens":32},
                "calibration":{"revision":"r1","backend":"private-backend","template":"v1",
                    "quantization":"q4","mode":"structured_json","run":1}}],
            "budget":{"workspace":root,"max_input_tokens":512,"limit_tokens":1000}
        }))
        .unwrap();
        let db = profile::open(&config, true).unwrap();
        let evidence = json!({"suite":profile::SUITE,
            "fingerprint":profile::fingerprint(&config, &config.models[0], false)});
        db.execute("INSERT INTO runs VALUES(1,?)", [evidence.to_string()])
            .unwrap();
        db.execute_batch("CREATE TABLE context_log(id INTEGER PRIMARY KEY, sample TEXT NOT NULL)")
            .unwrap();
        db.execute(
            "INSERT INTO calls VALUES(?,1,'conversation',1,5,1,10,2,NULL)",
            [id],
        )
        .unwrap();
        let path = root.join("models.json");
        fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let report = scheduled_stats(&root, "small").unwrap();
        assert_eq!(report["groups"][0]["calls"], 1);
        assert_eq!(report["groups"][0]["input_tokens"], 10);
        assert_eq!(report.as_object().unwrap().len(), 1);
        assert!(!report.to_string().contains("private-backend"));
        // Old databases could record the first call after a restore as ID 0.
        Connection::open(root.join("jarvis.sqlite3"))
            .unwrap()
            .execute("UPDATE inference_budget SET id=0 WHERE id=?", [id])
            .unwrap();
        db.execute("UPDATE calls SET reservation=0", []).unwrap();
        assert_eq!(scheduled_stats(&root, "small").unwrap(), report);
        assert!(scheduled_stats(&root, "other").is_err());
        let other = root.join("other");
        fs::create_dir(&other).unwrap();
        fs::copy(&path, other.join("models.json")).unwrap();
        assert!(scheduled_stats(&other, "small").is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(scheduled_stats(&root, "small").is_err());
        fs::set_permissions(path, fs::Permissions::from_mode(0o600)).unwrap();
        db.execute("UPDATE calls SET role='bad'", []).unwrap();
        assert!(scheduled_stats(&root, "small").is_err());
        drop(db);
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }
}
