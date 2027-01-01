use serde_json::json;

use super::*;

fn schema(value: &Value) -> AnswerSchema {
    AnswerSchema::parse("s.json", value.to_string().as_bytes())
        .unwrap_or_else(|fail| panic!("{fail}"))
}

fn refused(value: &Value) -> String {
    match AnswerSchema::parse("s.json", value.to_string().as_bytes()) {
        Ok(_) => panic!("{value} compiled"),
        Err(fail) => fail.to_string(),
    }
}

fn person() -> AnswerSchema {
    schema(&json!({
        "type": "object",
        "properties": {"name": {"type": "string"}, "tags": {"type": "array", "items": {"$ref": "#/$defs/tag"}}},
        "required": ["name"],
        "additionalProperties": false,
        "$defs": {"tag": {"type": "string", "maxLength": 3}},
    }))
}

fn reasons(schema: &AnswerSchema, answer: &str) -> Vec<(String, String)> {
    let errors = schema.check(answer).expect_err("the answer does not fit");
    errors.into_iter().map(|e| (e.path, e.message)).collect()
}

#[test]
fn an_answer_that_fits_is_its_value() {
    let value = person().check("\n {\"name\":\"Ada\",\"tags\":[\"abc\"]} \n");
    assert_eq!(value, Ok(json!({"name": "Ada", "tags": ["abc"]})));
}

