use super::*;
use std::net::IpAddr;

#[test]
fn dns_pin_rejects_non_public_and_tunnel_ranges() {
    for ip in [
        "0.0.0.0",
        "10.1.1.1",
        "127.0.0.1",
        "100.64.99.1",
        "169.254.169.254",
        "172.16.0.2",
        "192.168.1.1",
        "192.0.2.1",
        "198.19.1.1",
        "224.0.0.1",
        "255.255.255.255",
        "::1",
        "::ffff:127.0.0.1",
        "64:ff9b::a00:1",
        "fe80::1",
        "fc00::1",
        "ff02::1",
        "2001:db8::1",
        "2001:0::1",
        "2002:7f00:1::1",
        "3fff::1",
    ] {
        assert!(!transport::public(ip.parse::<IpAddr>().unwrap()), "{ip}");
    }
    for ip in ["1.1.1.1", "2606:4700:4700::1111"] {
        assert!(transport::public(ip.parse().unwrap()));
    }
}

#[test]
fn anthropic_requires_text_end_turn_and_cumulative_usage() {
    let mut stream = stream::Decoder::new("example", true, false);
    let start = json!({"type":"message_start","message":{"role":"assistant","model":"example",
        "usage":{"input_tokens":8,"cache_read_input_tokens":4,"output_tokens":1}}});
    let block = json!({"type":"content_block_start","index":0,
        "content_block":{"type":"text","text":""}});
    let delta = json!({"type":"content_block_delta","index":0,
        "delta":{"type":"text_delta","text":"hi"}});
    let finish = json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},
        "usage":{"output_tokens":3}});
    stream.event(&start).unwrap();
    stream.event(&block).unwrap();
    assert_eq!(stream.event(&delta).unwrap(), "hi");
    let stop = json!({"type":"content_block_stop","index":0});
    stream.event(&stop).unwrap();
    stream.event(&finish).unwrap();
    assert!(stream.result().is_err());
    stream.event(&json!({"type":"message_stop"})).unwrap();
    assert_eq!(stream.result().unwrap(), (12, 3, true));
    assert!(stream.event(&delta).is_err());
    let mut other = stream::Decoder::new("different", true, false);
    assert!(other.event(&start).is_err());
}

#[test]
fn openai_alias_accepts_only_its_dated_snapshot() {
    let mut stream = stream::Decoder::new("gpt-4.1-mini", false, false);
    for (model, expected) in [
        ("gpt-4.1-mini-2025-04-14", true),
        ("gpt-4.1-mini", true),
        ("gpt-4.1-2025-04-14", false),
        ("gpt-4.1-mini-other", false),
    ] {
        let chunk = json!({"model":model,"choices":[{"index":0,"delta":{"content":"x"}}]});
        assert_eq!(stream.event(&chunk).is_ok(), expected);
    }
}

#[test]
fn openai_terminal_usage_can_share_the_finish_frame() {
    let mut stream = stream::Decoder::new("example", false, false);
    let frame = json!({"choices":[{"index":0,"delta":{"content":"ok"},"finish_reason":"stop"}],
        "usage":{"prompt_tokens":8,"completion_tokens":2,"total_tokens":10}});
    assert_eq!(stream.event(&frame).unwrap(), "ok");
    assert!(stream.event(&frame).is_err());
}

#[test]
fn openai_rejects_wrong_model_tools_and_missing_usage() {
    let mut stream = stream::Decoder::new("example", false, false);
    let mut chunk = json!({"model":"other","choices":[{"index":0,"delta":{"content":"no"}}]});
    assert!(stream.event(&chunk).is_err());
    chunk["model"] = "example".into();
    chunk["choices"][0]["delta"] = json!({"tool_calls":[]});
    assert!(stream.event(&chunk).is_err());
    chunk["choices"][0]["delta"] = json!({});
    chunk["choices"][0]["finish_reason"] = "length".into();
    stream.event(&chunk).unwrap();
    assert!(stream.result().is_err());
}

