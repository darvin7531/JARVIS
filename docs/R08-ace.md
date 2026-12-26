# R08.5 — versioned public formulas

Use this path to publish one reviewed `formula-v1` calculation in a private workspace. For example, an instrument with a five-unit bias needs a correction of `x 5 sub`. The owner supplies public integers; there is no sensor, filesystem, network or host API in the formula. This uses the existing [isolated worker](R08-delegation.md#worker-boundary), not a general code loader.

## Prepare a candidate

Choose a fresh skill name on the canonical host (here `alpha`), not an alias, Core tool name or `verify-host`. Save this JSON as `offset.json`, replacing the digest placeholder with the lowercase SHA-256 of exactly the UTF-8 bytes after the second `---\n`. For this example the bytes are `x 5 sub` without a final newline (`printf %s 'x 5 sub' | sha256sum`).

```json
{
  "plugin": "formula-v1",
  "SKILL.md": "---\nname: offset\ndescription: Correct a five-unit sensor bias\n---\nx 5 sub",
  "manifest": {
    "id": "offset", "version": 1, "host": "alpha", "abi": "formula-v1",
    "artifact_sha256": "<body digest>", "source": "SKILL.md", "provenance": "owner-local",
    "dependencies": [], "tool_id": "skill.offset", "entrypoint": "eval(i64)->i64",
    "requested": ["run-public"], "data_class": "public",
    "limits": {"bytes": 1024, "instructions": 64, "stack": 16, "timeout_ms": 2000},
    "state": "stateless", "tests": "owner-v1"
  }
}
```

`version` is a positive `u32`, unique per project, host and ID even after revocation. The guide and its one tool share that version. `tool_id` must be `skill.` plus the guide name. The remaining profile fields are fixed. Unknown fields, self-grants, extra resources, alternate limits, dependencies and state migrations are rejected. `owner-local` describes the import path; it is not an authenticated author signature.

## Verify, grant and publish

Use `jarvis memory ACTION STORE HOST ...` below. The same optional `--project NAME` goes immediately after `STORE` on every command. Keep the owner’s expected results separate from the bundle; for this example `checks.json` contains `[[0,-5],[4,-1],[8,3]]`.

```text
draft    STORE alpha offset.json
show     STORE alpha DIGEST
test     STORE alpha DIGEST checks.json
manifest STORE alpha DIGEST
approve  STORE alpha DIGEST
grant    STORE alpha DIGEST run-public CHECKS_SHA256
activate STORE alpha DIGEST
catalog  STORE alpha search offset
catalog  STORE alpha inspect skill.offset DIGEST
run      STORE alpha DIGEST 8
```

Use the **bundle digest** from `draft` throughout, not the artifact hash or the local row number returned as `version`. The bundle digest covers the canonical host, full snapshot and manifest. Catalog `version` is this pin. The last call returns `value: 3` with the pin and `untrusted: true`.

`test` compares 2–64 owner cases with at least two distinct inputs in fresh workers. Only the integer input and code reach the worker. `CHECKS_SHA256` identifies the compact JSON array of pairs, in order, as returned by `test`. `manifest` shows the owner the retained vectors, proof and execution grant; catalog detail exposes the declared manifest, not the vectors. Review the document and the checks before approving. Core cannot prove that the owner chose independent, sufficient test cases. Descriptions and results remain untrusted data.

`grant` binds the reviewed digest and evidence in the selected workspace. It does not publish or allow delegation. A separate `delegate STORE alpha grant DIGEST delegate-public` is required after activation to create [delegated jobs](R08.md#delegated-public-calculations). The runtime rechecks the bundle, evidence, approval and grant on active lookup. Catalog search derives from that same active set; it never grants permission.

## Replace or withdraw

Stage another version with the same ID and a new version number. Repeat the checks, approval and grant for its own digest. `activate` probes the worker with input zero again before retiring the previous version and publishing the replacement in one SQLite transaction. If the sandbox fails, nothing is replaced. No Core restart or separate index update is needed. A direct owner call holds the writer lock through evaluation; a concurrent change waits for that bounded call. An outstanding delegated claim stays pinned and is cancelled on retirement. An already accepted result and its charge stand. A cancelled call cannot resume on rollback.

- `ungrant STORE alpha DIGEST run-public` withdraws a prepared grant or disables an active formula and withdraws delegation. `disable` also retires active grants. To roll back, grant the approved prior digest again with its own checks, then activate it. There is no mutable plugin state or external effect to undo.
- `revoke` permanently prevents reactivation of that version. A worker fault or delegated mismatch quarantines the active version. A fresh successful `test`, `approve`, `grant` and `activate` are then required. Retesting replaces the stored vectors. Overflow only rejects the input.
- Existing [manifest-free formulas](R08.md#stateless-numeric-plugins) keep their original owner CLI, pinned test receipt and separate delegation grant. A manifest and a legacy bundle cannot claim the same name on a host. Only manifest bundles store the owner vectors and require `run-public`. Ordinary guides remain declarative.

The trust boundary is the private, current workspace and owner CLI. The memory recovery copy does not restore plugin authority. This profile does not provide model-generated plugin creation, general broker dispatch, same-UID isolation, external rollback protection or attestation. Do not treat successful formula tests as authorization to run generated code.
