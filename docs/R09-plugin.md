# Stage a delegated public formula

To correct a 13-unit bias on an already registered `alpha` host, search first with `jarvis memory catalog STORE alpha search offset`. If a tool already covers the need, use its pinned version. A missing grant is not a reason to create a replacement.

## Keep the criteria local

Prepare `owner.json` independently, in a trusted directory. Never include this file in a model request. The **canonical** host must match the selected workspace and host, even if the CLI uses an alias.

```json
{
  "host": "alpha", "name": "offset", "version": 1, "base": null,
  "operation": "remove-bias", "amount": 13,
  "checks": [[0, -13], [20, 7]]
}
```

All fields are required. `version` is the next positive `u32` manifest version for this host and name, including reserved versions. Set `base` to `null` only if no version is active; otherwise supply the active **bundle digest** and a changed program. Supply 2–64 public `[input, expected]` pairs of signed 64-bit integers covering at least two different inputs. Choose meaningful checks: Core can enforce their origin and compare results, not prove their adequacy.

The external proposal is one strict JSON object. For the file-based CLI, save it as `proposal.json`:

```json
{"code":"x 13 sub"}
```

The exact allowed program is `x N sub` for `remove-bias`, `x N add` for `add-offset`, or `x N mul` for `scale`. `N` is the owner's unsigned 32-bit amount in canonical decimal. Extra fields, duplicate keys, alternate expressions, commentary and proposed tests or grants are rejected. The CLI accepts regular UTF-8 files up to 64 KiB owned by the Core user, without symlinks at the file name, extra hard links or group/other write permissions. Protect their parent directories too.

```sh
jarvis memory stage STORE alpha proposal.json owner.json
```

This offline path makes no provider request. A gateway can pass the raw response string to `crate::memory::stage_delegated(root, host, proposal, owner_spec)` with the same trusted local criteria. The gateway must enforce its own request, privacy and spending policy before dispatch. `delegated-v1` identifies the import path, not an authenticated provider or author.

Core generates the fixed [formula manifest](R08-ace.md), probes the [isolated worker](R08-delegation.md#worker-boundary) and runs each check in a fresh worker. Only the program and one input reach the worker. On failure the transaction leaves no draft or partial verification. Success returns `state: "tested"`, `name`, `version` (manifest version, not `memory list`'s row number), `base`, `digest` and `checks_sha256`. The bundle digest binds the host, program, manifest, base, publication revision and ordered check digest. The owner can inspect the retained vectors with `manifest`.

## Review, publish and roll back

Use `DIGEST` and `CHECKS_SHA256` from that receipt. Compare `show` with the base and review the checks before approving. Use the same `STORE` and optional `--project NAME` immediately after `STORE` throughout.

```sh
jarvis memory show STORE alpha DIGEST
jarvis memory manifest STORE alpha DIGEST
jarvis memory approve STORE alpha DIGEST
jarvis memory grant STORE alpha DIGEST run-public CHECKS_SHA256
jarvis memory activate STORE alpha DIGEST
jarvis memory catalog STORE alpha search offset
jarvis memory run STORE alpha DIGEST 20
```

The last command returns `value: 7`. Neither verification nor a grant publishes the tool. Activation rechecks authority, evidence, base and worker availability in the same writer transaction as the hot swap. A competing publication invalidates a new candidate even if the old version later returns. On `factory_stale`, inspect the current version and stage a new revision with fresh checks. An existing `test` after quarantine must use the original vectors; changed criteria require a new version.

To roll back, grant the previously active, still approved digest again with its own evidence **after** the latest publication, then activate it. Retirement clears the old run grant. `ungrant`, `disable`, `revoke` and `remove` retain their [existing semantics](R08-ace.md#replace-or-withdraw). The formula is stateless and has no external effects. Broker reads and delegated jobs still require separate permissions. The private workspace, audit history and Core UID are trusted; memory recovery does not restore plugin authority.
