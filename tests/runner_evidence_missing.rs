use jarvis::tool_policy::{
    verify_runner_evidence, DataClass, ToolRequest, RUNNER_ENDPOINT, RUNNER_OPERATION_ID,
};

#[test]
fn missing_evidence_is_not_verified() {
    let request = ToolRequest {
        tool: "runner_read".into(),
        action: "read".into(),
        resource: "fixture/item".into(),
        data_class: DataClass::Public,
        arguments: serde_json::json!({"text": RUNNER_OPERATION_ID, "endpoint": RUNNER_ENDPOINT}),
    };
    assert!(verify_runner_evidence(&request, "fixture value").is_none());
}
