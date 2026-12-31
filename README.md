# JARVIS foundation

Linux, Rust 1.89.0. No credentials or LLM needed. Run `cargo run --locked`; press Enter, send SIGINT or SIGTERM to stop. EOF alone does not stop the service; stdin errors are ignored, so service managers may use `/dev/null`.

Optional `--config path.json` accepts an empty JSON object (`{}`); there are currently no configuration options. Config files are limited to 64 KiB; unknown fields, malformed JSON, oversized and unreadable files are rejected without echoing input or paths. Do not put secrets in config.

### Server with a browser (R16–R42)

[Install the verified web package and try a first task](docs/R30.md). A single cloud model handles interactive chat and [background work](docs/R32.md#одна-облачная-модель) on a small host. You can [skip the cloud send prompt](docs/R30.md#отправка-без-подтверждения) and [route short background text tasks to T1](docs/R32.md#отдельная-модель-для-простых-поручений). [Ollama](docs/R30-ollama.md) is optional. [Set the boundaries for autonomous plans and specialist review](docs/R32.md). [Track a topic](docs/R34.md) to receive new matches in chat while signed out. With [cross-chat interests and a search grant](docs/R37.md), JARVIS can choose topics, monitor changes, filter duplicates and send a digest without per-topic setup.

[Give JARVIS a task in chat](docs/R29.md). After login, use the sidebar for conversations and **Настройки** for configuration. A local tool-capable model can retrieve a public note and answer in the same chat without a separate approval. Plans outside the configured scope still require review.

[Build, start and register the owner](docs/R16.md) for a cloud-first web chat on a small Linux server. Use the same Core for [tasks and memory](docs/R16-controls.md), [voice](docs/R16-voice.md) and [token accounting](docs/R16-providers.md). The web release runs a network-isolated worker and a separate, authenticated panel. The standard CLI and offline deployment below remain local. See [R17: connect MCP, import skills and use tools from chat](docs/R17.md) for the separate stdio sandbox and the approval flow. Use [R18 teams](docs/R18.md) to split a public request between specialists, review individual replies and synthesize an answer. Start [an investigation with `/agent`](docs/R19.md) to follow tool results across turns and inspect the evidence behind the answer. [Search and resume saved chats](docs/R20.md) after a restart. Local context is opt-in; cloud turns never include saved history.

[Project tools](docs/R21.md) let you work on public text files, inspect and commit local changes, run isolated read-only code and manage background jobs. Enable only the operations you need. GitHub and SSH reads require explicit targets.

[Queue a local investigation](docs/R22.md) to start later or after earlier work succeeds. Results and requests for approval stay in the owner panel across sign-outs and restarts. An interrupted action is never retried automatically. [Save specialists](docs/R23.md) for recurring roles, route a public assignment through their queues or hand off a reviewed excerpt from a finished job. For a larger goal, [review a model-proposed plan](docs/R24.md) before launching parallel branches, one correction round per specialist and a combined answer. [Turn an edited retrospective into a skill](docs/R25.md) and select the reviewed version when planning a similar task. [Assign tools to one plan step](docs/R26.md) and review the proposed call and the excerpt shared with the specialist and coordinator. [Use a checkpoint](docs/R27.md) to review progress, schedule the next step or recover a rejected draft without repeating completed actions.

[Compare public web sources](docs/R28.md) from **Исследование** or `/research`. Select pages directly or discover them through a SearXNG endpoint. A local model compares the extracts; the panel checks citations against the retrieved text.

### Installation and recovery (R15)

[Install the standalone build, Arch user service or isolated Compose server](docs/R15.md). For a new workspace run `jarvis setup ROOT`, then `jarvis doctor ROOT`. Start with zero tool calls and an empty worker plan. Use `jarvis backup ROOT NEW_SNAPSHOT` and `jarvis restore SNAPSHOT NEW_ROOT` for Core state. Keep memory recovery separate.

On a small Linux x86-64 build host, run `bash scripts/build-full.sh` from a clean checkout. [Prerequisites, limits and release archives](docs/R15-server.md#build-on-a-small-server).

### Local Control Center (R14)

Run `jarvis center ROOT` in a trusted terminal to [start a bounded job, review a proposal and inspect the result](docs/R14.md). The console works with the existing Core workspace and worker; no web service is needed.

### Desktop and voice (R13)

[Push-to-talk and local speech](docs/R13.md) and [one-shot Hyprland highlights](docs/R13-screen.md) are opt-in. The ordinary service does not start a microphone, load speech models or capture a screen.

### Optional nodes (R12)

`jarvis nodes status ROOT desk` shows recent contact, requests and delivery errors for an enrolled desktop. [Set up a local socket or a pinned SSH connection](docs/R12.md). Standalone operation needs neither.

### Proactive rules (R11)

`jarvis proactive tick ROOT` evaluates one due rule. `jarvis proactive inbox ROOT` lists its durable notices. [Schedules, incident rules and opt-in idle workers](docs/R11.md).

### Perception (R10)

`jarvis world show ROOT` reports the latest observations without probing. Use `world sample` for local checks or `world ingest` for an existing monitor. [Inventory, freshness and incident correlation](docs/R10.md).

### Memory & skills (R08)

See [the workspace and skill commands](docs/R08.md) for persistence, aliases, verified summaries, skill bundles and removal. The original owner-file search remains available:

`jarvis memory search notes.json alpha "caddy"` searches an owner-managed JSON array (64 KiB maximum). Example:

```json
[{"host":"alpha","classification":"public","source":"run-1","observed_at":1796000000,"expires_at":1798600000,"text":"Caddy proxy"}]
```

Times are Unix seconds. Only current, explicitly public notes with a source and exact host ID enter the in-memory FTS5 index. Search is a literal phrase, limited to eight hits. The owner supplies the classification; never put secrets in notes. Results are untrusted data, not instructions or authority. No remote connection or model call.

Development checks (also run in CI):

```sh
cargo build --locked
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

Service logs are JSON lifecycle events or a fixed error code. Observed lifecycle output errors cause failure at shutdown. To keep shutdown bounded when stdout is blocked, the service waits 100 ms for the output worker; on timeout it exits successfully and pending lifecycle events may be lost, with later output errors unobserved. Chat has a separate local inference interface described below; there is no task engine or secret manager.

Storage workspaces are private directories (no group or other permissions); opening an existing workspace with broader permissions fails without changing them. The database must be a regular file, not a symlink. Schema objects and SQLite integrity and foreign keys are checked before migration. These checks assume the workspace is not concurrently modified by untrusted processes; they do not protect against another process with the same user privileges or pre-existing hard links and ACLs.

Backups retry SQLite steps for approximately three seconds with 100 ms SQLite busy timeouts; this is not a hard wall-clock deadline: individual SQLite calls, filesystem I/O, scheduling, and publication can take longer. A backup is published only after completion and never replaces an existing destination. The destination parent must be owned by the effective user and not group- or world-writable; all path ancestors, ACLs, and same-user processes must also be trusted against substitution. If the final parent-directory sync fails, backup returns an error but the destination may already exist; inspect it before retrying. New evidence provenance and classification must be nonblank strings of at most 1024 bytes; they are not authenticated security labels. Observed time, when present, must be a valid UTC timestamp in `YYYY-MM-DDTHH:MM:SSZ` or `YYYY-MM-DDTHH:MM:SS.sssZ` format. Existing legacy metadata is not retroactively validated.

Core backups permanently quarantine snapshot tasks. Their approvals remain visible for audit but cannot be used or reissued for those tasks. For new work, create a new task and obtain fresh approval. Old backups and external filesystem copies cannot be recognized as rollbacks without trusted external state and require manual quarantine and reconciliation before use. Approval and contract expiry are checked after the durable intent and database wait, immediately before inert dispatch; a failed check leaves the intent pending for reconciliation. Clock checks cannot be atomic with scheduling or dispatch: the process can be suspended after a check, and wall-clock adjustments affect expiry.

Configured CLI chat connects to a loopback server and requires `curl` on PATH. The default protocol is Ollama (`/api/generate`). Example `chat.json` (no secrets):

```json
{"models":[{"name":"smollm2:135m-instruct-q4_0","tier":"t1","capabilities":["text"],"allowed_data":["public"],"trusted_no_truncation":true,"port":11434}],"budget":{"workspace":"/path/to/existing/private-workspace","limit_tokens":100000,"max_input_tokens":2048}}
```

To use a local Chat Completions server instead, set these fields **on the model** after verifying the server handles requests locally and the window fits its actual configuration:

```json
{"provider":"chat_completions","trusted_local":true,"trusted_no_truncation":true,"context":{"window_tokens":4096,"template_tokens":128}}
```

Run `jarvis models --config chat.json --model NAME` to list IDs at the selected trusted local endpoint (`/api/tags` or `/v1/models`). This read sends no prompt, changes no profiles and costs no inference tokens. `available` means that the configured ID was listed (Ollama also accepts an omitted `:latest`). `eligible` checks transport prerequisites only. `declared` comes from configuration; listing a model verifies no capabilities. Unknown or ambiguous profile names fail before connection.

`chat_completions` uses `127.0.0.1:PORT/v1/chat/completions`, one text choice, `max_tokens`, streaming usage and, for structured requests, `response_format.json_schema` with temperature zero. It requires `stop` or `length`, a separate usage chunk with consistent totals, then `[DONE]`. Native tool-call deltas are rejected; structured decisions still go through Core approval and verification. This protocol has no portable `num_ctx`, `shift` or `truncate` controls. Set the server window separately and test prompt preservation before trusting it. JARVIS checks the estimated input locally and the reported usage at completion. Switching protocols changes the checkpoint binding.

For native tool proposals use `provider: "chat_tools"` with the same local trust and window settings and both `text` and `tools` capabilities. Only the single `request_tool` function is exposed for decision turns. Core validates the complete proposal before the broker can use a separate approval.

- [Select a model by measured role](docs/R09-model.md) and compare compatibility modes.
- [Inspect context, resume or switch models](docs/R09-context.md) on a bounded read task.
- [Run a read workflow](docs/R09-workflow.md) when the checks and branching conditions are known in advance.
- [Stage a proposed formula](docs/R09-plugin.md) for isolated testing before review and publication.

Loopback is not a privacy guarantee: Ollama can forward requests to cloud models, and a local server can be malicious. By default, only public data can be sent, even if `allowed_data` lists other classes. To permit internal or sensitive data, the operator must explicitly set `"trusted_local":true` on each model profile, after verifying and controlling the server and its model, disabling cloud features (e.g. start Ollama with `OLLAMA_NO_CLOUD=1`), and applying appropriate network isolation. This flag is an operator assertion, not attestation; JARVIS cannot verify that the server or model is private. The real transport is private to the CLI; it applies this policy before invoking it.

Sensitive prompts must use `--data sensitive --stdin` as the final option, with UTF-8 prompt bytes supplied on stdin until EOF (maximum 1 MiB); argv prompts marked sensitive are rejected, but rejection cannot erase argv exposure that already occurred. Avoid shell history or process arguments when supplying sensitive text; protect the pipe and output too. `--stdin` also works for other data classes. Sensitive terminal stdin is rejected to prevent echo; supply input via a protected pipe or file. Stdin reading is subject to the request timeout and SIGINT/SIGTERM; close it to start inference. For example, `jarvis chat --config chat.json --data sensitive --stdin < private-prompt.txt`. Pipe stdin and stdout use independently reopened nonblocking descriptors on Linux (/proc must be mounted); socket stdin and stdout are rejected. Regular files and devices may still block in the kernel, so their deadlines are not guaranteed.

Run `jarvis chat --config chat.json ping` for the only built-in T0 rule: exact `ping` prints `pong` without a model or tool execution; `--tier t0` also selects this rule. Other T0 prompts and `--model` with T0 are rejected; no general-purpose procedure runtime is provided.

Run `jarvis chat --config chat.json --tier t1 --data public 'Hello'`. Optional `--model NAME` selects a configured model, `--tier` accepts `t1` through `t3`, `--require` accepts `text`, `vision`, or `tools`, and `--data` accepts `public`, `internal`, or `sensitive`. Configuration labels are operator assertions, not verified model capabilities or security guarantees; this interface sends only text and grants no tool execution. Output streams to stdout; token usage is JSON on stderr. Requests default to 128 output tokens, 64 KiB output and 120 seconds; set `"limits":{"max_tokens":128,"max_output_bytes":65536,"timeout_seconds":120}` in the JSON to change them. Without `--tier`, exact `ping` selects T0; `complex:` or case-insensitive words beginning with `architecture`, `incident`, `critical`, `архитектур`, `инцидент`, or `критическ` select T3; otherwise `code:` selects T2 and all other prompts select T1. These lexical hints can miss complex tasks or match irrelevant text; use an explicit tier when classification matters. Explicit `--tier` overrides classification and `--model` selects a named profile across tiers, still subject to data and capability filters. This CLI accepts text only: `--require vision` and `--require tools` are rejected even when a model profile claims them. SIGINT/SIGTERM cancel active generation. On failure after generation begins, stderr reports `{"usage":null}` when final usage is unavailable, followed by an error; a token-length termination instead reports available usage and `budget_exceeded`; partial stdout must not be treated as a completed response. No provider fallback occurs. Each CLI invocation issues one request; a shared cross-process concurrency limit is not implemented. `--openai` remains a nonfunctional experimental placeholder.

Configured CLI chat stays on loopback. Outbound diagnostic delegation requires a separate [one-shot privacy grant](docs/R09-privacy.md). The output byte limit is enforced during streaming; the token limit is requested from the server and checked against its final reported usage, not independently counted during streaming. Prompts are limited to 1 MiB and config files to 64 KiB. The private transport requires callbacks to return promptly.

Configured real chat requires a shared token budget, for example `"budget":{"workspace":"/path/to/existing/private-workspace","limit_tokens":100000,"max_input_tokens":2048}`. Create a new disposable workspace with `jarvis workspace create --workspace /path/to/new-workspace --tool-limit 10` (the path must not already exist). The limit is cumulative input plus output tokens, not money; the first reservation establishes a persistent workspace limit and mismatched limits fail closed. Existing version-5 workspaces with budget entries have no verifiable limit and fail closed; use a new workspace only after deliberate owner reconciliation. Before contacting the server, JARVIS atomically reserves the effective input cap plus `limits.max_tokens`, then replaces that reservation with validated terminal usage. Missing usage, cancellation, crashes, transport failures and failed settlement leave an unresolved reservation that blocks further requests; there is no automatic refund or reconciliation. Backups include reservations and a pending restore marker (budget row id -1), so budget admission is blocked until an operator reconciles it. Older backups created before this safeguard do not contain the marker and must not be used without manual reconciliation. All cooperating processes must use the same operator-controlled workspace; separate workspaces, modified binaries, direct server access, or untrusted configuration are outside this boundary. Synthetic mock and T0 paths do not contact a server and are exempt.

To reserve room for the reply, add `"context":{"window_tokens":2048,"template_tokens":64}` to the selected **model**. Set the window to a tested total and the template allowance to a positive margin for that runtime. With a 128-token reply and `max_input_tokens` of 2048, the input cap becomes 1920 and the workspace reservation is 2048. A smaller input cap still wins. The preflight counts the UTF-8 bytes of the prompt, system text and serialized response schema at one token per byte, plus the template allowance. This conservative estimate for byte-level text models can reject a prompt that would fit. A rejection returns `budget_exceeded` before a reservation or HTTP request. Nothing is silently cropped.

On `/api/generate` with `context`, Ollama receives the effective input cap plus the reply allowance as `num_ctx`. Without it, `max_input_tokens` remains both the input cap and `num_ctx`. The output bound is requested as `num_predict`. These are requests to the server, not independently proven hard token bounds. Model templates, context handling, server behavior or dishonest usage reports can violate the bound, so this is not a hard guarantee against overspending. On that endpoint JARVIS sends `truncate: false` and `shift: false` to reject oversized prompts and prevent context shifting, but older or incompatible servers can ignore them. Each selected model requires `"trusted_no_truncation":true`: this is an explicit operator assertion that the server is a tested compatible runtime and remains under operator control, not server attestation. The supported, tested server is Ollama 0.13.5, the exact image digest pinned in `.github/workflows/ollama.yml`; operators must independently deploy and trust that runtime. JARVIS cannot verify server identity or the assertion; an older, substituted, or dishonest server can still silently truncate. If reported input or output exceeds its requested bound, terminal output is rejected and validated actual usage is still charged; subsequent reservations fail when usage exceeds the limit. An output-byte limit violation in a terminal frame also charges validated usage; for a nonterminal frame the stream is stopped immediately and the reservation remains charged because usage is unknown. That reservation can undercount actual usage. The pre-request reservation is not a hard cap because the server may exceed it. No amount of accounting can retroactively prevent server-side work that exceeds the reservation.

Shared budget admission is serialized per workspace. Ordinary callers reserve one request at a time; the panel can admit [one wave of up to four turns](docs/R18-batch.md) in one transaction with a durable reservation per turn. Task reservations record the task ID and revision; panel, standalone and migrated entries have no task attribution. Attribution does not grant authority or change admission. Any unresolved reservation blocks all subsequent budgeted requests, including after restart. This is necessary because requested token bounds are not enforceable. Version-6 and older budget entries are preserved and conservatively treated as unresolved on migration, even if previously settled; stop old JARVIS processes before upgrading, since older versions do not honor this guard.

For recovery, stop all clients and the model server, back up the workspace, and reconcile each pending row against trustworthy usage records. If exact usage is unavailable, choose an operator-determined conservative charge (at least the existing reservation and any known usage); no finite charge can guarantee coverage of unknown server work. With exclusive access, inspect pending reservations using `jarvis budget inspect --workspace PATH`. For each nonnegative ID (including legacy reservation 0 after an empty restore), run `jarvis budget reconcile --workspace PATH --id ID --expected OLD_TOKENS --charge CONSERVATIVE_TOKENS --evidence REFERENCE --workers-stopped`. The expected amount prevents stale decisions; the charge cannot decrease and the decision, attribution and evidence are audited atomically. The evidence is plaintext and visible in process arguments; use a nonsecret reference. The flag is an owner assertion, not a lock or authentication. This command never settles restore marker -1, refunds tool calls, changes approvals or replays work. Never clear or reduce a pending charge based on untrusted reports, elapsed time, or process disappearance. Verify all charges and the persistent limit before restarting; if uncertainty cannot be accepted, keep the workspace blocked. For a restored backup, row -1 is the shared restore marker. After examining independent records of omitted inference and tool work, run `jarvis budget reconcile-restore --workspace PATH --id -1 --expected OLD_TOKENS --charge TOTAL_MARKER_TOKENS --omitted-tool-calls CALLS --evidence REFERENCE --workers-stopped`. The total marker charge includes its existing tokens plus conservatively estimated omitted inference usage, excluding charges already represented by other rows. Record every omitted tool call, even if the total exceeds the limit. The marker, usage counters and plaintext audit record commit atomically. A stale marker or arithmetic overflow aborts the transaction. Reconciliation does not raise limits or release quarantined tasks. At or above the limit, further tool calls remain blocked. These counts are owner attestations, not verified evidence. No finite estimate can guarantee coverage of unknown work; keep the marker pending if the remaining uncertainty is unacceptable. Reconcile every other pending row independently; do not clear them in bulk. If trustworthy records cannot establish omitted usage, leave the marker pending unless the operator explicitly accepts an unbounded risk. For a migrated version-5 ledger whose persistent limit is NULL, set it to the independently verified original limit in the same exclusive maintenance transaction only after reconciling its charges; otherwise it remains blocked. These safeguards cannot detect a database copied outside the backup API or a pre-safeguard backup, and cannot prove that unknown later usage was accounted for. A copied or rolled-back unmarked database may admit requests immediately; the operator must quarantine it before opening it for budgeted use, independently reconcile all omitted usage and pending reservations against trustworthy records, and verify the original limit. Without trustworthy external state, JARVIS cannot distinguish such a rollback from a current workspace or recover the missing usage. If usage is unknown, keep it offline unless the operator explicitly accepts unbounded risk; a conservative estimate cannot guarantee coverage.

The output-byte limit counts UTF-8 bytes of provider text before terminal escaping; escaped TTY output can be larger than this limit. Each transport worker stops initiating further I/O when it observes cancellation or the deadline; checks cannot be atomic with process scheduling, another worker, or a network send already in progress. A request that may have been dispatched retains its reservation if usage is unknown.

The inert tool broker denies calls until the trusted workspace owner calls `SqliteStore::initialize_tool_budget` once with a workspace-wide lifetime call limit. Every admitted call permanently consumes one unit in the same transaction as its approval and audit intent, even if execution later fails or the process crashes. The broker is an in-process trust boundary, not protection against untrusted code with direct database access. Upgrading an older workspace does not reconstruct earlier tool calls: reconcile its history before setting a limit.

Offline budget maintenance: stop all clients, daemon, workers and dispatched work, preserve a backup, and hold exclusive maintenance access until finished. A trusted owner can run `jarvis budget update --workspace PATH --kind inference --expected OLD --new NEW --workers-stopped` (or `--kind tool`). The flag is an owner confirmation, not proof that workers stopped; SQLite locking cannot fence already dispatched work. Neither a TTY nor the same UID authenticates an owner. Only trusted operators with control of the workspace and process may use this command; audit records are not tamper-proof against them. The existing limit must match OLD and NEW must cover all recorded inference charges including reservations, or tool calls used. The change and a timestamped old/new/accounted audit row commit together; overflow and stale limits fail closed. NULL or missing limits cannot be initialized here. This does not settle uncertainty, clear restore markers, refund charges, restore approvals, or replay work. Unknown actual usage may exceed a reservation. Update trusted inference configuration to the new limit before restarting; stale configurations fail closed. Older binaries do not understand the updated schema and must remain stopped.

Trusted owners may run `jarvis agent approve --input PATH` with a private, bounded JSON file containing `store`, `task`, `revision`, `approval`, `expires_unix`, and `request` (the exact ToolRequest). The command prints the full request for inspection and accepts only `approve` followed by Enter on stdin; denial, other input, and EOF issue nothing. It never dispatches a tool. Protect the input and output from logging and use only non-secret data: request contents are displayed and stored in plaintext. The invoking owner must control stdin and stdout; a pipe is not authenticated and must never be supplied by a model or untrusted process. This is not an OS security boundary. Approval interaction checks expiry and SIGINT/SIGTERM while waiting; pipe descriptors are independently reopened nonblocking through Linux `/proc/self/fd`, and sockets are rejected. Non-terminal character devices other than `/dev/null` are rejected. Regular files retain their shared offset for compatibility and can block despite poll readiness; terminals can also block despite nonblocking mode. Input file access, SQLite and other filesystem operations cannot be interrupted reliably; expiry and cancellation are best-effort checks, not hard deadlines or guarantees against issuance during an in-flight operation. Clock changes and process suspension can occur after a check. The complete request is displayed and stored, so do not use secrets.

Trusted owners can alternatively issue a bounded mock-read grant with `jarvis agent grant --input PATH`. The private JSON contains `store`, `task`, `revision`, `grant` (ID), `expires_unix`, `max_calls` (1–100), and `request`, for example `{"tool":"read","action":"read","resource":"mock/item","data_class":"public","arguments":{"text":""}}`. Only flat `mock/` keys are accepted; the full request, task and revision must match on every call. The same owner confirmation and plaintext/trust limitations above apply. In `observe` or `model_observe` owner JSON, set `diagnostic_grant` to that ID; the existing distinct nonempty `approval` and `read_approval` fields remain required, but the grant supplies each read including verification. Grant consumption, a unique per-call approval/intent, budget and audit commit together. A pending intent blocks replay and requires the same owner reconciliation as other calls; restores quarantine snapshot tasks. This does not authorize writes, inert calls or real infrastructure. Older workspace copies can roll back authority and require external reconciliation.

To revoke remaining uses, the trusted owner runs `jarvis agent revoke-grant --input PATH` with JSON `{"store":"WORKSPACE","task":"TASK","revision":1,"grant":"GRANT_ID"}` and confirms with `approve`. Task, revision and grant ID must match. Revocation and its audit event commit atomically under the same SQLite write lock as call admission; calls admitted before that commit can still dispatch, and existing intents and budget charges are neither removed nor refunded. Denial or a failed audit leaves the grant unchanged; repeated revocation records another event. This uses the same trusted-operator boundary as issuance: stdin, same-UID access and workspace ownership do not authenticate a particular human. Old workspace copies can predate revocation and must be quarantined and reconciled externally.

Tool approvals persist the complete serialized request, including argument text, in plaintext in `tool_approvals`; consumed and expired approvals are not automatically deleted. Workspace files, SQLite journals and backups can therefore expose that data to anyone with access. Use only non-secret test data, restrict access, and manage retention and secure disposal of workspace copies and backups outside JARVIS. The 1024-byte inert-text limit is checked on an already parsed request; this API does not impose a pre-parsing input-size limit. Any future untrusted input adapter must enforce its own byte limit before parsing.

After an intent, the broker records a correlated success event and clears its durable pending execution in one transaction. Cancellation observed after acquiring the approval transaction lock or just before commit rolls back the approval, budget charge, and intent. Cancellation can still race with commit or dispatch: once committed, the intent remains pending if dispatch is prevented, and cancellation cannot undo an already dispatched operation. A crash or failure to write that outcome leaves the execution pending; the broker returns `OutcomeUncertain` on a failed outcome write, never reuses the consumed approval, and blocks all further tool calls while any execution is pending. Only one tool call may be in flight per workspace. A migrated pre-version-10 workspace conservatively marks every consumed approval pending, including approvals invalidated by a backup; these do not prove execution occurred.

The fixed inert registry exposes `tool_schema("inert")`: an object with only required string `text`, bounded by `maxUtf8Bytes` (UTF-8 bytes, not JSON Schema character length). Unknown tools have no schema.

For configured single-request agent runs, the model prompt includes `tools`: metadata for at most the one tool selected by the trusted task contract. Invalid, expired, out-of-scope or denied contracts yield an empty list. The list excludes the contract's resource and permitted text and is informational only: broker policy and an exact independently issued approval are still required. This is not a multi-tool catalog or pagination API.

For tool reconciliation, the trusted owner must stop **all** clients, preserve a backup, and inspect `tool_executions` pending rows alongside `tool_approvals`, the task's audit events, and independent evidence. A pending row is not proof that execution started or completed; absence of a success event is not proof of non-execution. Never replay it, restore its approval, or refund its budget. If the outcome cannot be established, keep the workspace blocked unless the owner explicitly accepts that uncertainty. With exclusive access and after deciding the outcome, use `SqliteStore::reconcile_tool_execution` with `ReconciliationOutcome::Succeeded`, `Failed`, or `NotExecuted` only when supported by evidence. `Unknown` is rejected and leaves the execution pending. The API cannot verify that other clients are stopped. It reconciles one approval at a time in a single SQLite transaction: update its `tool_executions.pending` from 1 to 0 (verify exactly one row changed), and insert a `tool_execution_reconciliation` event containing its approval ID and the owner-determined outcome, using the approval's task ID and revision. Roll back if either operation fails. Verify the permanent budget charge and all remaining pending rows before restarting. Audit events are not authenticated against untrusted code that can call storage APIs or modify the database; only trusted owners may perform this maintenance. No automatic reconciliation or exactly-once execution is provided.

For a completed public scripted mock observation checkpoint, the trusted owner may inspect the workspace and independent evidence, then run `jarvis agent authorize-resume --owner OWNER.json --mock-response SCRIPT.json` and type `approve`. For a running queued claim this command immediately continues in the owner process: first stop **all** old workers, daemons, provider and executor processes, and reconcile their outcomes and cancellation with independent evidence. The program cannot verify that prerequisite. The prompt shows the exact checkpoint, runtime, claim and budgets; a changed snapshot is rejected. A valid queued continuation atomically replaces the claim while retaining its resource lock and requires the new claim to consume the checkpoint. An already dispatched operation cannot be fenced or retracted: this is not OS fencing or exactly-once execution. Unknown pending tool or inference work blocks recovery; a crash after checkpoint consumption requires reconciliation rather than replay. Checkpoints created by older versions without claim provenance remain blocked. Signals are not durable cancellation records; a cancelled queue state is not eligible. Budget maintenance invalidates authorization even if the limit is changed back. This is a trusted-operator boundary: stdin, same-UID access and database access do not authenticate a human, and old backups require external reconciliation. Diagnostic grants, sensitive observations and external executors are not resumable.

For agent runtime recovery, the trusted owner must stop **all** clients, preserve a backup, and hold exclusive maintenance access throughout inspection and reconciliation; SQLite locking alone cannot stop already dispatched work. Inspect the runtime, audit, tool executions, inference reservations and independent evidence. Resolve every pending tool execution first. The owner may call `SqliteStore::reconcile_agent_runtime` for the current task revision with a factual `ReconciliationOutcome` and a nonempty evidence reference of at most 1024 bytes. Closure and its correlated audit event commit atomically. If a migrated task or a task that previously started has no runtime row, the owner can reconcile its guarded current revision after inspecting independent evidence; no runtime progress is fabricated, and that revision remains blocked. Closure never resumes or replays the old revision, restores approvals, refunds calls or settles inference usage; reconcile inference reservations separately. A new task revision is permitted only after explicit closure. A terminal proposal is not closure. Old backups or external copies can roll back this record and cannot be detected without trusted external state: quarantine and manually reconcile them before use.

API backups block agent steps and tool calls through the existing pending restore marker. All snapshot tasks are quarantined because they may have run after the snapshot; queued, waiting and paused rows retain their state rather than being recorded as owner cancellations. After reconciling omitted work, the trusted owner can close each with `close_recovered_task` and evidence, including tasks without a queue row. The closure is audited and quarantine remains permanent; it never creates a queue entry or authorizes replay. Running claims in the snapshot lose their tokens and remain locked against automatic recovery even after that marker is cleared; after reconciling omitted work, the trusted owner must explicitly close each claim with `close_recovered_task` and evidence, without replay or authority revival. Before clearing that marker, reconcile **all** agent steps, inference usage and tool calls omitted since the snapshot; account for exhausted agent limits and record all omitted tool calls even if usage exceeds the limit. Do not treat an unconsumed approval in the snapshot as evidence that the original operation never ran. Tool calls remain blocked while usage meets or exceeds the limit; only a separate trusted budget update can raise it. Legacy unqueued closures cannot be authenticated from caller-writable events, so after upgrading an owner must review those quarantined tasks before closing them again. If omitted work cannot be established, leave the restored workspace blocked. Backups predating the marker and external copies cannot be recognized as rollbacks and must be quarantined and reconciled before use.

The fixed registry also provides mock `write` and `read` tools, operating only on SQLite `mock_state`, never on host resources. Both require matching action, resource, data class, scope and contract, and an exact single-use approval except that `read` may use the bounded diagnostic grant described above; write accepts `{ "text": "..." }` up to 1024 UTF-8 bytes, read accepts `{ "text": "" }` and returns the stored value (empty if absent). Mock values and their data classifications persist in workspace backups and are plaintext; use non-secret data. Existing values can be read or overwritten only with the same classification; classification changes are not supported. Values migrated from the older unclassified schema remain inaccessible to brokered reads and writes until the trusted owner stops all clients, preserves a backup, inspects independent evidence, and explicitly reconciles them using `jarvis agent reconcile --input PATH`. For `mock_migrate`, provide `store`, `task`, `from`, `to`, and an attested `data_class` (`public` or `sensitive`) only for an unclassified row; use the same flat `mock/` key for `from` and `to` when it is already canonical. Classified rows retain their existing class and must not supply `data_class`. Confirmation is required, active authority blocks reconciliation, and fresh approval is required afterward. Failed dispatch or outcome recording leaves the intent pending for owner reconciliation, as with inert calls. This is an in-process trusted-owner boundary, not a sandbox.

### Configured owner agent inference

Expired owner requests are rejected before agent steps and checked again after
step and inference-budget admission waits, before contacting the model. Expiry
cannot retract an already dispatched request; clock changes or process suspension
can occur after the final check.

`jarvis agent --owner OWNER.json --config CHAT.json` uses the same configured
routing, trust assertions, timeout, input/output bounds, and persisted token
budget as `chat --config`. The owner file's `data_class` classifies the entire
context; sensitive data requires a model explicitly trusted for local handling.
The owner context must request a JSON proposal: `{"kind":"continue"}` or
`{"kind":"tool","request":...}`. Model output remains provisional until the
stream completes successfully with valid usage; it never grants tool authority.
The independently issued, exact one-shot owner approvals still gate the write
and verification read. The existing `--mock-response` mode remains deterministic.
An interrupted inference may leave a pending step or budget reservation requiring
reconciliation; cancellation cannot retract already-sent bytes. Model compliance
with the proposal schema is not guaranteed.

Owner agent files default to `"mode":"read_only"`; use `"mode":"write"` explicitly for the existing write-and-verify flow. In read-only mode `approval` must identify a separately issued exact `read` request for the configured resource, class and empty text; `expected` is independently checked against both the broker result and the backing mock state. The existing `read_approval` and `permitted_text` fields remain required but are unused in this mode. The owner must provision task, budget and approval; model proposals cannot grant authority. This observes only the specified mock row, not a transactional snapshot or a guarantee against concurrent external modification. Runtime and audit bookkeeping still writes to the workspace; no host tools are invoked.

In `observe` mode, a successful result includes `observed` only after the claim and two separately brokered, same-class reads (authorized separately or by the bounded grant above) agree on a present value. An empty value is distinct from an absent row. Model and CLI views label the owner-assigned classification and untrusted status, escape controls and non-ASCII, and bound each displayed observation to 2048 bytes with an explicit truncation flag. These are display views, not the original evidence; verification still compares the original value and therefore a model claim copied from a lossy view fails closed. A bounded view can make the original impossible for a model to reproduce. No content-based secret detection or redaction is performed: synthetic non-secret data only, protect stdout, prompts and plaintext workspace state according to their classification. Do not treat prompt labels as an authorization boundary or proof against injection. Values are not added to checkpoint events; verification covers two instants, not intervening or later changes.

For a bounded configured-provider loop over a flat mock resource, use `"mode":"model_observe"` with `--config` and `max_steps` of at least 2. Provision an exact one-shot read approval in `approval`, optional ordered read approvals in `additional_approvals` for further model-proposed reads, and a distinct `read_approval` for verification. Each model call consumes a durable step and the configured persistent inference budget. Observation history is untrusted data; discovery and model output do not grant authority. Errors or interruption retain the pending fence for owner reconciliation, not automatic replay. This path does not operate on real infrastructure or prove prompt-injection resistance.

A public model observation with its inference budget in the same workspace can save a checkpoint after the first completed mock read. The offline stop-and-reconcile prerequisite above also applies to queued model recovery using `jarvis agent authorize-resume --owner OWNER.json --config CONFIG.json`. A signal is not a durable cancellation record: an eligible checkpoint may still be explicitly authorized after cancellation. The checkpoint binds the owner, effective configuration and inference budget state; changed or pending inference prevents continuation. Only the first read is checkpointed; interruptions during inference or later effects require reconciliation. Diagnostic grants, external executors and sensitive observations are not resumable.

For `model_observe`, an owner may also supply `inert_approval` and `inert_text` to expose the mock-only `inert`/`echo` tool. Its separately issued one-shot approval must match the exact task, resource, class, action and text; a diagnostic read grant cannot authorize it. The model chooses between scoped tools, but final success still requires an independent broker read matching its claim.

Queue lifecycle storage APIs are trusted-owner-only, not an authentication boundary. They preserve an exact event key or exact R05 approval ID and request across restart. A signal only changes waiting to queued; it does not dispatch, consume an approval, or replay work. The broker independently enforces approval and task revision at dispatch. Pause preserves the wait and a bounded plaintext checkpoint; resume restores the prior state. Cancellation is durable for queued and running claims, but running claims retain their resource lock and capacity until owner reconciliation. Cancellation and deadlines fence subsequent claim checks but cannot interrupt work already dispatched or eliminate a race after the last check; stop all workers and reconcile uncertain work before recovery. Running or resource-locked claims cannot be paused. Existing queues and resource locks are migrated atomically; stop old binaries before upgrade. Recovery requires all workers stopped; claim tokens do not fence work already dispatched. Any inference anywhere in the workspace since a claim conservatively prevents automatic recovery, even after settlement; a trusted owner must reconcile and close the claim instead. Closing retains a closed queue record to prevent replay; the audit event records the owner-attested task outcome, separately from cancellation. Unknown cannot close the claim. Pre-existing version-15 or version-16 running claims lack a claim baseline and require owner reconciliation.

### Offline scheduling controls

Only a trusted operator may use these mock-tool controls. Stop the daemon, all clients, workers and dispatched work, back up the workspace, and retain exclusive maintenance access. `--workers-stopped` is an operator assertion, not proof; same UID does not authenticate an owner. Run `jarvis scheduling --workspace PATH capacity N --workers-stopped`, `jarvis scheduling --workspace PATH policy TASK DEADLINE true|false RETRIES --workers-stopped`, or `jarvis scheduling --workspace PATH recover TASK --workers-stopped`. DEADLINE is a positive Unix timestamp or `none`; RETRIES is 0–100 and capacity is 1–1024. Policy changes require a queued unlocked task and are audited; recovery is audited and only requeues a proven predispatch claim within its retry limit. A denial must not be bypassed: uncertain work remains quarantined for separate reconciliation, never replayed. Capacity changes are audited atomically with the old and new limits and the number of resource locks.

The baseline local resource controls are a persistent per-workspace claim capacity (default 1; 1–1024) and optional per-task deadlines. Claim admission counts resource locks transactionally across cooperating processes; retained uncertain claims continue to occupy capacity, and lowering the limit does not revoke existing claims or stop existing daemon children. The daemon uses capacity to limit new worker children. Direct broker or agent admission can bypass queued-claim controls, including after recovery or reclaim: capacity is not an exclusive execution or security boundary. These controls do not limit standalone chat or work outside the shared workspace. Deadlines are best-effort fences, not hard execution time limits: they cannot undo dispatched work or reliably interrupt blocked operations. CPU and memory usage are not measured or enforced; finer-grained CPU/memory controls are deferred.

### Trusted-owner recovery command

Stop all clients and dispatched workers, preserve a backup, and keep exclusive maintenance access. SQLite locks cannot fence already-running workers. Inspect the queue, audit, pending inference reservations, tool executions and runtime, and verify the task outcome against independent evidence. Do not treat a successful tool call as proof that the entire task succeeded. Reconcile all pending tools and inference usage, then close the agent runtime if present, before closing the task claim. Do not replay the old task, restore approvals or refund charges.

For each decision, write a private JSON file and run `jarvis agent reconcile --input FILE`; review the printed details and type `reconcile` to commit. The supported objects are:

- Tool: `{"operation":"tool","store":"/path/to/workspace","approval":"approval-id","outcome":"succeeded"}`
- Agent: `{"operation":"agent","store":"/path/to/workspace","task":"task-id","revision":1,"outcome":"succeeded","evidence":"independent evidence reference"}`
- Task closure: `{"operation":"close","store":"/path/to/workspace","task":"task-id","outcome":"succeeded","evidence":"independent evidence reference"}`
- Denied or expired parked proposal: `{"operation":"proposal_close","store":"/path/to/workspace","proposal":"proposal-id","evidence":"independent evidence reference"}`. After stopping all workers and inspecting the proposal and uncertainty records, this closes the parked task and runtime atomically with an audit event; it never requeues or grants approval. Unresolved inference or tool execution blocks closure. Pending, unexpired and approved proposals cannot be closed this way.

For a migrated guarded task that is still queued, reconciliation records the owner decision but does not make the old queue entry runnable or remove it. Its task ID cannot be re-enqueued, and updating its revision is rejected. After resolving all uncertainty, leave the original fenced; if additional work is justified, create a **new task ID** using the trusted-owner storage API, provision its policy, budget and fresh exact approvals, enqueue it, and configure its owner file and worker entry before restarting. This is new work, not an automatic replay or transfer of old authority. `create_task` and approval provisioning are trusted-owner APIs, not CLI commands; do not edit the database to bypass the fence.

Tool and agent outcomes are `succeeded`, `failed`, or `not_executed`; task closure additionally accepts `cancelled`. An `unknown` outcome is rejected and leaves the resource quarantined. Evidence is an owner assertion, not independently verified by the program; `succeeded` must never be selected merely because a step succeeded or no failure was observed. Closure requires no unresolved inference, tool execution, or agent runtime and atomically records the outcome, releases the claim and prevents replay. Unknown outcomes cannot close a task. Access to this command is a trusted-owner boundary, not an authentication mechanism. Reconcile inference separately; this command does not settle usage. Verify remaining pending rows and charges before restarting. Old backups can roll back these records and must be quarantined and independently reconciled.

### Scheduled worker

Run one queue pass with `jarvis worker --once --config worker.json`. The trusted
configuration is JSON: `{"store":"/path/to/store","owners":[{"owner":"/path/to/owner.json","config":"/path/to/agent-config.json"}]}`.
Each owner file is the existing `agent --owner` contract; its store must match
`store`. The worker validates the plans for this pass before claiming work.
Use `ROOT/worker.json` as the shared plan. Only this plan can skip an expired
foreground entry for the same task, revision and resource. A worker using an
alternate configuration cannot lower another worker’s priority by presenting an
expired copy. Within each priority, the worker follows file order
and runs at most one claim. Voice priority, queue admission, approvals and resource
locks still apply across the workspace.
A verified result closes the runtime and claim and releases its resource lock only
when the transactional budget and pending-work checks pass. Other outcomes or
uncertain work can retain the claim and require trusted-owner reconciliation; do
not automatically retry uncertain work. An external supervisor may invoke `--once`
periodically.

### Owner decision on a parked proposal

A trusted operator can run `jarvis agent proposal --socket /private/directory/daemon.sock --id ID`.
The CLI displays the stored task, revision, request, contract and expiry, then
requires `approve` or `deny` on stdin. Approval atomically matches the displayed
snapshot and queues the exact request. If another inference has settled since
parking, the approval is rejected. Deny the stale proposal and reconcile it
before starting new work. If the approval expires or a later charge settles
before the worker claims it, the request stays blocked for owner reconciliation.
Unrelated tasks can still run. The worker still requires a current claim
and broker policy approval. The daemon must be running; it reads and decides the
proposal through its own store connection. This does not authenticate the operator.
The store, terminal and stdin must be controlled by the trusted owner; UID or
socket permissions cannot distinguish the owner from another same-UID process.
Proposal data is plaintext; protect output and use non-secret data. The complete
owner configuration is bound by a deterministic SHA-256 digest, not stored as
configuration text. The digest is not encryption: low-entropy values may be guessed.
Legacy parked proposals without this binding cannot resume and require reconciliation.
A version-24 already-approved parked proposal also cannot resume after migration to
version 25: its new approval reference is unset, even if its old approval matches.
There is no supported command to reapprove or close this case. Stop all clients and
workers, preserve the workspace, and reconcile runtime, tool executions and inference
usage against independent evidence as described above. Keep the old task quarantined;
do not set the approval reference, reuse the legacy approval, or replay the old task.
If the owner needs to continue, provision a separate workspace only after accounting
for prior usage and effects, and create a new task and fresh approvals there. A new
workspace has separate limits; it must not be used to evade the original budget.
New proposals require task IDs of at most 1024 UTF-8 bytes; the existing request
and contract limits remain 65536 bytes each. Socket messages are capped at 1 MiB.
Older proposals with larger task IDs can exceed the transport cap and may require
trusted offline reconciliation; they are not silently rewritten.

### Local daemon (Linux)

Run `jarvis daemon --config worker.json --socket /private/directory/daemon.sock`;
use `jarvis client --socket /private/directory/daemon.sock ping` or
`enqueue TASK RESOURCE`. The daemon serializes socket requests and starts up to
the configured workspace capacity in worker children, polling every 500 ms (at
most 16 starts per poll). Only configured owners
can be executed; enqueue does not grant approval. The socket directory must be
owned by the effective UID and inaccessible to other users; Linux peer
credentials restrict clients to that UID. This is not isolation from tools or
other processes running as the same UID, which can access the store and socket.
Peer UID does not authenticate an owner or distinguish owner from executor;
that security boundary is deferred to R07. This is not a production boundary.
Do not run untrusted same-UID tools. Stop with SIGTERM or SIGINT; the daemon
cancels its worker and kills it after two seconds. In-flight effects can remain
uncertain and must be reconciled before recovery, never replayed automatically.
For workers it has reaped, the daemon retries only the exact reported claim when
the transactional pre-dispatch recovery guard succeeds, within its retry limit.
A crash before claim reporting, daemon restart, ambiguous effects, or exhausted
retries leaves the claim locked for offline inspection and reconciliation.
After a crash, inspect and remove the stale socket only after confirming no
daemon is running. SQLite access through other existing CLI commands is not
prevented; exclusive operation depends on the trusted operator.

Legacy mock-state keys outside `mock/<flat-id>` are not broker-accessible. To
move one, stop all clients and preserve a backup, then provide an input file to
`jarvis agent reconcile --input FILE` containing `operation: "mock_migrate"`,
`store`, an existing audit `task`, exact `from`, and a distinct canonical `to`.
Inspect the printed input and type `reconcile` to confirm. The transaction refuses
an occupied destination or a workspace with live authority, pending work, open
runtime, active queue or locks. It moves the value and classification unchanged,
records an audit event, and never rewrites old approvals or their bindings. Issue
a new approval for the new identity. This is a conservative offline operation,
not protection against another process with the same UID.

`jarvis client --socket PATH status` returns JSON pairs of queue state and count;
`inspect TASK` returns a state and revision pair, without task content, checkpoint,
or authorization material. These read-only commands do not authenticate the owner.

Trusted operators can use `client --socket PATH pause TASK REVISION CHECKPOINT`,
`resume TASK REVISION`, `cancel TASK REVISION`, `wait TASK REVISION KEY`, and
`event TASK REVISION KEY`. Wait parks a queued task only before dispatch; if a
worker claims it first, wait fails and does not interrupt or replay its work.
Pause applies only before dispatch; resume restores the prior wait or queue state.
Cancel of a running task retains its claim for reconciliation and cannot undo an
in-flight effect. Event requires the exact wait key and does not bypass approval
checks. A socket failure can leave the result of a mutation unknown; inspect state
before retrying. Same-UID peers are trusted, not authenticated as the owner;
any process with that UID can issue these commands or impersonate the daemon.
R07 must establish an authenticated authorization boundary before real
infrastructure or untrusted same-UID processes are introduced.
