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
    let block = json!({"type":"content_block_start","index":0,"content_block":{"type":"text","text":""}});
    let delta = json!({"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"hi"}});
    let finish = json!({"type":"message_delta","delta":{"stop_reason":"end_turn"},"usage":{"output_tokens":3}});
    stream.event(&start).unwrap();
    stream.event(&block).unwrap();
    assert_eq!(stream.event(&delta).unwrap(), "hi");
    stream.event(&json!({"type":"content_block_stop","index":0})).unwrap();
    stream.event(&finish).unwrap();
    assert!(stream.result().is_err());
    stream.event(&json!({"type":"message_stop"})).unwrap();
    assert_eq!(stream.result().unwrap(), (12, 3, true));
    assert!(stream.event(&delta).is_err());
    let mut other = stream::Decoder::new("different", true);
    assert!(other.event(&start).is_err());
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
