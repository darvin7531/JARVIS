# Ask for one tool proposal

Use the existing `panel-api` `chat` operation. Omit `tools` for [ordinary text chat](R16-providers.md). To let the model suggest an action, review the public message, destination **and tool definitions** before sending them. Descriptions and schemas are visible to the provider. Core adds no memory, history, credentials, tool results or other tools to the model input.

Example submission for a configured loopback server:

```json
{
  "op": "chat",
  "data": {
    "tier": "t2",
    "class": "public",
    "text": "Check the forecast for Paris.",
    "destination": {"kind": "local", "base_url": "http://127.0.0.1:8080/v1", "model": "two"},
    "tools": [{
      "name": "forecast",
      "description": "Look up a public forecast by city.",
      "inputSchema": {
        "type": "object",
        "properties": {"city": {"type": "string"}},
        "required": ["city"]
      }
    }]
  }
}
```

Supply 1–32 entries with exactly these three fields. Names must be unique and match `^[a-zA-Z0-9_-]{1,64}$`. Each description is a string of at most 4 KiB UTF-8. Each `inputSchema` must declare `type: object` and fit in 16 KiB of compact JSON. An empty list is invalid. The same public-data consent, destination check and workspace token limit apply as in ordinary chat. The request size used for admission includes the native tool definitions.

Text arrives as provisional `delta` lines. Only the final `ok` can contain a proposal, for example:

```json
{"ok":{"tokens":15,"proposal":{"name":"forecast","arguments":{"city":"Paris"}}}}
```

The model may answer in text instead, ending with `{"ok":{"tokens":15}}`. A JSON snippet in text is never a proposal. Chat Completions requires a single streamed function call at index zero, `tool_calls` finish, usage and `[DONE]`. Anthropic Messages requires a closed `tool_use` block, `tool_use` stop reason, cumulative usage and `message_stop`. Core rejects undeclared names, parallel calls, malformed or non-object arguments, arguments over 16 KiB, and reflected authentication keys. It settles known usage before releasing a proposal. Interrupted requests without reliable usage can block further inference; follow the [budget recovery procedure](R16-providers.md#keys-and-limits) instead of retrying automatically.

**A proposal does not execute anything.** The gateway must check the current tool definition, enforce its argument and access rules, and obtain owner approval for the exact call before dispatch. Treat the result as untrusted data. To share it with the model, send only the owner-approved public text in a separate, metered chat request. Ordinary chat never forwards results automatically. The separate [R19 agent](R19.md) can send public excerpts and allows exact, advance consent for local turns.
