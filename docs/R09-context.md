# Read checkpoints and side questions

Run `jarvis context inspect WORKSPACE` to see the last 256 profiled requests, newest first. Each sample includes the input estimate, reserved output, section sizes, compaction flag, settlement outcome, latency and available usage. `cache_tokens` and `reasoning_tokens` are subsets of input and output, not discounts or extra charges. A total is null if any retained request lacks that counter. The inspector does not return prompt text. A reported cache hit never expands the context window or grants permission to reuse prior state.

To compact before the hard limit, set `preferred_input_tokens` inside the model's `context` profile. Set `prefer_compact: true` there to request the shorter observation projection at every eligible turn. Set these before starting the task; they are part of the checkpoint binding. The inspector reports `owner`, `preferred_input` or `input_limit` when a smaller view was used. `tool_context` distinguishes an offered catalog from a claim-only turn. The preference never relaxes admission or removes mandatory state.

For a long `model_observe` diagnostic, set `checkpoint_after_reads` in the trusted owner file **before** starting. For example, with seven provisioned observation reads, a separate `read_approval` for verification and `max_steps: 8`, use `"checkpoint_after_reads": [2, 5]` to stop after the second and fifth completed reads. A stop prints `awaiting_resume`, the revision, read count and ordered outcome event IDs. It is not a verified result. An earlier claim can end the loop before a planned stop.

```sh
jarvis agent --owner owner.json --config a.json
jarvis side status --owner owner.json
jarvis side original --owner owner.json --config a.json --outcome 17 --offset 0
```

Replace `17` with an ID from `outcomes`. `original` reads a saved public observation at a UTF-8 byte boundary, up to 256 original bytes per page. Follow `next_offset_bytes` until null. The text is an escaped untrusted view: backslashes are doubled and control and non-ASCII characters use `\u{hex}`. Only the matching owner, configuration and outstanding checkpoint can resolve an ID. Neither command calls a model or consumes an approval.

## Continue once

Before approval, stop the old workers, daemons and provider/executor processes and independently reconcile their outcomes. Inspect the displayed contract, checkpoint, budgets and configuration on a private terminal. `approve` authorizes one continuation. `deny` leaves the checkpoint in place. Process isolation and stopping an already dispatched operation are operator responsibilities.

To keep the model:

```sh
jarvis agent authorize-resume --owner owner.json --config a.json
jarvis agent --owner owner.json --config a.json
```

At a subsequent pause, to change models instead:

```sh
jarvis side switch --owner owner.json --config a.json --to b.json
jarvis agent --owner owner.json --config b.json
```

`switch` is an explicit owner operation, never a side-chat reply. Both files must describe one trusted local model. Use a different name, optionally a different port and an equal or larger context window. Keep the protocol, roles, data policy, template allowance, capabilities, generation limits and workspace budget identical. The uncalibrated window reservation must fit the remaining ledger. For measured profiles, point to the replacement model's own calibration run; the inference path checks the run and its admitted roles at dispatch. A configuration edit alone cannot authorize continuation. The switch itself makes no model request.

## What the checkpoint protects

Long history applies to direct, public, in-process `mock/KEY` reads with `additional_approvals` or an explicit pause list. All configured models must declare context bounds and trusted local, non-truncating operation. The inference ledger must be in the task workspace. Pauses must be strictly increasing, one-based, covered by the ordered observation approvals and below `max_steps`. Scheduled workers, diagnostic grants, external executors, sensitive observations and mixed-action runs cannot opt in. Single-observation runs without requested pauses keep the existing first-read protocol.

- Core saves the originals after each completed read, up to 31 reads of 16 KiB each. It checks the ordered successful broker outcomes against the designated approval IDs and exact request. Verification has its own unconsumed approval. A checkpoint, tool description or model claim grants no tool access.
- The binding covers the owner, model configuration, saved history, task evidence metadata, approvals, runtime limits and inference ledger. Approval compares the displayed state again within the transaction. Taking a checkpoint requires the live process token or a one-use owner authorization with matching tool budget. Pending tool or inference intents, resource conflicts, stale revisions and restored-task quarantine block continuation. Even unrelated inference can invalidate the saved ledger; avoid other model calls during a pause.
- Each model decision uses the original objective, scope, revision, current tool version and ordered outcome references. The composer searches older originals newest first for a literal objective term and includes a bounded excerpt with its event ID and byte offset. It reloads scoped tool definitions and rechecks selected skill versions rather than granting access from saved text. If the full request does not fit, repeated reads become a count and references plus the latest view. Every rebuild uses the originals, not an earlier summary.
- A final truncated view produces `agent_observation_truncated`. If compact input plus schema, template and output reserve still cannot fit, admission returns `budget_exceeded` before another inference reservation or dispatch. A claim must match the original value and pass independent readback. `jarvis context inspect WORKSPACE` reports sizes and usage without observation text.
- Taking a checkpoint consumes its restart permission before the next decision. Its bodies remain available to Core through compaction. A new completed read supersedes it. The terminal claim or owner reconciliation clears saved bodies, not the audit trail or charges. This is logical deletion, not erasure of backups or SQLite free space. A crash outside an unconsumed safe point, a failed admission after taking it, or an uncertain operation requires reconciliation; never retry the effect on the strength of a summary.

## Ask without changing the task

```sh
jarvis side ask --owner owner.json --config local.json --input question.txt
```

Each question is a fresh, one-turn session. Use a nonempty regular UTF-8 file of at most 4096 bytes and a public task. The local model must permit `internal` data and the `conversation` role. Only the question and a progress snapshot (revision, steps, pending and terminal flags) enter its prompt. No tool schema, task body, memory, approval, observation or prior answer is supplied. Tool proposals are rejected. The bounded reply is marked untrusted; it is never merged into the task. Change the contract through a separate owner revision, not a side question.

A side call uses the same workspace inference budget, with a separate random session ID for accounting. Active or paused pending work, running workers and queued foreground tasks take priority. A pending or approved worker proposal also blocks side calls until it is resolved or expires. A new charge would invalidate its saved budget position. Use `side status` while the model is unavailable. A failed side request with unknown usage still requires normal budget reconciliation.

`tests/r09_context.rs` uses a synthetic loopback peer and real CLI processes to exercise 8K and 32K windows, repeated compaction, scoped retrieval, model replacement, stale-state refusals and side-session isolation. `src/agent_model_resume_tests.rs` includes a killed process at a profiled checkpoint. These fixtures exercise protocol and storage behavior, not a particular model's reasoning or a server's claim that it never truncates input.
