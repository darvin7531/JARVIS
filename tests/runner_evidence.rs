use jarvis::tool_policy::{
    verify_runner_evidence, DataClass, ToolRequest, RUNNER_ENDPOINT, RUNNER_OPERATION_ID,
};

#[test]
#[ignore = "requires root-provisioned disposable CI evidence"]
fn fixed_runner_evidence_binds_request_and_value() {
    let mut request = ToolRequest {
        tool: "runner_read".into(),
        action: "read".into(),
        resource: "fixture/item".into(),
        data_class: DataClass::Public,
        arguments: serde_json::json!({"text": RUNNER_OPERATION_ID, "endpoint": RUNNER_ENDPOINT}),
    };
    assert!(verify_runner_evidence(&request, "fixture value").is_some());
    assert!(verify_runner_evidence(&request, "different").is_none());
    request.resource = "fixture/other".into();
    assert!(verify_runner_evidence(&request, "fixture value").is_none());
    request.resource = "fixture/item".into();
    request.arguments["text"] = "other".into();
    assert!(verify_runner_evidence(&request, "fixture value").is_none());
}