#[test]
fn reject_redirects_and_split_auth_reflection_before_output() {
    let redirect = b"HTTP/1.1 302 Found\r\nLocation: http://localhost/\r\n\r\n";
    assert!(stream::read(redirect.as_slice(), "model", false, None, &[], false).is_err());
    let mut response = String::from("HTTP/1.1 200 OK\r\n\r\n");
    for text in ["test-", "token"] {
        let chunk = json!({"model":"model","choices":[{"index":0,"delta":{"content":text}}]});
        response.push_str(&format!("data: {chunk}\n\n"));
    }
    let stop = json!({"model":"model","choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
    let counts = json!({"model":"model","choices":[],"usage":{
        "prompt_tokens":8,"completion_tokens":2,"total_tokens":10}});
    response.push_str(&format!(
        "data: {stop}\n\ndata: {counts}\n\ndata: [DONE]\n\n"
    ));
    assert!(stream::read(
        response.as_bytes(),
        "model",
        false,
        Some(b"test-token"),
        &[],
        false
    )
    .is_err());
    let buffered = stream::read(
        response.as_bytes(),
        "model",
        false,
        Some(b"test-token"),
        &[],
        true,
    )
    .unwrap();
    assert!(buffered.content.is_err());
    assert_eq!((buffered.input, buffered.output), (8, 2));
    assert!(stream::read(
        response.as_bytes(),
        "model",
        false,
        Some(b"unrelated"),
        &[],
        false
    )
    .is_ok());
}

#[test]
fn anthropic_tool_use_requires_one_closed_block_and_matching_stop() {
    let tools = json!([{"name":"lookup","description":"Search","inputSchema":{"type":"object"}}]);
    let mut body = json!({});
    let names = tools::attach(&mut body, &tools, true).unwrap();
    assert_eq!(
        body,
        json!({"tools":[{"name":"lookup","description":"Search","input_schema":{"type":"object"}}],
            "tool_choice":{"type":"auto","disable_parallel_tool_use":true}})
    );
    let mut response = String::from("HTTP/1.1 200 OK\r\n\r\n");
    for event in [
        json!({"type":"message_start","message":{"role":"assistant","model":"example",
            "usage":{"input_tokens":8,"cache_read_input_tokens":4}}}),
        json!({"type":"content_block_start","index":0,
            "content_block":{"type":"tool_use","id":"tool_1","name":"lookup","input":{}}}),
        json!({"type":"content_block_delta","index":0,
            "delta":{"type":"input_json_delta","partial_json":"{\"q\":\"test-"}}),
        json!({"type":"content_block_delta","index":0,
            "delta":{"type":"input_json_delta","partial_json":"to\\u006ben\"}"}}),
        json!({"type":"content_block_stop","index":0}),
        json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},
            "usage":{"output_tokens":3}}),
    ] {
        response.push_str(&format!("data: {event}\n\n"));
    }
    let read =
        |s: &str, key: &[u8]| stream::read(s.as_bytes(), "example", true, Some(key), &names, true);
    assert!(read(&response, b"other").is_err());
    response.push_str("data: {\"type\":\"message_stop\"}\n\n");
    let reply = read(&response, b"other").unwrap();
    assert_eq!((reply.input, reply.output), (12, 3));
    assert_eq!(
        reply.content.unwrap(),
        Some(json!({"name":"lookup","arguments":{"q":"test-token"}}))
    );
    assert!(read(&response, b"test-token").unwrap().content.is_err());
    let wrong = response.replace(
        "\"stop_reason\":\"tool_use\"",
        "\"stop_reason\":\"end_turn\"",
    );
    assert!(read(&wrong, b"other").unwrap().content.is_err());
    assert!(stream::read(response.as_bytes(), "example", true, None, &[], false).is_err());
}

#[test]
fn anthropic_replays_observations_as_paired_content_blocks() {
    let config: Settings = serde_json::from_value(json!({
        "kind":"anthropic","base_url":"https://api.anthropic.com/v1","allow_public":true,
        "models":{"t1":"one","t2":"two","t3":"three"},"limit":100000,"max_output":64
    }))
    .unwrap();
    let data = json!({"tier":"t1","class":"public","text":"Cite [1]","max_output":32,
        "destination":{"kind":"anthropic","base_url":config.base_url,"model":"one"},
        "tools":[{"name":"lookup","description":"find","inputSchema":{"type":"object"}}],
        "observations":[{"name":"lookup","arguments":{"q":"A"},"result":"untrusted"}]});
    let turn = prepare(&config, &data, true).unwrap();
    let body: Value = serde_json::from_str(&turn.body).unwrap();
    assert_eq!(
        body["messages"],
        json!([
            {"role":"user","content":"Cite [1]"},
            {"role":"assistant","content":[{"type":"tool_use","id":"call_1",
                "name":"lookup","input":{"q":"A"}}]},
            {"role":"user","content":[{"type":"tool_result","tool_use_id":"call_1",
                "content":"untrusted"}]}
        ])
    );
    assert_eq!(body["tools"][0]["name"], "lookup");
    assert_eq!(turn.input, turn.body.len() as u64 + 256);
}

