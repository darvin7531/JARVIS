# Web chat providers

Choose a provider and enter the exact model ID for each of T1, T2 and T3. By default the selected tier sends one user message. A saved configuration does not contact the endpoint. The first chat can incur charges.

| Kind | Base URL | Protocol and authentication |
| --- | --- | --- |
| `openai` (default) | `https://api.openai.com/v1` or a trusted compatible base | Chat Completions, Bearer key, streaming usage |
| `anthropic` | `https://api.anthropic.com/v1` | Messages, `x-api-key`, API version `2023-06-01` |
| `local` | `http://127.0.0.1:8080/v1` | Chat Completions, no key; explicit port, `localhost` or `[::1]` also accepted |

Use a trusted local server in the panel's own network namespace. Loopback does not prove that the server runs inference locally. The panel never falls back to another provider. Official OpenAI uses `max_completion_tokens` and `store: false`; other compatible servers must accept `max_tokens` and `stream_options.include_usage`. Use a model ID matching the returned ID. Dated snapshots of an alias are accepted, for example `gpt-4.1-mini-2025-04-14` for `gpt-4.1-mini`.

## What leaves the workspace

All providers require `allow_public: true` and an explicit `class: public` submission. Send only public text; classification is the owner's decision. Core does not append history, memory, attachments, system prompts, credentials or unselected tools to the message. Ordinary chat accepts only text output. [R17](R17-agent.md) allows explicitly selected public tool schemas and a single inert proposal. Credentials go to the configured cloud service as authentication headers. The separate [R19 agent](R19.md) can include [approved observations](R19-observations.md) in subsequent turns. Cloud results require individual public review; only local models can use exact pre-approved calls.

Cloud chat requires a private owner `panel-public` marker from server setup. Any `ROOT/local-only` entry takes precedence. Saving settings cannot change either policy. Standard and restored workspaces remain local-only. This is separate from the [diagnostic gateway](R09-privacy.md).

Cloud bases must use HTTPS on the default port, a lowercase DNS name and a path of nonempty ASCII letters, digits, `_` or `-` segments. No trailing slash, user information, query, escapes, IP literals or fragments. Core appends `/chat/completions` or `/messages`. It rejects nonpublic DNS answers and pins a validated IPv4 or IPv6 address with `curl --resolve`, retaining TLS host verification. No proxy, redirects, retries or user curl configuration. Only give a key to an endpoint you trust; a public address is not an endorsement.

## Keys and limits

`provider` returns settings, `configured`, `blocked` and `has_key`, never a key or reference. `save_provider` takes `kind`, `base_url`, `models` (`t1`, `t2`, `t3`), `limit`, `max_output`, `allow_public` and optionally `key`. A blank key retains a valid existing credential only for the same kind and exact base URL. Switching to local drops the reference. Switching back requires a key. Each rotation provisions a new immutable entry in the private [SecretStore](secret-store.md) before atomically replacing `ROOT/provider.json`. This is filesystem protection, not encryption. Revoke retired keys upstream; older and interrupted entries may remain in the store. Keep the store outside the workspace and protect its backups. Never put keys in URLs, model IDs, shell arguments or environment variables.

Stateless `chat` takes `tier`, `text` (up to 32 KiB UTF-8), `class` and `destination` (`kind`, `base_url`, `model`). The browser can also send a [session reference](R20.md), never raw history. Only the authenticated gateway builds the optional local `history` from saved text pairs, separate from the current turn and optional reviewed schemas. The cloud and batch paths reject history. Core checks the displayed destination against the saved configuration before dispatch, including after a change in another tab. Deltas are provisional until the final `ok` reports `tokens`. An incomplete stream, malformed usage, wrong model, length stop or provider error cannot return success. DNS has a five-second deadline; `/usr/bin/curl` has a five-second connection limit and 60 seconds total. Core bounds responses to 4 MiB and emitted text to 256 KiB.

`limit` is the **shared workspace token limit**, not a new allowance per session or provider. Match the existing Core limit; change an established limit through offline budget maintenance, then update the provider setting. Core reserves the serialized request size in bytes plus 256 tokens for framing and `max_output` (1–32,768 tokens). This is an admission estimate, not a billing guarantee. Valid terminal usage replaces the reservation even on an overrun. For [R18 teams](R18-batch.md), Core admits the sum of the estimates for one wave at a time and settles each turn independently. Unknown usage leaves a pending reservation and blocks further inference and panel tool calls. For `budget_exhausted`, check the configured limit, usage and `jarvis budget inspect --workspace ROOT`. Stop workers and follow the [budget reconciliation procedure](../README.md) before clearing an uncertain request. Never retry an interrupted paid request automatically.
