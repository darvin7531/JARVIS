# Reviewing a diagnostic before sending it

Start with a current, owner-controlled task. In its private workspace, the presence of `local-only` blocks both outbound paths. No grant is installed by default. Local `chat` does not use this transport or fall back to it.

```sh
jarvis privacy preview WORKSPACE diagnostic.json
```

```json
{"task":"case-a","revision":1,"session":"owner","child":"analysis",
 "observations":[{"host":"alpha.internal","port":5432,"error":"refused",
 "class":"internal","evidence":"obs-3"}]}
```

The preview contains a new request ID, a scoped host alias, port and fault category. `refused`, `timeout`, `unreachable` and `tls` are the accepted categories. Supply opaque local evidence IDs, not file contents. The same address within this delegation gets the same alias. An exact alias can refer to several observations; ambiguous results fail closed. Changing the task, revision, session or child changes the namespace. Only public or internal structured diagnostics are supported. The parser drops `password` and `authorization` fields and rejects unknown fields, attachments, free-form messages and sensitive records. No pattern detector is relied on to sanitize arbitrary text. Ports and fault combinations can still be identifying: inspect the projection before authorizing it.

For a local proposal, `jarvis privacy resolve WORKSPACE reply.json` accepts the same four scope fields plus `request`, `host` (the alias) and `action` (`check_listener`, `check_route` or `check_certificate`). It returns a local evidence reference and never executes the action. `jarvis privacy revoke WORKSPACE reply.json` revokes the whole namespace. Start a fresh session after revocation or expiry. `privacy.sqlite3` retains the random namespace secret and opaque evidence references for at most 24 hours of use; expired links are rejected and cleaned on next access. Keep the workspace private. Do not copy this sidecar or the grant into a restored workspace. A Core backup does not restore authority. Missing mappings require a new preview and review. Arbitrary same-UID filesystem rollback is outside this boundary.

## Single-request delegation

`send` requires a trusted local T1 privacy model in `WORKSPACE/privacy-model.json`, with internal text enabled and the same workspace token budget. The model reviews only the preview and can veto it. The outbound request is constructed from closed types and checked again after serialization. A single-use owner grant in `WORKSPACE/egress.json` must be a regular, owner-only file, with matching scope, preview ID and an expiry no more than an hour ahead. Example for a **loopback test peer** (replace the request and expiry):

```json
{"task":"case-a","revision":1,"session":"owner","child":"analysis",
 "request":"PREVIEW_ID","transport":{"fixture":18080},"model":"fixture",
 "token_limit":20000,"max_calls":1,"microusd_per_token":3,"max_microusd":12288,"expires":0}
```

`jarvis privacy send WORKSPACE diagnostic.json` uses the original input, not a model-edited preview. An explicit `audit` field in the original input requests an independent review of one proposed action, checked against the first diagnostic. A V2 recommendation is not a trusted verdict. For plugin development replace `observations` with `"formula":{"operation":"remove-bias","amount":13}`. Before preview, prepare `WORKSPACE/formula-owner.json` with the local target, base, version, intent and withheld test vectors. Run `jarvis privacy stage WORKSPACE formula.json` after reviewing and granting the preview. The preview binds the exact owner file. Changing it, even while the provider responds, requires a new preview and grant. Only the arithmetic intent crosses the boundary. The result goes through [delegated staging](R09-plugin.md), not activation or execution on a host.

A live grant is a separate owner decision. For HTTPS the local filter must also have a [current full calibration](R09-model.md) with `privacy` in `verified_roles`. A declared role or a successful smoke test alone cannot authorize transmission. The only HTTPS target is `api.openai.com/v1/chat/completions`, with `transport.openai` set to a credential **reference** in `WORKSPACE/credentials` (SecretStore), and model `gpt-4.1-mini` or `gpt-4.1`. Do not put keys in JSON, arguments or logs. Confirm provider, data handling, model and price independently. The operator sets an integer ceiling in micro-USD per token for both directions. The configured amount is an accounting estimate, not the provider invoice or an enforced remote spending limit.

After local review, a missing, unreadable or malformed credential blocks HTTPS before consuming the grant or reserving the 4096 outbound tokens. The local review still counts against the workspace budget. The outbound reservation includes 256 completion tokens. Each new turn needs a new reviewed grant. Missing usage or interrupted dispatch leaves the reservation unresolved. Reconcile with provider records before further use; never replay an uncertain request. Revocation does not retract data already sent.
