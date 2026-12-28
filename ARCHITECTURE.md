# JARVIS code map

Single-owner Linux Core. Rust modules share one authority boundary. A model, skill, retrieved note, tool response or remote worker never owns policy. Trust the Core UID and the owner configuration; local permissions do not encrypt secrets.

| Path | Responsibility | Regression entry points in tests/ |
|---|---|---|
| `web/`, `src/panel.rs`, `src/panel/`, `src/voice/browser.rs`, `deploy/web/` | Single-owner browser gateway and bounded Core commands. Explicit public-only cloud text or loopback. Owner-selected schemas can produce one inert proposal. The gateway binds approval to the session, exact arguments and approved server version, then charges the Core budget. Offline daemon and stateless stdio container are separate. | `r16_*`, `r17_*`, `fixtures/r16_*`, `fixtures/r17_*` |
| `web/team.py`, `web/team.js`, `src/panel/provider/batch.rs`, `src/storage.rs` | [R18](docs/R18.md) session-local plan, isolated public turns, explicit peer handoffs and synthesis. One workspace admission for each wave; independent settlement. Agent calls use R17 approval tickets bound to the team route. | `r18_batch`, `fixtures/r18_team.py` via `fixtures/r17_panel.py` |
| `web/agent.py`, `web/agent.js`, `src/panel/provider/tools.rs` | [R19](docs/R19.md) runs one session-bound investigation through single-turn R18 admission and R17 execution. Public [observations](docs/R19-observations.md) are replayed as data, never as new dispatch authority. | `r19_observations`, `fixtures/r19_loop.py`, `fixtures/r19_ollama.py` |
| `web/sessions.py`, `web/sessions.js`, `web/server.py`, `src/panel/provider.rs` | [R20](docs/R20.md) stores completed text pairs in the private owner volume, separate from Core authority and credentials. Only the gateway loads history; only an explicitly selected local destination accepts it. Core meters the serialized request. | `fixtures/r20_sessions.py`, `fixtures/r19_ollama.py`, `panel::provider` |
| `web/project_tools.py`, `web/project_worker.py`, `web/project_files.py`, `web/extensions.py` | [R21](docs/R21.md) checks the selected project policy revision before approval and dispatch. R17 tickets and Core charges cover both offline project IPC and target-bound GitHub/R12 reads. No model-facing host paths or command launcher in the gateway. | `fixtures/r21_project.py`, `fixtures/r21_files.py`, `fixtures/r21_jobs.py`, `fixtures/nodes_ssh.sh` |
| `src/deployment.rs`, `deploy/` | Offline owner maintenance, package activation and service definitions. Core backup creates quarantined copies; executable rollback never rewinds state. | `r15_deployment`, `fixtures/r15_*` |
| `src/center.rs`, `center/`, `storage/center.rs` | Single-owner terminal UI and redacted review queries; writes use Core queue, proposal and budget methods | `scheduler_worker`, `r09_context`, `r14_projection`, `r14_models`, `r14_memory` |
| `src/main.rs`, `daemon.rs`, `worker.rs` | CLI, local IPC and scheduled work; preserve worker identity and cancellation | `cli`, `daemon_active_crash`, `scheduler_worker` |
| `src/storage.rs` | `SqliteStore`, task revisions, claims, one-shot decisions, budgets, pending effects and recovery in `jarvis.sqlite3` | `storage`, `durable_proposal`, `shared_budget`, `recovery_cli` |
| `src/agent.rs`, `agent/composer.rs` | `run_owner_inner` ties the task to model proposals, bounded observation views and independent readback | `agent_model_loop`, `agent_observation_crash`, `agent_reconciliation` |
| `src/tool_policy.rs` | `discover_tools` filters visibility; `validate_request` and broker recheck actual calls | `scoped_discovery`, `tool_broker`, `isolated_executor` |
| `src/inference.rs`, `chat.rs`, `chat/context.rs`, `chat/inventory.rs`, `provider.rs`, `provider/wire.rs`, `secret_store.rs` | `route`, context admission before reservation, local discovery, Ollama NDJSON and Chat Completions SSE, usage and credentials | `router_policy`, `chat_security`, `provider_ollama`, `budget_safety`, `agent_model_loop`, `secret_store` |
| `src/memory.rs`, `src/memory/` | Core-only notes and verified episodes, scoped retrieval and pinned declarative bundles in `memory.sqlite3` | `memory`, `agent_model_loop` |

## Observation context

`model_observe` keeps each escaped, classified observation paired with its completed request. When a profiled model cannot fit the normal prompt, Core retries **admission** with zero-based `observation_index` references instead of repeated copies of the same view. For a repeated public read with a pinned tool version, the compact view keeps the request, count, latest observation and ordered event IDs. Core retains the originals behind a [scoped checkpoint](docs/R09-context.md) until completion or reconciliation. A rejected compact prompt causes no model dispatch or token reservation. The original observation remains the input to independent verification.

The `mock_decision` checkpoint records the revision and up to 32 successful outcome event IDs in the decision transaction. These are audit references, not saved output or authorization to resume. The existing one-shot recovery checks still apply.

## Observation verification

`src/verification.rs` evaluates V0 after the existing exact claim check. `agent::observe_inner` obtains a separately approved read or the isolated runner evidence. A contradictory read returns REWORK; absent readback or failed independent evidence returns INCONCLUSIVE. Unsupported verification is BLOCKED. Only PASS can finalize as verified or seed memory. The checkpoint stores the criterion, owner-contract binding, revision and next action in the same commit as the result; it does not persist the raw readback. The binding is not evidence itself. A tool error before that commit still requires reconciliation. No verdict grants a retry or replaces owner approval. Regression: `tests/agent_observation_negative.rs`.

For a read-only public `model_observe` task, the owner may set `review_expected` to an exact string (at most 2048 bytes). This is separate from legacy `expected`. All configured models must be trusted local, with the budget in the task store. After V0 passes, V1 gets one fresh claim-only request containing the objective, resource, expected string and matching readback, not the executor transcript, memory or tools. It shares the deadline and token ledger. Missing or malformed output cannot approve. Even PASS cannot override a mismatch. A failed gate does not retry the operation. This is not a general code reviewer or a separate model trust boundary.

## Boundaries and next steps

An unknown effect stays pending until reconciled. Record task completion before optional memory capture; memory failure never retries a tool. Task restore is not memory restore. See [R08](docs/R08.md) and [runner limits](docs/r07-runner-local-read.md). The isolated CI fixture is not a production host adapter.

R08 extends records and skills in place. Separate verification, scoped discovery and child isolation precede new executable extensions. Prove the first authorized read-only host integration after minimal isolation, not at deployment. R09 adds measured context and model profiles; privacy checks must precede real cloud delegation. Only then split large modules, preserving interfaces, migration paths, atomic decisions and regression tests. No new queue, policy engine, registry or dependency is required for note revisions.
