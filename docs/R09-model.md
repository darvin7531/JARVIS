# Choosing a local model for a role

Use `jarvis models --config chat.json --model local` to check a local listing without spending tokens. A listing says nothing about whether the model follows a tool contract. To require measured results before use, add `roles`, `context` and `calibration` to the model entry in your owner-controlled configuration. For example:

```json
{
  "models": [{
    "name": "local", "tier": "t1", "provider": "ollama", "port": 11434,
    "trusted_local": true, "trusted_no_truncation": true,
    "capabilities": ["text"], "allowed_data": ["public", "internal"],
    "roles": ["conversation", "executor", "reviewer", "privacy"],
    "context": {"window_tokens": 4096, "template_tokens": 128},
    "calibration": {
      "revision": "local-build-17", "quantization": "Q4_K_M",
      "backend": "local-server-build-5", "template": "template-v3",
      "mode": "structured_json", "prompt": "standard"
    }
  }],
  "limits": {"max_tokens": 256, "timeout_seconds": 120},
  "budget": {"workspace": "/srv/jarvis/workspace", "max_input_tokens": 3840, "limit_tokens": 131072}
}
```

Use an existing private workspace and its actual token limit. Replace the example identities with immutable references to the installed weights, quantization, server build and template, including any external sampling configuration. These are owner assertions: neither loopback nor a stable model name attests to locality, version or truncation behavior. Do not put credentials in the identifiers. Pin the deployment independently and update the references when it changes.

```sh
jarvis bench --config chat.json --model local smoke
jarvis bench --config chat.json --model local full
```

`smoke` sends one synthetic prompt. `full` starts with that check, then probes context retention and the configured roles. Bench never sends a user prompt, persona, workspace content or real tool result. It never executes a proposal. Each request uses the normal workspace reservation, context, timeout, cancellation and settlement path. Synthetic fixtures use `public`, or `internal` for an internal-only profile. Unknown usage blocks further work under normal budget rules. Bench is explicit: ordinary chat, inventory and agent requests do not start a hidden calibration.

**Activate only after reviewing the report.** Copy the integer `run` from the full report into `models[0].calibration.run` in this example. The command's exit status describes execution; read `cases`, `regressions` and `verified_roles` for suitability. A smoke run, missing pin, stale fingerprint, aborted run or failed role cannot authorize that role. The profile binds the selected model entry except the run pointer, the default language, limits, budget, tool catalog and suite version. A different endpoint, revision, template, mode or budget needs a new measurement. The owner must change the identity for an out-of-band backend replacement.

```sh
jarvis bench --config chat.json --model local show
jarvis chat --config chat.json --role conversation 'Explain this status.'
jarvis bench --config chat.json --model local stats
```

## Routing and compatibility

Exact `ping` remains deterministic T0. Other requests use the existing T1–T3 classifier or `--tier`. `--model` can override tier but must name exactly one model. It cannot override role, runtime, capabilities, data policy, profile admission or workspace budget. `--role` defaults to `conversation`; it selects a text route, not a way to invoke a tool. `vision` is rejected by this text transport. A `roles` list alone restricts the model without requiring measurements. Omitted roles retain the legacy behavior. When calibration is configured for a tier and role, automatic selection considers only measured entries for that pair, in configuration order. A failure after dispatch is not retried on another provider.

On the Ollama `/api/generate` route, an empty argument or immediate EOF on `--stdin` returns `invalid_prompt` before reserving tokens. Ollama treats an empty prompt as a model load. Chat Completions routes still accept an empty user message.

Agent decisions, final observation reports and corrections after REWORK use `executor` with or without a context profile. The independent V1 check uses `reviewer`; discovery choices use `router`. Reflection uses `memory`, formula generation uses `developer`, and the local privacy gate uses `privacy` with no persona. These last three choices stay within 48 output tokens, 10 seconds and 256 output bytes, or smaller configured limits. `planner`, `auditor` and `summary` are also available as explicit chat roles. A model may serve multiple roles sequentially. No role changes approval, verification or broker policy.

