use serde_json::json;

use super::*;

/// The settings.
#[derive(JsonSchema)]
#[schemars(deny_unknown_fields)]
#[expect(dead_code, reason = "only its schema is made")]
struct Settings {
    /// How many,
    /// over two lines.
    ///
    /// And a second paragraph.
    #[schemars(with = "u64")]
    default: Option<Value>,
    /// A block of its own.
    description: Nested,
}

#[derive(JsonSchema)]
#[expect(dead_code, reason = "only its schema is made")]
struct Nested {
    on: Option<bool>,
}

#[test]
fn the_schema_is_draft_07_with_nothing_referred_to() {
    let schema = settings_schema::<Settings>();
    assert_eq!(schema["$schema"], "http://json-schema.org/draft-07/schema#");
    assert_eq!(schema["additionalProperties"], json!(false));
    let text = schema.to_string();
    assert!(!text.contains("$ref"), "{text}");
    assert!(!text.contains("definitions"), "{text}");
}

#[test]
fn a_property_named_like_a_keyword_is_kept() {
    let schema = settings_schema::<Settings>();
    assert_eq!(schema["properties"]["default"]["type"], "integer");
    assert_eq!(
        schema["properties"]["description"]["properties"]["on"]["type"],
        json!(["boolean", "null"])
    );
}

#[test]
fn a_null_default_is_dropped_and_lines_are_joined() {
    let schema = settings_schema::<Settings>();
    assert!(!schema.to_string().contains("\"default\":null"));
    assert_eq!(
        schema["properties"]["default"]["description"],
        "How many, over two lines.\n\nAnd a second paragraph."
    );
}
