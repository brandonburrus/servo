use serde_json::{Value, json};
use servo_agent_plugin_sdk::{Media, ModelRequest, ToolDefinition};

use super::{follow, order_required};
use crate::provider::frozen_encoders;

/// A tool declared out of alphabetical order at every level, and a call that wrote its
/// arguments in another order again.
fn request(strict: bool) -> ModelRequest {
    let tool = r#"[{"type": "function", "function": {
        "name": "bash", "description": "Runs.",
        "parameters": {
            "type": "object",
            "properties": {
                "why": {"type": "string", "description": "Why."},
                "command": {"type": "string"},
                "limits": {"type": "object", "properties": {
                    "time": {"type": "integer"}, "lines": {"type": "integer"}
                }}
            },
            "required": ["why", "command"]
        }
    }}]"#;
    let messages = json!([
        {"role": "user", "content": [{"type": "text", "text": "go"}]},
        {"role": "assistant", "content": "", "tool_calls": [{
            "call_id": "call_1", "name": "bash",
            "arguments_raw": "{\"why\":\"List\",\"limits\":{\"time\":1,\"lines\":2},\"command\":\"ls\"}"
        }]},
        {"role": "tool", "tool_call_id": "call_1", "content": [{"type": "text", "text": "a"}]},
    ]);
    let mut request = ModelRequest::new(
        "You are servo.".to_owned(),
        serde_json::from_value(messages).expect("messages"),
        serde_json::from_str::<Vec<ToolDefinition>>(tool).expect("tools"),
        serde_json::Map::new(),
        None,
        false,
        Media::default(),
    );
    request.dialect.strict_tools = strict;
    request
}

/// Where each of `words` first is in `body`, which has to be in this order.
fn assert_in_order(api: &str, body: &str, words: &[&str]) {
    let places: Vec<usize> = words
        .iter()
        .map(|word| {
            body.find(word)
                .unwrap_or_else(|| panic!("{api}: no {word} in {body}"))
        })
        .collect();
    assert!(places.is_sorted(), "{api}: {words:?} in {body}");
}

#[test]
fn every_api_sends_the_parameters_as_declared_and_the_arguments_as_written() {
    for (api, arguments) in [
        ("chat_completions", r#"{\"why\":\"List\",\"limits\":"#),
        ("responses", r#"{\"why\":\"List\",\"limits\":"#),
        (
            "messages",
            r#"{"why":"List","limits":{"time":1,"lines":2},"#,
        ),
        (
            "generate_content",
            r#"{"why":"List","limits":{"time":1,"lines":2},"#,
        ),
        (
            "interactions",
            r#"{"why":"List","limits":{"time":1,"lines":2},"#,
        ),
    ] {
        let encoders = frozen_encoders(api).expect("a built-in API");
        let newest = *encoders.supported.last().expect("a version");
        for strict in [false, true] {
            let Ok(wire) =
                (encoders.encode_at)(newest, "m", &serde_json::Map::new(), &request(strict))
            else {
                panic!("{api} encodes");
            };
            let body = String::from_utf8(wire.body).expect("utf8");
            assert_in_order(
                api,
                &body,
                &[
                    r#""why":{"#,
                    r#""command":{"#,
                    r#""limits":{"type""#,
                    r#""time":{"#,
                ],
            );
            assert!(
                body.contains(r#""required":["why","command""#),
                "{api}: {body}"
            );
            assert!(body.contains(arguments), "{api}: {body}");
        }
    }
}

#[test]
fn a_key_that_is_not_declared_goes_last() {
    let mut value: Value =
        serde_json::from_str(r#"{"a":1,"new":[{"y":1,"x":2}],"z":{"b":1,"c":2}}"#).expect("json");
    let declared: Value =
        serde_json::from_str(r#"{"z":{"c":0,"b":0},"gone":1,"a":1}"#).expect("json");
    follow(&mut value, &declared);
    assert_eq!(
        value.to_string(),
        r#"{"z":{"c":2,"b":1},"a":1,"new":[{"y":1,"x":2}]}"#
    );
}

#[test]
fn required_parameters_follow_the_declared_ones() {
    let mut schema = json!({"required": ["b", "a", "unknown"]});
    order_required(&mut schema, &json!({"type": "object"}));
    assert_eq!(schema["required"], json!(["b", "a", "unknown"]));
    let declared: Value = serde_json::from_str(r#"{"properties":{"a":{},"b":{}}}"#).expect("json");
    order_required(&mut schema, &declared);
    assert_eq!(schema["required"], json!(["a", "b", "unknown"]));
}
