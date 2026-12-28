//! A single reviewed request, no redirect, retry, fallback or executable response.
use super::*;
use jarvis::secret_store::{CredentialRef, Secret, SecretStore};
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::process::{Command, Stdio};

const WINDOW: u64 = 4096;
const OUTPUT: u64 = 256;

#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Grant {
    task: String,
    revision: i64,
    session: String,
    child: String,
    request: String,
    transport: Transport<String>,
    model: String,
    token_limit: u64,
    max_calls: u8,
    microusd_per_token: u64,
    max_microusd: u64,
    expires: i64,
}

#[derive(Deserialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Transport<T> {
    Fixture(u16),
    Openai(T),
}

fn permit(root: &Path) -> Result<Grant> {
    match root.join("local-only").symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        _ => return Err(BLOCK),
    }
    let file = std::fs::File::options()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(root.join("egress.json"))
        .map_err(|_| BLOCK)?;
    let meta = file.metadata().map_err(|_| BLOCK)?;
    if !meta.is_file()
        || meta.nlink() != 1
        || meta.uid() != unsafe { libc::geteuid() }
        || meta.mode() & 0o077 != 0
    {
        return Err(BLOCK);
    }
    let grant: Grant = read(file)?;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| BLOCK)?
        .as_secs() as i64;
    if grant.expires <= now
        || grant.expires > now + 3600
        || grant.max_calls != 1
        || grant.microusd_per_token == 0
        || grant.microusd_per_token > 1_000_000
        || grant.max_microusd < WINDOW * grant.microusd_per_token
        || !matches!(grant.model.as_str(), "fixture" | "gpt-4.1-mini" | "gpt-4.1")
    {
        return Err(BLOCK);
    }
    match &grant.transport {
        Transport::Fixture(port) if *port != 0 && grant.model == "fixture" => (),
        Transport::Openai(reference) if id(reference) && grant.model != "fixture" => (),
        _ => return Err(BLOCK),
    }
    Ok(grant)
}

fn live(db: &Connection, r: &Request, grant: &Grant) -> Result<()> {
    let live: bool = db
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM namespace JOIN projection USING(scope)
             WHERE scope=?1 AND request=?2 AND expires>unixepoch() AND revoked=0)",
            params![namespace(r), grant.request],
            |row| row.get(0),
        )
        .map_err(|_| BLOCK)?;
    if !live {
        return Err(BLOCK);
    }
    Ok(())
}

fn approved(db: &Connection, r: &Request, grant: &Grant, intent: Option<&str>) -> Result<Envelope> {
    if grant.task != r.task
        || grant.revision != r.revision
        || grant.session != r.session
        || grant.child != r.child
        || !r.admissible()
    {
        return Err(BLOCK);
    }
    let (salt, signature): (String, Vec<u8>) = db
        .query_row(
            "SELECT salt,binding FROM projection p JOIN namespace USING(scope)
         WHERE scope=?1 AND request=?2 AND expires>unixepoch() AND revoked=0
           AND NOT EXISTS(SELECT 1 FROM dispatch WHERE request=p.request)
           AND (SELECT count(*) FROM mapping m WHERE m.scope=p.scope AND m.request=p.request)=?3",
            params![namespace(r), grant.request, r.observations.len() as i64],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|_| BLOCK)?;
    let mut observations = Vec::new();
    for o in &r.observations {
        if o.class == DataClass::Sensitive || o.port == 0 || !id(&o.evidence) {
            return Err(BLOCK);
        }
        observations.push(Row {
            host: alias(&salt, &o.host)?,
            port: o.port,
            error: o.error,
        });
    }
    let envelope = Envelope {
        request: grant.request.clone(),
        observations,
        formula: r.formula,
        audit: r.audit,
    };
    if binding(r, &envelope, intent)? != signature {
        return Err(BLOCK);
    }
    Ok(envelope)
}

fn payload(grant: &Grant, envelope: &Envelope) -> Result<Vec<u8>> {
    let instruction = if envelope.formula.is_some() {
        "Return a JSON object with only code. Write a postfix formula using x, the given unsigned amount, then one opcode: sub for remove-bias, add for add-offset, mul for scale. Separate tokens with single spaces."
    } else if envelope.audit.is_some() {
        "Independently audit the proposed first diagnostic action against the first observation. Return JSON with request and host copied exactly and verdict agree or rework. Refusal requires check_listener, TLS check_certificate, timeout or unreachable check_route. Never execute."
    } else {
        "Read the diagnostic observations. Return a JSON object with request, host and action for the first observation only. Copy request and host exactly. Choose check_listener for refusal, check_route for timeout or unreachable, check_certificate for TLS. Do not execute anything."
    };
    let content = serde_json::to_string(envelope).map_err(|_| BLOCK)?;
    let body = json!({"model":grant.model,"store":false,"temperature":0,"max_completion_tokens":OUTPUT,
        "response_format":{"type":"json_object"},"messages":[{"role":"system","content":instruction},
        {"role":"user","content":content}]});
    let bytes = serde_json::to_vec(&body).map_err(|_| BLOCK)?;
    let wire: Value = serde_json::from_slice(&bytes).map_err(|_| BLOCK)?;
    let reviewed: Envelope =
        serde_json::from_str(wire["messages"][1]["content"].as_str().ok_or(BLOCK)?)
            .map_err(|_| BLOCK)?;
    if bytes.len() as u64 + OUTPUT + 256 > WINDOW || &reviewed != envelope || wire != body {
        return Err(BLOCK);
    }
    Ok(bytes)
}

