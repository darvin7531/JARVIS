# Read-only workflows

Use `jarvis workflow` for a known set of public mock checks. The owner chooses each resource, the exact expected value and the limits. A separate plan groups these checks into waves. Each child is a deterministic observation agent with its own task, queue claim, runtime and two broker reads per complete attempt. No model is called. No interpreter, generated commands, new tool grants or external targets are involved.

## Run a check

Use a private workspace with an existing tool budget and populated public mock state. Choose a fresh workflow ID. In `owner.json`, replace the store and set `expires_unix` to a future Unix timestamp no more than one hour away. The zero below deliberately fails admission until replaced.

```json
{
  "store": "/path/to/workspace",
  "id": "health",
  "expires_unix": 0,
  "max_calls": 8,
  "max_bytes": 128,
  "children": [
    {"id":"api", "resource":"mock/api", "expected":"ready"},
    {"id":"db", "resource":"mock/db", "expected":"ready"},
    {"id":"detail", "resource":"mock/detail", "expected":"healthy"}
  ]
}
```

`plan.json` can propose ordering, conditions and retries but cannot set the workspace, approvals or expectations:

```json
{
  "waves": [
    [
      {"id":"api", "request":{"tool":"read", "action":"read", "resource":"mock/api", "data_class":"public", "arguments":{"text":""}}},
      {"id":"db", "retries":1, "request":{"tool":"read", "action":"read", "resource":"mock/db", "data_class":"public", "arguments":{"text":""}}}
    ],
    [
      {"id":"detail", "when":"any_failed", "request":{"tool":"read", "action":"read", "resource":"mock/detail", "data_class":"public", "arguments":{"text":""}}}
    ]
  ]
}
```

1. Run `jarvis workflow prepare --owner owner.json --plan plan.json`. This validates the entire graph, stages the parent and parks each child in the existing task queue. Only the published parent revision can start work. Repeat an interrupted preparation with the same files. No approval is issued by preparation.
2. Use `jarvis agent approve --input approval.json` separately for each desired call, reviewing the exact request. An example file for the first read follows; replace both placeholders as above. Repeat with `:verify` instead of `:read` for the independent readback. For `db` supply both pairs, attempts `1` and `2`. Task IDs are `wf:WORKFLOW:CHILD`, revision `1`; the call ID is the approval ID `wf:WORKFLOW:CHILD:ATTEMPT:PHASE`. The attempt starts at `1`. A missing ID blocks the wave before claiming; existence alone is never permission.
3. Run `jarvis workflow run --owner owner.json --plan plan.json`. Use `step` in place of `run` to execute one ready wave and stop before the next dispatch. Repeat `run` with the same files to continue. Only a final `verified` report means the workflow passed. `prepared` and `paused` indicate lifecycle progress only.

```json
{
  "store":"/path/to/workspace", "task":"wf:health:api", "revision":1,
  "approval":"wf:health:api:1:read", "expires_unix":0,
  "request":{"tool":"read", "action":"read", "resource":"mock/api", "data_class":"public", "arguments":{"text":""}}
}
```

## What the join guarantees

- Files are regular JSON files of at most 64 KiB each. IDs contain 1–32 ASCII letters, digits, underscores or hyphens. Every owner child occurs exactly once. There are 1–16 nodes and 1–4 distinct resources per nonempty wave. There are no back edges, recursion or open-ended loops. Only registry-validated `read` requests for the exact public flat mock key and empty text are admitted.
- `max_calls` is the plan allocation, at most 64. Preparation reserves two slots per possible attempt, including all branches. This is a static ceiling, **not** a hold on the shared workspace balance. Each actual admission atomically consumes its own approval, workspace charge and intent in the broker. Another task can exhaust the balance before verification. `max_bytes` bounds each accepted observation in UTF-8 bytes (1–2048), not SQLite's internal allocation. A missing value differs from an empty string. Reports contain metadata and public evidence digests, not observation text. Do not label secrets public.
- One coordinator per workspace runs at a time. Disjoint children run in scoped threads up to the existing scheduling capacity (default one). To exercise parallelism, provision capacity of at least two using the [offline scheduling controls](../README.md#offline-scheduling-controls). Do not assign workflow child IDs to other workers. Queue claims, locks, revisions, restore quarantine, approval expiry and cancellation remain authoritative. A lock conflict or missing approval returns `blocked`; after resolving it, repeat `run`. Already completed siblings are not dispatched again.
- Every wave joins before the next. `when` defaults to `always`; after the first wave `any_failed` selects a failure in the immediately previous wave and `all_passed` selects no failures there. Skipped children do not count as failures. A later branch cannot erase an earlier failure. `partial` means at least one match and at least one failure; `failed` means no match. Both exit nonzero.
- V0 checks the observed value against a separately approved read, including the existing independent evidence check in isolated executor mode. A verified observation can establish a **mismatch** with the owner's expectation: the child finished its observation, but the workflow check failed. Only this known mismatch permits another attempt (0–2 retries, new IDs, a reserved runtime step). An absent, oversized, denied or contradictory result never passes or triggers retry. Such unverified agent results retain their claim for owner review under the existing task engine; dependent work can remain blocked until closure.

## Stop and recover

`jarvis workflow cancel --owner owner.json --plan plan.json` marks the parent cancelled and cancels outstanding child claims. Repeat it if interrupted. SIGINT, SIGTERM and deadline checks also stop further dispatch when observed. The parent revision arbitrates concurrent completion and explicit cancellation. Checks cannot retract an admitted operation, interrupt every blocking call or make signal delivery atomic with a commit. A running cancellation retains the resource lock for review.

The parent and child tasks bind the parsed inputs and executor settings. Changing them requires fresh work. A completed child is read from its revision-bound checkpoint and broker outcomes, not re-executed. A running child without a result or an uncertain broker outcome stops the join with `reconciliation_required`. Never restart the batch with new IDs to bypass an unknown effect. Follow [trusted-owner recovery](../README.md#trusted-owner-recovery-command): stop all clients and dispatched workers, preserve a backup, inspect independent evidence and reconcile the tool, agent and claim in that order. Closure does not synthesize a missing result, refund charges or authorize replay. A proven pre-dispatch claim can use the existing offline scheduler recovery rules.

## Compare against the normal loop

In GitHub Actions run `cargo test --locked --test r09_workflow -- --nocapture` and `cargo test --locked --bin jarvis workflow::tests -- --nocapture`. The comparison runs the configured `model_observe` CLI against a disposable loopback peer and the workflow CLI against equivalent isolated copies of the same public fixture. It checks matching V0 evidence, result, tool charges and settled inference usage, and prints elapsed microseconds per invocation (excluding preparation and provisioning). The peer supplies synthetic token counts. In the pinned Ollama job, `compare_pinned_model_and_rules_first_read` repeats the comparison with genuine model decisions and settled usage. Compare the `pinned=true` rows only within one run. Both paths must consume exactly two broker approvals and return matching evidence. This pair measures one read, not general model quality or billable savings. The subprocess regression stops two live claimed children between the first read and verification, then exercises cancellation, SIGTERM and process death.
