# Install or learn a skill

Choose the canonical host (for example `web`) and preview one public guide. Paste its text, upload a UTF-8 file or enter a public HTTPS URL. Check the host, source, name, description and full content before installing. Preview does not register a host or create a draft.

## Supported sources

- A GitHub repository URL selects `SKILL.md` at the default branch root. A `tree/<ref>/<directory>` URL selects that directory’s `SKILL.md`. A `blob/<ref>/<path>` URL selects one file. Use a commit reference to make future previews reproducible.
- Direct raw GitHub and other public HTTPS links must return the file itself. No redirects, credentials, query strings, fragments or private addresses. See the [transport rules](R17-remote.md). The panel does not clone a repository, download companion files or run scripts.
- For Markdown, use the [R08](R08-skills.md) header below with LF line endings and a nonempty body. Names contain up to 64 lowercase ASCII letters, digits and single internal hyphens. The description is one line, up to 1024 characters. The adapter is `read`. For plain Markdown without a header, supply a name; the adapter prepends a header using that name for both fields and keeps the original text as the body.

```markdown
---
name: operations
description: Check current public host state.
---
Read twice with separate approvals. Stop if the results differ.
```

A native guide JSON file can also select `recall` and list inert reference labels:

```json
{"SKILL.md":"---\nname: lookup\ndescription: Find public notes.\n---\nCheck the source and date.","plugin":"recall","references":["inventory"]}
```

Only `read` and `recall` guides are supported here. Use the existing [formula workflow](R08-ace.md) for numeric programs and independent owner test vectors. Source files are limited to 64 KiB. The selected instruction view, including its JSON envelope, must fit in 8192 UTF-8 bytes. Shorten an oversized guide before importing it.

## Review and activation

The preview digest identifies the exact UTF-8 input. Installation consumes the owner session’s one-use review ticket, registers the host if necessary and sends the reviewed content to Core without fetching it again. A new review is required if the ticket expires. Core stores an immutable draft and tests the adapter. Use the **returned Core version digest** for subsequent actions: it also binds the host and serialized bundle. If testing fails, inspect the draft in the host’s skills list before trying again.

Approval and activation are explicit owner decisions. Activating a version retires the previous active version with that host and name. To roll back, activate the older approved digest. Only active skills appear in discovery; selecting one rechecks the digest, host, state and any learning evidence. Treat instructions as untrusted text. They grant no tools, permissions or budget.

## Learn from verified work

Run two distinct R08 public observation tasks on the same host with matching independent readbacks. Learning uses live verified episodes, not chat claims, notes or arbitrary completed tasks. Conflicting evidence or more than 64 live episodes blocks learning. The resulting `verify-host` **draft** includes the sources and a before/after diff, without the observed values. Review it, then test, approve and activate the exact version. Forgetting either source removes dependent versions; expired or contradictory evidence blocks use.

The hosted fixture `/usr/bin/python3 -I tests/fixtures/r17_skills.py` uses `target/debug/jarvis` and a temporary workspace. It substitutes only the remote download for the import flow, then exercises the real panel, approvals, broker reads, verification and learning without a model provider.
