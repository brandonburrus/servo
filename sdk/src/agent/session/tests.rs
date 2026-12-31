use serde_json::json;

use super::*;

#[test]
fn a_schema_for_an_answer_is_one_that_providers_take() {
    let schema = json!({
        "type": "object",
        "title": "Mood",
        "properties": {
            "score": {"type": ["integer", "null"], "format": "uint8", "minimum": 0},
            "day": {"type": "string", "format": "date"},
            "title": {"type": "string"},
            "kind": {"oneOf": [{"$ref": "#/$defs/Kind"}, {"type": "null"}]},
            "list": {"type": "array", "items": {"type": "object", "properties": {"a": {}}}}
        },
        "required": ["day"],
        "$defs": {"Kind": {"type": "object", "properties": {"b": {"maximum": 3}}}}
    });
    let Value::Object(schema) = schema else {
        unreachable!("it is an object");
    };
    let strict = Value::Object(strict(schema));
    assert_eq!(
        strict["required"],
        json!(["score", "day", "title", "kind", "list"])
    );
    assert_eq!(strict["additionalProperties"], json!(false));
    assert!(strict.get("title").is_none());
    let of = &strict["properties"];
    assert_eq!(of["score"], json!({"type": ["integer", "null"]}));
    assert_eq!(of["day"]["format"], "date");
    assert_eq!(
        of["title"],
        json!({"type": "string"}),
        "a field can have that name"
    );
    assert!(of["kind"].get("oneOf").is_none());
    assert_eq!(of["kind"]["anyOf"][1], json!({"type": "null"}));
    assert_eq!(of["list"]["items"]["required"], json!(["a"]));
    assert_eq!(
        strict["$defs"]["Kind"],
        json!({"type": "object", "properties": {"b": {}}, "required": ["b"], "additionalProperties": false})
    );
}
