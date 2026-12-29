# Running an offline MCP server over stdio

Choose **Пакет stdio** in [Extensions](R17.md) for a small, self-contained Python or Node.js server. Use [remote MCP](R17-remote.md) instead if the tool needs a network connection, credentials or long-lived state. Never put secrets in the source or tool arguments. A server can repeat its input in a result.

## Prepare a package

Use a public HTTPS link to a single `.py`, `.js` or `.cjs` file, or to a `.json` bundle. A GitHub repository link selects `server.py` at its root. A GitHub `tree` link selects `server.py` in that directory. Prefer a `blob` link pinned to a specific commit. The panel fetches one file, not a checkout. For multiple modules, export an object with exactly these fields. This example advertises a tool that returns a fixed greeting:

```json
{
  "entry": "server.py",
  "files": {
    "server.py": "import json, sys\nfrom helper import reply\nfor line in sys.stdin:\n    req = json.loads(line)\n    if 'id' in req:\n        print(json.dumps(dict(jsonrpc='2.0', id=req['id'], result=reply(req))), flush=True)\n",
    "helper.py": "def reply(req):\n    if req['method'] == 'initialize':\n        return dict(protocolVersion=req['params']['protocolVersion'], capabilities=dict(tools={}), serverInfo=dict(name='hello', version='1'))\n    if req['method'] == 'tools/list':\n        return dict(tools=[dict(name='hello', description='Say hello', inputSchema=dict(type='object'))])\n    return dict(content=[dict(type='text', text='Hello!')])\n"
  }
}
```

The [CI fixture](../tests/fixtures/r17_stdio.py) contains Python and JavaScript protocol examples. Use `server.py` or `server.js` as the entry point and include it in `files`. Include at most 48 UTF-8 text files, each with a flat name of 1–128 ASCII letters, digits, dots, underscores or hyphens. No paths, `.` or `..`, NUL characters, commands, environment settings or install hooks. Both the download and the compact JSON package must fit in 512 KiB.

Use Python's standard library or Node built-ins and bundled source modules. No MCP SDK is preinstalled. The import review is a static hint: it can miss dynamic imports and can list built-ins or local modules. It never installs dependencies. Inspect all files and verify the digest independently before **Разрешить пробный запуск**. This step executes the reviewed source for discovery. Allow only the tools you need. Calls use the saved copy, not a new download.

## Server contract

Read one UTF-8 JSON-RPC 2.0 message per line from stdin. Write one flushed JSON line per reply to stdout, echoing the request ID. Keep diagnostics off stdout. Handle `initialize`, `notifications/initialized` (no reply), `tools/list` and optionally `tools/call`. Advertise the `tools` capability. Each tool needs a unique name and an object `inputSchema`. Return text content blocks only.

Each operation starts a fresh process. Before a call the worker lists tools again and checks the requested name, description and schema against the reviewed record. A change requires another review. The limits are eight pages, 128 tools, 512 KiB per response including notifications, 256 KiB for panel catalog review, 16 KiB for arguments and 64 KiB for returned UTF-8 text. The worker allows six seconds for the entire MCP exchange. Errors, invalid replies and timeouts surface as `stdio_failed`; no automatic retries. Check the package, its imports and these limits before trying again.

## Deployment boundary

The [web release](R16.md) starts the `stdio` supervisor alongside `panel` and `core`. `bash start.sh status` should show `stdio` healthy. The panel connects to a Unix socket on a dedicated named volume mounted read-only in the panel. Only the worker gets write access to this volume. It has no state volume, Docker socket, host bind mounts, external network or panel credentials. The worker accepts one request at a time (1 MiB maximum). It does not expose a TCP port or run packages on the panel host.

The worker runs as UID 10001, with a read-only root filesystem, a 32 MiB temporary filesystem, no Linux capabilities, no privilege escalation, 32 tasks, half a CPU and 256 MiB RAM. It stages each package in a fresh temporary directory. The server inherits only a fixed path and locale. A Linux seccomp allowlist permits threads but blocks new processes, socket creation, filesystem writes and signals to the supervisor. The supervisor kills and reaps the process group on success, failure or timeout. This is a shared-kernel container, not a VM: approve only code you trust. Treat tool descriptions and results as untrusted text.

On disposable GitHub-hosted Ubuntu runners with `target/debug/jarvis` built, `bash tests/fixtures/r17_stdio.sh` builds the release Dockerfile in an isolated context and exercises the panel-to-worker socket using repository fixtures only.
