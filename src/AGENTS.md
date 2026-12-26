# Core changes

- Runtime: trace `agent::run_owner_inner` through `tool_policy::validate_request` and broker execution. A discovery hit never authorizes a call. Keep CI-only tools out of normal builds. Check `agent_model_loop`, `tool_broker`, `policy_regression`.
- Persistence: preserve `storage::SqliteStore` transaction boundaries for revision, claim, approval, charge and intent. Never replay an unknown effect. Check `storage`, `shared_budget`, `agent_reconciliation` and daemon recovery tests.
- Inference: keep `inference::route`, `provider::Provider`, chat limits and secret handling aligned. Check `router_policy`, `chat_security`, `provider_ollama`.
- Add independent features in their own modules. Defer broad moves until after agent acceptance. See `../ARCHITECTURE.md`. Use GitHub Actions for builds and tests.
