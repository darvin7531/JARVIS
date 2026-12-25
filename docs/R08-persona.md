# R08.3/4 — owner preferences and bounded consolidation

`jarvis memory persona STORE HOST COMMAND` uses a registered host or alias. The local store owner is trusted; this is not authentication against another process with the same filesystem rights. No model-specific state, arbitrary text, policy changes or inference calls.

- `show` returns consent, revision and per-choice counters. Disabled by default. `enable` starts an empty profile or keeps an enabled one. `disable` clears all choices and keeps the revision fence. Both advance the revision.
- `set REV KEY VALUE` explicitly confirms or corrects one preference, clearing contrary history for that key. `forget REV KEY` removes it. `feedback REV KEY VALUE positive|negative` records a single observation, not a rule. Use the revision returned by the previous command; on conflict review `show` rather than retrying blindly.
- Keys: `detail brief|detailed`, `language en|ru`, `tone formal|casual`. Each host has at most six choices with saturating byte counters. State is committed in the memory command transaction.
- `consolidate` reads that checkpoint, groups signals by key, suppresses conflicting support or negative evidence against a supported choice, and returns confirmed preferences plus separate review suggestions after two positive observations. Repeating it cannot promote, mutate or revive anything.
- `context` exposes only confirmed, uncontested defaults below the current request. `context KEY VALUE` previews a one-request override without writing it. Both return `null` while disabled. Core policy stays outside the editable profile.

For local chat, `jarvis chat --config MODEL.json --persona HOST "question"` reads confirmed defaults from the configured budget workspace on each request. Every model in this configuration must be trusted local. The current request takes precedence. The option never retrieves notes or changes model selection. Omit it for chat without a profile. `ping` stays local to Core.

Add `"consolidate":["alpha","beta"]` to the worker config to opt in (up to 32 aliases in this store). After agent work, each idle worker tick processes at most one enabled, changed host. Feedback counters are the incremental input; conflict analysis and candidate selection use `consolidate`. `checkpoint` returns the saved report or null. No promotion without `set`; model context is derived from validated owner state, never from cached JSON.

The queue checks foreground work and capacity before reduction. A foreground arrival during a reduction waits at most for that bounded transaction before the next admission check. The queue records only a host/revision digest and status. A crash between queue close and memory commit leaves a missing report: the next idle tick rebuilds it without another task or promotion. Edits and opt-out erase the report transactionally. No inference, historical backup erasure or mid-transaction preemption.
