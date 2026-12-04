use jarvis::tool_policy::{
    discover_tools, Broker, BrokerError, DataClass, Scope, TaskContract, ToolRequest,
};
use serde_json::json;
use std::time::{Duration, SystemTime};

fn contract() -> TaskContract {
    TaskContract {
        scopes: vec![Scope::Write],
        tool: "write".into(),
        action: "write".into(),
        resource: "private/resource".into(),
        denied_resources: vec![],
        data_class: DataClass::Sensitive,
        permitted_text: "secret-value".into(),
        expires_at: SystemTime::now() + Duration::from_secs(60),
    }
}

#[test]
fn discovery_is_scoped_and_does_not_authorize_execution() {
    let mut c = contract();
    let tools = discover_tools(&c);
    assert_eq!(
        tools,
        vec![
            json!({"name":"write", "action":"write", "arguments":jarvis::tool_policy::tool_schema("write").unwrap()})
        ]
    );
    let serialized = serde_json::to_string(&tools).unwrap();
    assert!(!serialized.contains("secret-value"));
    assert!(!serialized.contains("private/resource"));
    let request = ToolRequest {
        tool: c.tool.clone(),
        action: c.action.clone(),
        resource: c.resource.clone(),
        data_class: c.data_class,
        arguments: json!({"text":"secret-value"}),
    };
    assert_eq!(
        Broker::new(contract()).call(&request),
        Err(BrokerError::Denied)
    );
    c.denied_resources.push(c.resource.clone());
    assert!(discover_tools(&c).is_empty());
    c.denied_resources.clear();
    c.expires_at = SystemTime::now() - Duration::from_secs(1);
    assert!(discover_tools(&c).is_empty());
    c.expires_at = SystemTime::now() + Duration::from_secs(60);
    c.scopes = vec![Scope::Read];
    assert!(discover_tools(&c).is_empty());
    c.scopes = vec![Scope::Write];
    c.action = "read".into();
    assert!(discover_tools(&c).is_empty());
    c.tool = "shell".into();
    assert!(discover_tools(&c).is_empty());
    c.tool = "write".into();
    c.action = "write".into();
    c.resource.clear();
    assert!(discover_tools(&c).is_empty());
}