fn prepare(root: &Path, transport: &Transport<String>) -> Result<Transport<Secret>> {
    match transport {
        Transport::Fixture(port) => Ok(Transport::Fixture(*port)),
        Transport::Openai(reference) => {
            let key = CredentialRef::parse(reference).map_err(|_| BLOCK)?;
            let secret = SecretStore::open(&root.join("credentials"))
                .and_then(|store| store.read(&key))
                .map_err(|_| BLOCK)?;
            if secret.expose().len() > 1024
                || !secret
                    .expose()
                    .iter()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(*c, b'-' | b'_' | b'.'))
            {
                return Err(BLOCK);
            }
            Ok(Transport::Openai(secret))
        }
    }
}

fn exchange(transport: Transport<Secret>, bytes: &[u8]) -> Result<Vec<u8>> {
    // Both headers and the JSON body travel on stdin, not in argv, the environment or a file.
    let mut config = Vec::with_capacity(8192);
    let url = match transport {
        Transport::Fixture(port) => format!("http://127.0.0.1:{port}/v1/chat/completions"),
        Transport::Openai(secret) => {
            config.extend_from_slice(b"header = \"Authorization: Bearer ");
            config.extend_from_slice(secret.expose());
            config.extend_from_slice(b"\"\n");
            "https://api.openai.com/v1/chat/completions".to_owned()
        }
    };
    let data = std::str::from_utf8(bytes).map_err(|_| BLOCK)?;
    writeln!(config, "data-binary = {}", json!(data)).map_err(|_| BLOCK)?;
    let mut cmd = Command::new("/usr/bin/curl");
    let parent = std::process::id();
    unsafe {
        cmd.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0
                || libc::getppid() != parent as libc::pid_t
            {
                return Err(std::io::Error::from_raw_os_error(libc::ESRCH));
            }
            Ok(())
        });
    }
    let mut child = cmd
        .env_clear()
        .args([
            "--disable",
            "--silent",
            "--fail",
            "--noproxy",
            "*",
            "--max-time",
            "20",
            "--max-filesize",
            "65536",
            "--header",
            "Content-Type: application/json",
            "--write-out",
            "\n%{http_code}",
            "--config",
            "-",
            &url,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| BLOCK)?;
    let sent = child.stdin.take().ok_or(BLOCK)?.write_all(&config);
    config.fill(0);
    let mut output = Vec::new();
    let read = child
        .stdout
        .take()
        .ok_or(BLOCK)?
        .take(65541)
        .read_to_end(&mut output);
    if !child.wait().map_err(|_| BLOCK)?.success()
        || sent.is_err()
        || read.is_err()
        || !output.ends_with(b"\n200")
        || output.len() > 65540
    {
        return Err("provider_failed");
    }
    output.truncate(output.len() - 4);
    Ok(output)
}