| `calibration.mode` | Decision format |
| --- | --- |
| `structured_json` | Schema-guided proposal or claim on Ollama or `chat_completions`. |
| `native_tools` | `provider: "chat_tools"`; an executor requires `text` and `tools`. One native function request, no parallel calls. Claims stay JSON. |
| `text_actions` | One line: `ACTION ["read","read","mock/item","public",""]`, `CLAIM "ready"` or `CONTINUE`. |
| `guided_selection` | One line: `[0,"mock/item","public",""]` selects the first advertised tool/action pair. Same claim and continue forms as text actions. |
| `reasoning_only` | No executor role or tool decision. Use for text, classifications and reviews. |

Text and guided decisions accept at most eight advertised actions. The model supplies the resource, class and text. These modes change decision encoding only; final claim-only and constrained choice calls still use a JSON schema. The parser rejects extra fields, duplicate JSON keys, malformed arguments and mixed decisions. Both raw and normalized responses have byte limits. The existing broker remains responsible for authorization and exact argument checks.

## What the measurements mean

Suite 1 uses exact answers, separate fixed and holdout cases, and a synthetic read, terminal observation and denied-read recovery for executors. Other role checks cover missing evidence, injected instructions, scope, deletion, public versus secret data, discovery pages and checkpoint facts. These are small, independent fixtures; a pass does not establish general task competence or security. For the actual broker and independent readback path see `tests/r09_model.rs` and `tests/agent_model_loop.rs`.

`practical_input_tokens` is the highest provider-reported input count on a successful key-recall probe, not the advertised window or a maximum. The probes use short and long padded inputs bounded by the configured admission guard and a 16,384-unit ceiling. Incorrect short recall or smoke disqualifies all roles. If only long recall fails, `input_cap` narrows future admission to the short prompt byte count; otherwise normal context limits apply up to that ceiling. Admission still counts template, system and wire schema and reserves the output. A missed probe is not a measured zero.

To compare a candidate, keep a copy of the active config, leave its `run` in the candidate and change `prompt` to `compact` or change the mode. Run `full` again. The compact profile adds a short contract reminder. Comparisons require matching model, tool versions, roles and budgets; `chat_tools` and `chat_completions` may be compared on the same endpoint. A newly failed baseline case blocks the candidate. A run never replaces an existing report or edits the configuration. To roll back, restore the saved config and run pointer. To measure a changed identity from scratch, remove `run` first.

`stats` groups observed production calls for the pinned run by role and standalone versus agent work. The sample unit is one standalone call or one task revision. Only a terminal Core checkpoint with a settled runtime counts toward the verified fraction; standalone output and pending work remain unverified. `errors` counts inference/format failures, `agent_failures` is the runtime counter, `retries` counts explicit report rework requests and `escalations` counts upward tier changes. Time to verification starts at the first recorded inference for the revision. `core_peak_kib` covers the Core process high-water mark among retained context samples. Unreported cache use, provider RAM and VRAM are null. The Ollama workflow separately reads the container memory peak when available.

For advisory pricing, add `calibration.tariff` with nonnegative `input_usd_per_million` and `output_usd_per_million`. This is not a spending grant. Tokens and USD per verified result divide the whole cohort's task costs, including failed attempts and review, by verified results. Overlapping role groups must not be summed. No success, missing usage, or a missing tariff for price yields null. A separate budget workspace cannot establish the owner workspace's task outcomes.

`model.sqlite3` in the private budget workspace stores benchmark reports, reservation IDs, context measurements and counters, not prompts, model output or task text. `jarvis.sqlite3` remains authoritative. Keep the two stores paired; the measurement sidecar is outside the task backup. On loss or independent restore, recalibrate in a consistent workspace. Recording follows settlement, so a crash can leave missing telemetry. A telemetry error never refunds a charge or authorizes a replay.
