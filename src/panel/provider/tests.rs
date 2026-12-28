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
    let mut stream = stream::Decoder::new("example", true);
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
    let mut other = stream::Decoder::new("different", true);
    assert!(other.event(&start).is_err());
}

#[test]
fn openai_alias_accepts_only_its_dated_snapshot() {
    let mut stream = stream::Decoder::new("gpt-4.1-mini", false);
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
fn openai_rejects_wrong_model_tools_and_missing_usage() {
    let mut stream = stream::Decoder::new("example", false);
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
    assert!(stream::read(redirect.as_slice(), "model", false, None).is_err());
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
    assert!(stream::read(response.as_bytes(), "model", false, Some(b"test-token")).is_err());
    assert!(stream::read(response.as_bytes(), "model", false, Some(b"unrelated")).is_ok());
}