#[derive(Deserialize)]
struct Completion {
    choices: Vec<Value>,
    usage: Counts,
    error: Option<Value>,
}
#[derive(Deserialize)]
struct Counts {
    prompt_tokens: u64,
    completion_tokens: u64,
    total_tokens: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    request: String,
    host: String,
    action: Action,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Review {
    request: String,
    host: String,
    verdict: String,
}

pub(super) fn send(
    root: &Path,
    store: &mut SqliteStore,
    db: &mut Connection,
    mut r: Request,
) -> Result<Value> {
    let grant = permit(root)?;
    let intent = r.formula.map(|f| owner_spec(root, f)).transpose()?;
    let envelope = approved(db, &r, &grant, intent.as_deref())?;
    let local = crate::chat::agent_config(root.join("privacy-model.json").as_os_str())?;
    if !local.budget_is_in(root)
        || (matches!(grant.transport, Transport::Openai(_)) && !local.measured_privacy_review())
    {
        return Err(BLOCK);
    }
    let review=format!("Review anonymized diagnostic facts. Return allow only if the technical facts suffice and no identifying or secret content remains, otherwise block. Data: {}",json!(envelope));
    if crate::chat::privacy_choice(local, &review, vec!["allow".into(), "block".into()])? != "allow"
    {
        return Err(BLOCK);
    }
    let bytes = payload(&grant, &envelope)?;
    let tx = db
        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
        .map_err(|_| BLOCK)?;
    authorized(store, &r)?;
    if grant != permit(root)?
        || r.formula.map(|f| owner_spec(root, f)).transpose()? != intent
        || approved(&tx, &r, &grant, intent.as_deref())? != envelope
    {
        return Err(BLOCK);
    }
    let transport = prepare(root, &grant.transport)?;
    tx.execute(
        "INSERT INTO dispatch VALUES(?1,?2,'pending',?3,NULL,unixepoch())",
        params![
            grant.request,
            namespace(&r),
            (WINDOW * grant.microusd_per_token) as i64
        ],
    )
    .map_err(|_| BLOCK)?;
    let reservation = store
        .reserve_tokens_for_task(grant.token_limit, WINDOW, Some((&r.task, r.revision)))
        .map_err(|_| BLOCK)?
        .ok_or("budget_exceeded")?;
    tx.commit().map_err(|_| BLOCK)?;
    authorized(store, &r)?;
    if grant != permit(root)? {
        return Err(BLOCK);
    }
    live(db, &r, &grant)?;
    let output = exchange(transport, &bytes)?;
    let response: Completion = serde_json::from_slice(&output).map_err(|_| BLOCK)?;
    let counts = response.usage;
    if counts.prompt_tokens.checked_add(counts.completion_tokens) != Some(counts.total_tokens)
        || counts.prompt_tokens == 0
        || counts.completion_tokens == 0
    {
        return Err(BLOCK);
    }
    let charged = counts
        .total_tokens
        .checked_mul(grant.microusd_per_token)
        .and_then(|amount| i64::try_from(amount).ok())
        .ok_or(BLOCK)?;
    store
        .settle_tokens(reservation, counts.total_tokens)
        .map_err(|_| BLOCK)?;
    db.execute("UPDATE dispatch SET charged=?2,tokens=?3,state='settled' WHERE request=?1 AND state='pending'",params![grant.request,charged,counts.total_tokens as i64]).map_err(|_| BLOCK)?;
    let [choice] = response.choices.as_slice() else {
        return Err(BLOCK);
    };
    let message = &choice["message"];
    if response.error.is_some()
        || counts.prompt_tokens > WINDOW - OUTPUT
        || counts.completion_tokens > OUTPUT
        || choice["index"] != 0
        || choice["finish_reason"] != "stop"
        || message["role"] != "assistant"
        || !message["tool_calls"].is_null()
        || !message["function_call"].is_null()
        || !message["refusal"].is_null()
    {
        return Err(BLOCK);
    }
    let raw = message["content"]
        .as_str()
        .filter(|v| v.trim_start().starts_with('{'))
        .ok_or(BLOCK)?;
    authorized(store, &r)?;
    if permit(root)? != grant {
        return Err(BLOCK);
    }
    live(db, &r, &grant)?;
    let mut report =
        json!({"tokens":counts.total_tokens,"microusd":charged,"request":grant.request});
    if let Some(spec) = intent {
        if crate::memory::delegated_spec(&root.join("formula-owner.json"))? != spec {
            return Err(BLOCK);
        }
        let owner: Value = serde_json::from_str(&spec).map_err(|_| BLOCK)?;
        let host = owner["host"].as_str().ok_or(BLOCK)?;
        report["stage"] = crate::memory::stage_delegated(root, host, raw, &spec)?;
        return Ok(report);
    }
    let first = &envelope.observations[0];
    if let Some(candidate) = envelope.audit {
        let review: Review = serde_json::from_str(raw).map_err(|_| BLOCK)?;
        if review.request != grant.request
            || review.host != first.host
            || !matches!(review.verdict.as_str(), "agree" | "rework")
        {
            return Err(BLOCK);
        }
        report["audit"] = json!({"level":"V2","recommendation":review.verdict,"consistent_with_rule":(candidate==first.error.check())==(review.verdict=="agree"),"executed":false});
        return Ok(report);
    }
    let proposal: Proposal = serde_json::from_str(raw).map_err(|_| BLOCK)?;
    if proposal.request != grant.request
        || proposal.host != first.host
        || proposal.action != first.error.check()
    {
        return Err(BLOCK);
    }
    r.request = Some(proposal.request);
    r.host = Some(proposal.host);
    r.action = Some(proposal.action);
    r.observations.clear();
    report["proposal"] = resolve(db, &r)?;
    Ok(report)
}