fn history_turn(kind: &str, base_url: &str) -> (Settings, Value) {
    let config = serde_json::from_value(json!({
        "kind":kind,"base_url":base_url,"allow_public":true,
        "models":{"t1":"one","t2":"two","t3":"three"},"limit":100000,"max_output":64
    }))
    .unwrap();
    let data = json!({"tier":"t1","class":"public","text":"next",
        "destination":{"kind":kind,"base_url":base_url,"model":"one"},
        "history":[{"text":" first ","reply":"a\nb"},{"text":"雪","reply":"second"}]});
    (config, data)
}

#[test]
fn r20_local_history_precedes_the_current_turn_and_counts_toward_budget() {
    let (mut config, mut data) = history_turn("local", "http://127.0.0.1:8080/v1");
    data["tools"] = json!([{"name":"lookup","description":"find","inputSchema":{"type":"object"}}]);
    let turn = prepare(&config, &data, false).unwrap();
    let body: Value = serde_json::from_str(&turn.body).unwrap();
    assert_eq!(
        body["messages"],
        json!([
            {"role":"user","content":" first "},
            {"role":"assistant","content":"a\nb"},
            {"role":"user","content":"雪"},
            {"role":"assistant","content":"second"},
            {"role":"user","content":"next"}
        ])
    );
    assert_eq!(body["tools"][0]["function"]["name"], "lookup");
    assert_eq!(turn.input, turn.body.len() as u64 + 256);
    config.limit = turn.input + turn.max_output - 1;
    assert_eq!(prepare(&config, &data, false).err(), Some(BUDGET));
    data.as_object_mut().unwrap().remove("history");
    let single = prepare(&config, &data, false).unwrap();
    let body: Value = serde_json::from_str(&single.body).unwrap();
    assert_eq!(body["messages"], json!([{"role":"user","content":"next"}]));
}

#[test]
fn r20_history_requires_public_streaming_chat_at_the_saved_local_destination() {
    for (kind, url) in [
        ("openai", "https://api.openai.com/v1"),
        ("anthropic", "https://api.anthropic.com/v1"),
    ] {
        let (config, mut data) = history_turn(kind, url);
        assert_eq!(prepare(&config, &data, false).err(), Some("invalid_prompt"));
        data.as_object_mut().unwrap().remove("history");
        prepare(&config, &data, false).unwrap();
    }
    let (config, mut data) = history_turn("local", "http://127.0.0.1:8080/v1");
    data["max_output"] = 32.into();
    assert_eq!(prepare(&config, &data, true).err(), Some("invalid_prompt"));
    data.as_object_mut().unwrap().remove("max_output");
    data["class"] = "private".into();
    assert_eq!(
        prepare(&config, &data, false).err(),
        Some("public_required")
    );
    data["class"] = "public".into();
    data["destination"]["model"] = "two".into();
    assert_eq!(
        prepare(&config, &data, false).err(),
        Some("provider_changed")
    );
}

#[test]
fn r20_history_accepts_only_complete_pairs_within_count_and_utf8_limits() {
    let (config, mut data) = history_turn("local", "http://127.0.0.1:8080/v1");
    data["history"] = json!([{"text":"x","reply":"y"}]);
    prepare(&config, &data, false).unwrap();
    data["role"] = "system".into();
    assert_eq!(prepare(&config, &data, false).err(), Some("invalid_prompt"));
    data.as_object_mut().unwrap().remove("role");
    let pair = json!({"text":"é".repeat(512),"reply":"a".repeat(1024)});
    data["history"] = json!(vec![&pair; 16]);
    prepare(&config, &data, false).unwrap();
    data["history"][15]["reply"] = "a".repeat(1025).into();
    assert_eq!(prepare(&config, &data, false).err(), Some("invalid_prompt"));
    for history in [
        Value::Null,
        json!({}),
        json!([]),
        json!([null]),
        json!(vec![json!({"text":"x","reply":"y"}); 17]),
        json!([{"text":"x"}]),
        json!([{"text":"x","reply":"y","role":"system"}]),
        json!([{"text":false,"reply":"y"}]),
        json!([{"text":"x","reply":[]}]),
        json!([{"text":" \t","reply":"y"}]),
        json!([{"text":"x","reply":"\n"}]),
    ] {
        data["history"] = history;
        assert_eq!(prepare(&config, &data, false).err(), Some("invalid_prompt"));
    }
}