#[test]
fn a_misfit_names_each_place_and_why() {
    let found = reasons(&person(), r#"{"tags":["ok","long tag",4]}"#);
    let places: Vec<&str> = found.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(places.len(), 3, "{found:?}");
    for place in ["", "/tags/1", "/tags/2"] {
        assert!(places.contains(&place), "{place} in {found:?}");
    }
    assert!(
        found
            .iter()
            .any(|(_, why)| why.contains("missing properties 'name'"))
    );
}

#[test]
fn prose_a_fence_and_silence_are_not_answers() {
    let schema = person();
    for answer in [
        "Here you are.",
        "```json\n{\"name\":\"Ada\"}\n```",
        "{\"name\":\"A",
    ] {
        let found = reasons(&schema, answer);
        assert!(found[0].1.starts_with("not JSON: "), "{answer}: {found:?}");
    }
    assert_eq!(reasons(&schema, " \n")[0].1, "the model gave no answer");
}

#[test]
fn null_is_an_answer_when_the_schema_takes_it() {
    assert_eq!(
        schema(&json!({"type": "null"})).check("null"),
        Ok(Value::Null)
    );
}

#[test]
fn a_format_is_held_to() {
    let schema = schema(&json!({"type": "string", "format": "date"}));
    assert!(schema.check("\"2026-12-24\"").is_ok());
    assert!(
        reasons(&schema, "\"tomorrow\"")[0]
            .1
            .contains("is not valid date")
    );
}

#[test]
fn the_reasons_are_few_and_short() {
    let schema = schema(&json!({"type": "array", "items": {"type": "string", "pattern": "^a$"}}));
    let answer = json!(vec!["b".repeat(5_000); 100]).to_string();
    let found = reasons(&schema, &answer);
    assert_eq!(found.len(), MOST_ERRORS);
    assert!(
        found
            .iter()
            .all(|(_, why)| why.chars().count() <= LONGEST_ERROR + 3)
    );
}

#[test]
fn a_schema_that_is_not_one_is_refused() {
    assert!(refused(&json!([1])).contains("is not a JSON object"));
    assert!(refused(&json!(true)).contains("is not a JSON object"));
    let invalid = refused(&json!({"type": "strnig"}));
    assert!(
        invalid.contains("is not a valid JSON Schema: at /type"),
        "{invalid}"
    );
    let text = AnswerSchema::parse("s.json", b"{")
        .err()
        .expect("not JSON")
        .to_string();
    assert!(text.starts_with("s.json is not JSON: "), "{text}");
}

#[test]
fn a_schema_never_reads_another_document() {
    let dir = tempfile::tempdir().expect("a directory");
    let other = dir.path().join("other.json");
    std::fs::write(&other, r#"{"type":"string"}"#).expect("a file");
    for target in [
        format!("file://{}", other.display()),
        "other.json".to_owned(),
        "https://example.com/a.json".to_owned(),
    ] {
        let why = refused(&json!({"$ref": target}));
        assert!(why.contains("which Servo does not load"), "{target}: {why}");
    }
}

#[test]
fn a_dialect_nobody_knows_is_refused() {
    let why = refused(&json!({"$schema": "https://example.com/dialect", "type": "string"}));
    assert!(why.contains("https://example.com/dialect"), "{why}");
}

#[test]
fn an_older_draft_is_read_as_that_draft() {
    let schema = schema(&json!({
        "$schema": "http://json-schema.org/draft-07/schema#",
        "definitions": {"n": {"type": "integer"}},
        "$ref": "#/definitions/n",
    }));
    assert!(schema.check("4").is_ok());
    assert!(schema.check("\"4\"").is_err());
}

#[test]
fn a_file_that_is_not_there_is_named() {
    let missing = SchemaSource::File(PathBuf::from("/nowhere/s.json"));
    let fail = AnswerSchema::read(&missing).err().expect("no file");
    assert!(
        fail.to_string()
            .starts_with("/nowhere/s.json could not be read")
    );
}

#[test]
fn the_place_of_a_reason_is_short_too() {
    let schema = schema(&json!({"type": "object", "additionalProperties": {"type": "string"}}));
    let found = reasons(&schema, &json!({"k".repeat(5_000): 1}).to_string());
    assert!(found[0].0.chars().count() <= LONGEST_ERROR + 3);
}

/// `levels` arrays, one in the other.
fn nested(levels: usize) -> String {
    format!("{}{}", "[".repeat(levels), "]".repeat(levels))
}

/// An answer that the log could not be read back with would lose the whole session.
#[test]
fn an_answer_nests_no_deeper_than_a_log_can_hold() {
    let schema = schema(&json!({}));
    let deepest = schema.check(&nested(DEEPEST_ANSWER)).expect("it fits");
    let event = servo_agent_plugin_sdk::Event::committed(
        1,
        "2026-12-24T10:00:00.000Z",
        servo_agent_plugin_sdk::CommittedPayload::RunResult {
            result: servo_agent_plugin_sdk::protocol::AnswerResult::fits(deepest),
        },
    );
    let line = serde_json::to_string(&event).expect("written");
    serde_json::from_str::<Value>(&line).expect("read back");

    let found = reasons(&schema, &nested(DEEPEST_ANSWER + 1));
    assert_eq!(found[0].1, "it nests more than 64 levels");
}

/// Each level of this answer fits only the second of two alternatives, and is gone
/// through whole for the first one as well.
#[test]
fn a_check_that_takes_too_long_is_given_up() {
    let node = |op: &str| {
        json!({
            "type": "object",
            "properties": {"left": {"$ref": "#/$defs/node"}, "op": {"const": op}},
            "required": ["left", "op"],
        })
    };
    let schema = schema(&json!({
        "$ref": "#/$defs/node",
        "$defs": {"node": {"anyOf": [{"type": "integer"}, node("add"), node("mul")]}},
    }));
    let answer = (0..50).fold(json!(1), |left, _| json!({"left": left, "op": "mul"}));
    assert_eq!(schema.validated(answer, Duration::from_millis(100)), None);
    let small = json!({"left": 1, "op": "mul"});
    assert_eq!(schema.check(&small.to_string()), Ok(small));
}

#[test]
fn a_schema_is_only_as_large_as_its_check_can_follow() {
    let chain = |links: usize| {
        let mut defs = Map::new();
        for link in 0..links {
            let next = json!({"$ref": format!("#/$defs/{}", link + 1)});
            defs.insert(link.to_string(), next);
        }
        defs.insert(links.to_string(), json!({"type": "string"}));
        json!({"$ref": "#/$defs/0", "$defs": defs})
    };
    let links = LARGEST_SCHEMA / 32;
    let longest = chain(links);
    assert!(longest.to_string().len() <= LARGEST_SCHEMA);
    assert_eq!(schema(&longest).check("\"a\""), Ok(json!("a")));
    assert!(refused(&chain(2 * links)).contains("s.json is larger than 256 KiB"));
}

/// `/dev/zero` and a pipe nobody closes have no end to read to.
#[test]
fn no_more_of_a_schema_is_read_than_one_may_have() {
    assert_eq!(bounded(&b"{}"[..]).expect("read"), b"{}");
    let read = bounded(std::io::repeat(b' ')).expect("read");
    assert_eq!(read.len(), LARGEST_SCHEMA + 1);
    let refused = AnswerSchema::read(&SchemaSource::File("/dev/zero".into()))
        .err()
        .expect("refused");
    assert!(
        refused.to_string().contains("larger than 256 KiB"),
        "{refused}"
    );
}
