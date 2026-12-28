use jarvis::storage::{Evidence, SqliteStore, Task};
use jarvis::tool_policy::{Broker, DataClass, Scope, TaskContract, ToolRequest};
use serde_json::json;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[test]
fn newest_page_includes_new_tasks_and_detail_requires_the_current_revision() {
    let root = std::env::temp_dir().join(format!("r14-page-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    let mut task = Task {
        id: String::new(),
        title: "Inspect".into(),
        version: 1,
    };
    for i in 0..21 {
        task.id = format!("t{i}");
        store.create_task(&task, "created", &[]).unwrap();
    }
    store.enqueue_task("t19", "mock/item").unwrap();
    store.queue_pause("t19", 1, "PRIVATE checkpoint").unwrap();
    let page = store.center_tasks(0).unwrap();
    assert_eq!(page.as_array().unwrap().len(), 20);
    assert_eq!(
        page[0],
        json!({"id":"t20","revision":1,"title":"Inspect","state":"new",
               "resource":null,"steps":0,"max_steps":null,"proposal":null})
    );
    assert_eq!(page[1]["state"], "paused");
    assert_eq!(page[1]["resource"], "mock/item");
    assert_eq!(store.center_tasks(20).unwrap()[0]["id"], "t0");
    assert_eq!(store.center_tasks(21).unwrap(), json!([]));
    let detail = store.center_detail("t19", 1).unwrap();
    assert_eq!(detail["progress"]["has_checkpoint"], true);
    assert!(!detail.to_string().contains("PRIVATE"));

    task.version = 2;
    task.title = "界".repeat(5000);
    store.update_task(&task, "updated").unwrap();
    let page = store.center_tasks(0).unwrap();
    assert_eq!(page[0]["title"], "界".repeat(256));
    assert!(store.center_detail("missing", 2).is_err());
    assert!(store.center_detail("t20", 1).is_err());
    let detail = store.center_detail("t20", 2).unwrap();
    assert_eq!(detail["events"][0]["revision"], 2);
    assert_eq!(detail["events"][1]["revision"], 1);
    task.id = "a".repeat(2048);
    store.create_task(&task, "created", &[]).unwrap();
    assert_eq!(store.center_tasks(0).unwrap()[0]["id"], task.id);
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn review_shows_parked_decision_execution_and_charges_without_authority_or_arguments() {
    let root = std::env::temp_dir().join(format!("r14-park-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    assert_eq!(
        store.center_usage().unwrap(),
        json!({"tool":{"used":0,"limit":null},"inference":{"used":0,"limit":null}})
    );
    let task = Task {
        id: "job".into(),
        title: "Inspect".into(),
        version: 1,
    };
    store.create_task(&task, "created", &[]).unwrap();
    store.initialize_tool_budget(4).unwrap();
    store.enqueue_task("job", "mock/item").unwrap();
    let claim = store.claim_task_identity("job").unwrap().unwrap();
    assert!(store
        .agent_step_with_claim("job", 1, 3, 1, Some(&claim))
        .unwrap());
    let expires_at = SystemTime::now() + Duration::from_secs(300);
    let expires = expires_at.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
    let contract = TaskContract {
        scopes: vec![Scope::Write],
        tool: "write".into(),
        action: "write".into(),
        resource: "mock/item".into(),
        denied_resources: vec![],
        data_class: DataClass::Sensitive,
        permitted_text: "PRIVATE".into(),
        expires_at,
    };
    let request = ToolRequest {
        tool: "write".into(),
        action: "write".into(),
        resource: "mock/item".into(),
        data_class: DataClass::Sensitive,
        arguments: json!({"text":"PRIVATE"}),
    };
    store
        .park_claimed_proposal(
            "p",
            "job",
            1,
            &request,
            &contract,
            &[0; 32],
            expires,
            &claim,
            &AtomicBool::new(false),
        )
        .unwrap();
    let page = store.center_tasks(0).unwrap();
    assert_eq!(page[0]["state"], "waiting_approval");
    assert_eq!(page[0]["proposal"], "p");
    assert_eq!(page[0]["steps"], 1);
    assert_eq!(page[0]["max_steps"], 3);
    let review = store.center_detail("job", 1).unwrap();
    assert_eq!(review["proposals"][0]["status"], "pending");
    assert!(!format!("{page}{review}").contains("PRIVATE"));
    let proposal = store.tool_proposal("p").unwrap().unwrap();
    store.decide_tool_proposal(&proposal, true).unwrap();
    assert!(store.center_tasks(0).unwrap()[0]["proposal"].is_null());
    let claim = store.claim_task_identity("job").unwrap().unwrap();
    let (_, approval) = store
        .resume_claimed_proposal("job", 1, "p", &contract, &[0; 32], &claim)
        .unwrap()
        .unwrap();
    Broker::with_approval(
        contract,
        SqliteStore::open(&root).unwrap(),
        approval.clone(),
        "job".into(),
        1,
    )
    .with_claim(claim.clone())
    .call(&request)
    .unwrap();
    let detail = store.center_detail("job", 1).unwrap();
    assert_eq!(detail["proposals"][0]["status"], "approved");
    assert_eq!(detail["events"][0]["type"], "tool_execution_outcome");
    assert_eq!(detail["events"][0]["outcome"], "succeeded");
    assert_eq!(detail["events"][1]["type"], "tool_execution_intent");
    assert_eq!(detail["executions"][0]["tool"], "write");
    assert_eq!(detail["executions"][0]["pending"], false);
    assert!(!detail.to_string().contains(&approval));
    assert!(!detail.to_string().contains("PRIVATE"));
    let cancel = AtomicBool::new(false);
    assert!(store
        .reserve_mock_decision("job", 1, 1, &cancel, expires_at, Some(&claim))
        .unwrap());
    let decision = store.center_detail("job", 1).unwrap();
    assert_eq!(decision["progress"]["steps"], 2);
    let outcome = &detail["events"][0]["id"];
    assert_eq!(&decision["events"][0]["outcomes"][0], outcome);
    let id = store.reserve_tokens(100, 25).unwrap().unwrap();
    assert_eq!(store.center_usage().unwrap()["inference"]["used"], 25);
    store.settle_tokens(id, 9).unwrap();
    assert_eq!(
        store.center_usage().unwrap(),
        json!({"tool":{"used":1,"limit":4},"inference":{"used":9,"limit":100}})
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn history_is_bounded_and_only_projects_known_verification_metadata() {
    let root = std::env::temp_dir().join(format!("r14-audit-{}", std::process::id()));
    let mut store = SqliteStore::create(&root).unwrap();
    let task = Task {
        id: "job".into(),
        version: 1,
        title: "Review".into(),
    };
    let mut evidence: Vec<_> = (0..30)
        .map(|_| Evidence {
            reference: "PRIVATE".into(),
            provenance: Some("PRIVATE".into()),
            classification: Some("sensitive".into()),
            observed_at: Some("2026-01-02T03:04:05Z".into()),
        })
        .collect();
    evidence.push(Evidence {
        reference: "artifact:17".into(),
        provenance: Some("PRIVATE".into()),
        classification: Some("public".into()),
        observed_at: None,
    });
    store
        .create_task_with_evidence(&task, "created", &evidence)
        .unwrap();
    for _ in 0..45 {
        store.append_event("job", "PRIVATE raw log").unwrap();
    }
    store.append_event("job", &"PRIVATE".repeat(5000)).unwrap();
    store
        .append_event("job", r#"{"type":"PRIVATE","status":"PRIVATE"}"#)
        .unwrap();
    let mut checkpoint = json!({
        "type":"checkpoint","status":"verification_failed","changes":1,"log":"PRIVATE",
        "verification":{"level":"V1","verdict":"REWORK","revision":1,"binding":"PRIVATE",
            "criterion":"independent_readback","next":"review_owner_objective",
            "checks":[{"phase":"v0","verdict":"PASS","text":"PRIVATE"},
                      {"phase":"v1","verdict":"REWORK"}],
            "evidence":{"source":"broker_readback","classification":"sensitive",
                        "observed_unix_ms":1234,"sha256":"a".repeat(64)}}
    });
    store.append_event("job", &checkpoint.to_string()).unwrap();
    let detail = store.center_detail("job", 1).unwrap();
    assert_eq!(detail["events"].as_array().unwrap().len(), 40);
    assert_eq!(detail["evidence"].as_array().unwrap().len(), 20);
    assert_eq!(detail["evidence"][0]["artifact_id"], 17);
    assert_eq!(detail["evidence"][1]["classification"], "sensitive");
    let last = &detail["events"][0];
    assert_eq!(last["status"], "verification_failed");
    assert_eq!(last["verification"]["verdict"], "REWORK");
    assert_eq!(last["verification"]["checks"][0]["verdict"], "PASS");
    assert_eq!(
        last["verification"]["evidence"]["source"],
        "broker_readback"
    );
    assert!(last["verification"]["evidence"]["sha256"].is_null());
    assert_eq!(detail["events"][1]["type"], "other");
    assert!(!detail.to_string().contains("PRIVATE"));
    checkpoint["verification"]["evidence"]["classification"] = json!("public");
    store.append_event("job", &checkpoint.to_string()).unwrap();
    let detail = store.center_detail("job", 1).unwrap();
    let evidence = &detail["events"][0]["verification"]["evidence"];
    assert_eq!(evidence["sha256"], "a".repeat(64));
    std::fs::remove_dir_all(root).unwrap();
}
