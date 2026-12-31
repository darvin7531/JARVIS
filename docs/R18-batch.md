# Parallel public turns

`panel.batch` is an internal `panel-api` operation for sending **one to four independent turns** to the configured provider. Send one JSON object on stdin to `jarvis panel-api ROOT SECRETS`. The browser gateway manages team consent and tool review separately; it must not expose `panel.batch` as a public route.

```json
{
  "op": "panel.batch",
  "data": {
    "calls": [
      {
        "tier": "t1", "class": "public", "text": "List two public transport options.",
        "destination": {"kind": "local", "base_url": "http://127.0.0.1:8080/v1", "model": "one"},
        "max_output": 64
      },
      {
        "tier": "t2", "class": "public", "text": "Check the Paris forecast.",
        "destination": {"kind": "local", "base_url": "http://127.0.0.1:8080/v1", "model": "two"},
        "max_output": 128,
        "tools": [{"name": "forecast", "description": "Public forecast", "inputSchema": {"type": "object"}}]
      }
    ]
  }
}
```

Each turn follows the [chat policy](R16-providers.md), with one extra required field: `max_output`, an integer from 1 through the saved maximum. Each `destination` must exactly match the saved provider and the model for that turn's `t1`, `t2` or `t3` tier. Team turns contain only the submitted text and that turn's optional [R17 schemas](R17-agent.md). A separate [R19 investigation](R19.md) may include [public observations](R19-observations.md) in a follow-up. No sibling messages, results or tools are added. The whole stdin request must fit in 2,100,000 bytes.

Core checks the entire request, credentials and endpoint before admission. A top-level error such as `{"error":"provider_changed"}` means no turn was sent. After admission, Core checks the settings and policy again before dispatch. DNS resolution is shared and bounded to five seconds; each parallel transfer has a five-second connection limit and 60 seconds total.

## Read one final response

There are no provisional deltas. Results stay in request order, regardless of completion order:

```json
{"ok":[{"text":"Bus or train.","tokens":21},{"text":"","tokens":33,"proposal":{"name":"forecast","arguments":{"city":"Paris"}}}]}
```

A proposal is inert and may accompany empty text. Validate and obtain approval for the exact call before any execution. A failed turn returns only an error code, for example `{"ok":[{"error":"provider_failed"},{"text":"Sunny","tokens":15}]}`. Inspect every result: top-level `ok` does not mean every turn succeeded. Ordinary `chat` still streams and uses the saved maximum.

## Budget and recovery

One SQLite transaction checks the shared workspace limit and prior usage, refuses any outstanding inference reservation, and reserves **all turns or none**. Each turn gets a separate pending row in request order for its serialized provider body in bytes plus 256 framing tokens and its requested output. This is an admission estimate, not a billing cap: several responses can exceed their individual estimates in the same wave.

Reliable terminal usage replaces each reservation as that call finishes, even for a rejected proposal, length stop or overrun. Unknown usage or failed settlement leaves that row pending. Other turns already admitted can finish. Further inference and panel tool charges are blocked until all pending rows are resolved. Cancellation cannot retract sent requests.

Never automatically replay a failed wave. Stop clients and workers, inspect `jarvis budget inspect --workspace ROOT`, and follow the [offline reconciliation procedure](REFERENCE.md#budget-reconciliation) for each unresolved ID using trusted evidence. Keep the workspace blocked if you cannot accept the uncertainty.
