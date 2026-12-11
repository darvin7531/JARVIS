use jarvis::tool_policy::{discover_tools, validate_tool, Broker, BrokerError, DataClass, Scope, TaskContract, ToolRequest, RUNNER_ENDPOINT, RUNNER_FINGERPRINT};
use std::time::{Duration, SystemTime};

#[test]
fn runner_read_is_unavailable_even_with_the_original_fixture_arguments() {
    let arguments = serde_json::json!({"text": RUNNER_FINGERPRINT, "endpoint": RUNNER_ENDPOINT});
    let request = ToolRequest { tool: "runner_read".into(), action: "read".into(), resource: "fixture/item".into(), data_class: DataClass::Public, arguments: arguments.clone() };
    let contract = TaskContract { scopes: vec![Scope::Read], tool: request.tool.clone(), action: request.action.clone(), resource: request.resource.clone(), denied_resources: vec![], data_class: DataClass::Public, permitted_text: RUNNER_FINGERPRINT.into(), expires_at: SystemTime::now() + Duration::from_secs(60) };
    assert!(matches!(validate_tool("runner_read", &arguments), Err(BrokerError::UnknownTool)));
    assert!(discover_tools(&contract).is_empty());
    assert!(Broker::new(contract).call(&request).is_err());
}
