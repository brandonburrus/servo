use serde_json::{Map, Value, json};
use servo_agent_plugin_sdk::{AssistantBlock, ContentPart, Media, Message, ModelRequest, ToolCall};

use crate::provider::frozen_encoders;

fn call(id: &str) -> AssistantBlock {
    AssistantBlock::ToolCall(ToolCall::new(id.into(), "bash".to_owned(), "{}".to_owned()))
}

fn result(id: &str) -> Message {
    Message::Tool {
        tool_call_id: id.into(),
        content: vec![ContentPart::Text {
            text: "done".to_owned(),
        }],
        is_error: false,
        annotations: Vec::new(),
    }
}

/// The ID and, on a result, the name of every call and result in `body`, in order.
fn ids(body: &Value, found: &mut Vec<String>) {
    match body {
        Value::Array(values) => values.iter().for_each(|value| ids(value, found)),
        Value::Object(map) => {
            let kind = map.get("type").and_then(Value::as_str);
            let key = match kind {
                Some("tool_use") => Some("id"),
                Some("tool_result") => Some("tool_use_id"),
                Some("function_call") if map.contains_key("call_id") => Some("call_id"),
                Some("function_call_output" | "function_result") => Some("call_id"),
                Some("function_call") => Some("id"),
                _ => None,
            };
            if let Some(key) = key {
                let kind = kind.unwrap_or_default();
                let name = match (kind, map.get("name").and_then(Value::as_str)) {
                    ("function_result", name) => format!(" {}", name.unwrap_or("-")),
                    _ => String::new(),
                };
                found.push(format!("{}{name}", map[key].as_str().unwrap_or("?")));
            }
            for (key, value) in map {
                match key.as_str() {
                    "functionCall" => found.push(value["id"].as_str().unwrap_or("?").to_owned()),
                    "functionResponse" => found.push(format!(
                        "{} {}",
                        value["id"].as_str().unwrap_or("?"),
                        value["name"].as_str().unwrap_or("-")
                    )),
                    _ => ids(value, found),
                }
            }
        }
        _ => {}
    }
}

/// The APIs treat an empty ID, a repeated one, and a result that answers no call each in
/// its own way, which the released versions keep.
#[test]
fn each_api_keeps_its_own_rule_for_call_ids() {
    let long = "a".repeat(70);
    let request = ModelRequest::new(
        String::new(),
        vec![
            Message::Assistant {
                blocks: vec![call(""), call(""), call("x.y"), call(&long)],
                reasoning_details: None,
                reasoning_field: None,
                name: None,
            },
            result(""),
            result(""),
            result("x.y"),
            result(&long),
            result(""),
            result("no.call"),
        ],
        Vec::new(),
        Map::new(),
        None,
        false,
        Media::default(),
    );
    let cut = "a".repeat(64);
    let expected = [
        (
            "messages",
            json!([
                "_", "__2", "x_y", long, "_", "__2", "x_y", long, "_", "no_call"
            ]),
        ),
        (
            "responses",
            json!([
                "call", "call_2", "x.y", cut, "call", "call_2", "x.y", cut, "call", "no.call"
            ]),
        ),
        (
            "generate_content",
            json!([
                "",
                "_2",
                "x.y",
                long,
                " bash",
                "_2 bash",
                "x.y bash",
                format!("{long} bash"),
                " _",
                "no.call _"
            ]),
        ),
        (
            "interactions",
            json!([
                "_",
                "__2",
                "x.y",
                long,
                "_ bash",
                "__2 bash",
                "x.y bash",
                format!("{long} bash"),
                " -",
                "no.call -"
            ]),
        ),
    ];
    for (api, expected) in expected {
        let encoders = frozen_encoders(api).expect("built in");
        for &version in encoders.supported {
            let wire = (encoders.encode_at)(version, "m", &Map::new(), &request)
                .unwrap_or_else(|_| panic!("{api} {version} encodes"));
            let body: Value = serde_json::from_slice(&wire.body).expect("json");
            let mut found = Vec::new();
            ids(&body, &mut found);
            assert_eq!(json!(found), expected, "{api} version {version}");
        }
    }
}
