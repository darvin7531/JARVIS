# R08.V — repairing an observation report

For `jarvis agent --owner OWNER.json --config CONFIG.json`, use these owner fields to allow one correction after a rejected report:

```json
{
  "mode": "model_observe",
  "review_expected": "ready",
  "max_steps": 3,
  "max_failures": 2
}
```

This example leaves one executor step after a read and a claim. `max_failures` defaults to 1 (no correction). Higher limits never allow a second correction. A normal PASS needs no extra call. `review_expected` is the owner's exact string, at most 2048 bytes, independent of legacy `expected`. It requires a public, read-only flat mock resource, distinct one-shot approvals for observation and verification, trusted-local models and the task store's inference budget. Grants, write, inert and runner operations cannot enter this path.

## What the verifier can accept

1. Core compares the claim with the original observation and checks a separately approved broker read (V0). Missing readback or failed independent evidence is INCONCLUSIVE. Changed state is REWORK for the owner, not permission to retry a tool. Without a correction budget, a false claim still stops before verification dispatch.
2. After V0 passes, V1 receives the objective, resource, exact owner criterion and independent readback in a fresh claim-only request. No tools, memory, executor history or previous reviewer response are included. A model PASS cannot override a mismatch. BLOCKED, INCONCLUSIVE and malformed reviews stop the loop.
3. Only a false claim or a V1 REWORK with matching independent evidence and matching owner criterion can trigger a correction. Core reserves the next durable decision while retaining `pending`, then records `rework_requested` before asking for a revised report. The executor receives the objective and untrusted observation, not the protected criterion. Its claim must encode exactly `observed` and a nonempty `reason` of at most 512 bytes. A tool proposal is never dispatched.
4. Core repeats V0 on the corrected claim and the same evidence. Only an exact match reaches a fresh V1 review, now with the explanation marked untrusted. Only final PASS permits `verified` and optional memory capture. The result describes the observation time; no additional read or other tool effect is performed during correction.

The correction and reviews use the same configured inference admission, token ledger, task deadline, cancellation and worker claim. Reviews consume tokens, not executor steps. There is no separate paid model route. The configured local provider is an operator trust assumption; separate contexts do not prevent correlated model errors or guarantee resistance to malicious text.

## Audit and recovery

The existing task event stream records tool intents/outcomes and decision reservations. `verification.checks` records the ordered Core phases (`v0`, `v1`, `rework`) and verdicts. A `rework` PASS means only that the report parsed; it never completes the task. The result and final checks commit together. The intermediate checkpoint is audit data, never a resume token. A crash between step reservation and audit insertion leaves a pending step, not a dispatch right. An unresolved provider charge, uncertain effect, lost claim or failed checkpoint cannot finalize success. Reconcile interrupted work before another revision; restarting the same revision does not repeat the operation.

The event's task and revision, criterion and frozen owner binding identify the check. `verification.evidence` records source, classification and capture time in Unix milliseconds. For a public broker read the SHA-256 covers the exact independent bytes, including an empty string. For the isolated runner it identifies the verified fixture. Missing evidence is represented by `null`. For sensitive reads the digest is `null` because guessable values can be recovered by comparison. The verification record contains neither raw readback nor model prose. Existing first-read checkpoint retention is unchanged.

`tests/agent_model_loop.rs` exercises the CLI, configured HTTP provider fixture, broker, token ledger and restart refusal. `tests/agent_observation_negative.rs` distinguishes missing, empty, changed and sensitive evidence. These tests establish control flow and accounting, not real-model review quality or general-purpose code auditing.
