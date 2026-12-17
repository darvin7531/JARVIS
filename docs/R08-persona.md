# R08.3/4 — owner preferences and bounded consolidation

`jarvis memory persona STORE HOST COMMAND` uses a registered host or alias. The local store owner is trusted; this is not authentication against another process with the same filesystem rights. No model-specific state, arbitrary text, policy changes or inference calls.

- `show` returns consent, revision and per-choice counters. Disabled by default. `enable` starts an empty profile or keeps an enabled one. `disable` clears all choices and keeps the revision fence. Both advance the revision.
- `set REV KEY VALUE` explicitly confirms or corrects one preference, clearing contrary history for that key. `forget REV KEY` removes it. `feedback REV KEY VALUE positive|negative` records a single observation, not a rule. Use the revision returned by the previous command; on conflict review `show` rather than retrying blindly.
- Keys: `detail brief|detailed`, `language en|ru`, `tone formal|casual`. Each host has at most six choices with saturating byte counters. State is committed in the memory command transaction.
- `consolidate` reads that checkpoint, groups signals by key, suppresses conflicting support or negative evidence against a supported choice, and returns confirmed preferences plus separate review suggestions after two positive observations. Repeating it cannot promote, mutate or revive anything.
- `context` exposes only confirmed, uncontested defaults below the current request. `context KEY VALUE` previews a one-request override without writing it. Both return `null` while disabled. Core policy stays outside the editable profile.

This is a deterministic on-demand reduction, not the R06 queued Light/Reflect/Deep workflow. Foreground scheduling, live model switching, prompt adherence and same-model evaluation with/without memory require separate integration evidence. No claim of secure erasure from historical backups.
