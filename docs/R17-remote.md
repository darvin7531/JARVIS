# Remote MCP connections

Use the provider’s direct HTTPS endpoint. Select `http` for Streamable HTTP (JSON or SSE responses), or `sse` for a legacy server that opens an event stream and advertises a message endpoint. The client never switches transports automatically. Supply credentials separately from the URL; see [OAuth setup](R17-oauth.md).

Use a public DNS name, not an IP address. Configure the final path, including any required trailing slash. User information, query strings, fragments, redirects and compressed responses are rejected. The panel verifies the TLS certificate and host, rejects mixed public/private DNS answers and pins the checked addresses for one operation. It does not use ambient proxy settings or retain response cookies. A legacy message endpoint may include a session query but must keep the original HTTPS host and port. Its requests carry the same credentials, so trust the **whole origin** before connecting.

## Discovery and calls

`web/mcp_remote.py` opens a fresh session for each operation. `await remote(url, transport, headers)` initializes the session and follows `tools/list` cursors. Each returned record contains `name`, `description` and `inputSchema`. Treat all three as untrusted data. Discovery grants no permission to run a tool.

For an independently authorized call, pass `call={'name': tool['name'], 'arguments': arguments, 'tool': tool}` with the exact reviewed record. The client rediscovers the tools and compares that record before sending `tools/call`. If a tool changes, review the new definition before calling it. Matching metadata cannot guarantee the server’s behavior.

Calls return only UTF-8 text blocks joined by newlines. Errors, non-text blocks, oversized output and missing or mismatched replies fail the operation. **Do not automatically retry a failed call.** The server may have acted before the connection failed. Check the effect at the provider before deciding whether another call is safe.

## Transport limits

- One 30-second deadline covers DNS, connection, initialization, all discovery pages and the optional call.
- Up to eight pages and 128 unique tool names. The transport caps each MCP request, response or event stream and the combined discovery record at 512 KiB. The panel accepts up to 256 KiB for catalog review. Returned text is limited to 64 KiB in UTF-8.
- `await fetch(url, limit, headers=None)` performs a GET for an import. `await post(url, fields, headers, limit)` sends an OAuth form using `application/x-www-form-urlencoded`. Both return bytes up to the caller’s limit, with the same network restrictions. Neither follows redirects. Only attach credentials intended for that destination.
- `validate_url(url)` normalizes the configured URL or raises `ValueError('invalid_url')`. DNS checks happen at connection time. Async failures raise `ValueError('remote_failed')` without provider diagnostics, response bodies or tokens.

The hosted CI fixture `/usr/bin/python3 -I tests/fixtures/r17_remote.py` uses a disposable loopback TLS peer and synthetic credentials. It exercises the wire protocols, credential boundaries and lost replies without accessing a live provider.
