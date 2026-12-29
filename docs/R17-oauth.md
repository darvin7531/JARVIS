# Connect a remote MCP server with OAuth

Register an authorization-code client with the provider. Use the exact panel origin followed by `/oauth/callback`, for example `https://panel.example.org/oauth/callback`. For a trusted local tunnel, register `http://127.0.0.1:8787/oauth/callback` with the actual panel port if the provider allows loopback callbacks. Do not register a wildcard.

1. Enter the exact MCP URL and the authorization and token URLs from the provider. Use public HTTPS DNS names without credentials, queries or fragments. Check all three destinations independently: the token service can be on a different host from the MCP server. Do not take these URLs from a tool result.
2. Enter the registered client ID and the minimum space-separated scopes. Leave the secret blank for a public client. A confidential client must support `client_secret_basic`. Request the provider’s offline scope only if you need refresh tokens.
3. Approve access in the popup within five minutes, keeping the original panel open. A failed, expired or reused callback requires a new sign-in. If the MCP URL changes, authorize the new URL separately.

## What the provider receives

The browser opens the configured authorization page with the client ID, callback, requested scopes, random state, S256 PKCE challenge and exact MCP URL (`resource`). The callback carries the temporary code and state. Disable logging of callback query strings, request bodies, authorization headers and cookies at the reverse proxy.

The panel sends the code and PKCE verifier only to the configured token URL. Both code exchange and refresh use a form POST with the same `resource` and client authentication. The server-side transport pins a validated public address, verifies HTTPS and rejects redirects. Browser navigation to the provider is separate from this transport. Only the exact MCP URL can use the resulting bearer token. A token response cannot change either destination.

The token service must return JSON within 64 KiB with `token_type` set to `Bearer`, an `access_token` and a positive integer `expires_in` in seconds. Refresh starts on use in the last 30 seconds of validity or after expiry. A replacement refresh token supersedes the old one; if omitted, the previous one remains in use. Without a refresh token, sign in again after expiry. A failed exchange never falls back to an expired token.

## Private state

Keep pending state and the verifier in the initiating owner session. Only the authorization URL goes back to the browser. Serialize refresh per credential and save the updated credential privately before making an MCP request. Protect the panel state directory and its backups: they can contain access tokens, refresh tokens and client secrets. Revoke retired grants at the provider.
