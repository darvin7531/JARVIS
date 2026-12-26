use serde_json::Value;
use std::process::Command;

#[test]
fn discovery_pages_list_mock_tools_without_granting_authority() {
    let run = |offset: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_jarvis"))
            .args(["tools", "discover", "--offset", offset, "--limit", "1"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    let pages: Vec<_> = (0..3).map(|i| run(&i.to_string())).collect();
    let names: Vec<_> = pages
        .iter()
        .map(|p| p["tools"][0]["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["inert", "read", "write"]);
    assert_eq!(pages[0]["next_offset"], 1);
    assert_eq!(pages[1]["next_offset"], 2);
    assert!(pages[2]["next_offset"].is_null());
    assert!(run("3")["tools"].as_array().unwrap().is_empty());
    for page in pages {
        let tool = &page["tools"][0];
        assert_eq!(
            tool["schema"],
            jarvis::tool_policy::tool_schema(tool["name"].as_str().unwrap()).unwrap()
        );
        assert_eq!(tool["authorization"], "broker_required");
        let name = tool["name"].as_str().unwrap();
        assert_eq!(tool["id"], format!("core.{name}"));
        assert_eq!(tool["version"].as_str().unwrap().len(), 64);
        assert!(tool["output_schema"].is_object());
        assert!(jarvis::tool_policy::validate_tool(name, &tool["example"]).is_ok());
        assert!(!tool["purpose"].as_str().unwrap_or("").is_empty());
        let verification = &tool["verification"];
        assert_eq!(verification["broker_verifies"], false);
        if tool["name"] == "inert" {
            assert_eq!(verification["capability"], "none");
            assert_eq!(verification["performed_by"], "none");
        } else {
            assert_eq!(verification["capability"], "independent_read");
            assert_eq!(verification["performed_by"], "separate_agent_workflow");
        }
    }
    let invalid = Command::new(env!("CARGO_BIN_EXE_jarvis"))
        .args(["tools", "discover", "--offset", "0", "--limit", "0"])
        .output()
        .unwrap();
    assert!(!invalid.status.success());
}
