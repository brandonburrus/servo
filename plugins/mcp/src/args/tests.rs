use super::*;
use serde_json::json;

fn schema() -> Map<String, Value> {
    json!({
        "type": "object",
        "required": ["owner"],
        "properties": {
            "owner": { "type": "string", "description": "Repository owner" },
            "count": { "type": "integer" },
            "ratio": { "type": "number" },
            "draft": { "type": "boolean" },
            "state": { "type": "string", "enum": ["open", "closed"] },
            "level": { "enum": [1, 2, 3] },
            "either": { "type": ["string", "integer"] },
            "maybe": { "type": ["string", "null"] },
            "labels": { "type": "array", "items": { "type": "string" } },
            "filter": { "type": "object" },
            "mixed": { "type": ["string", "object"] },
            "json": { "type": "string" }
        }
    })
    .as_object()
    .cloned()
    .expect("an object")
}

fn argv(words: &[&str]) -> Vec<String> {
    words.iter().map(|word| (*word).to_owned()).collect()
}

fn parsed(words: &[&str]) -> Map<String, Value> {
    parse(&schema(), &argv(words), None).expect("parses")
}

fn refused(words: &[&str]) -> String {
    parse(&schema(), &argv(words), None)
        .expect_err("refused")
        .problem()
        .to_owned()
}

#[test]
fn flags_are_generated_for_scalar_and_enumerated_properties_only() {
    let names: Vec<String> = flags(&schema()).into_iter().map(|flag| flag.name).collect();
    assert_eq!(
        names,
        [
            "count", "draft", "either", "level", "maybe", "owner", "ratio", "state"
        ]
    );
}

#[test]
fn a_flag_records_whether_it_is_required_and_what_the_schema_says_of_it() {
    let all = flags(&schema());
    let owner = all.iter().find(|flag| flag.name == "owner").unwrap();
    assert!(owner.required);
    assert_eq!(owner.description.as_deref(), Some("Repository owner"));
    assert!(
        !all.iter()
            .find(|flag| flag.name == "count")
            .unwrap()
            .required
    );
}

#[test]
fn a_union_of_types_orders_the_most_specific_first() {
    let all = flags(&schema());
    let either = all.iter().find(|flag| flag.name == "either").unwrap();
    assert_eq!(either.kinds, [Kind::Integer, Kind::String]);
    assert_eq!(either.placeholder(), "<integer|string>");
    let maybe = all.iter().find(|flag| flag.name == "maybe").unwrap();
    assert_eq!(maybe.kinds, [Kind::String], "null adds nothing");
}

#[test]
fn an_enum_placeholder_lists_the_choices() {
    let all = flags(&schema());
    let state = all.iter().find(|flag| flag.name == "state").unwrap();
    assert_eq!(state.placeholder(), "<open|closed>");
}

#[test]
fn a_schema_without_properties_offers_no_flags() {
    assert!(flags(&Map::new()).is_empty());
}

#[test]
fn no_arguments_is_an_empty_object() {
    assert_eq!(parsed(&[]), Map::new());
}

#[test]
fn flags_convert_by_the_schema_type() {
    let args = parsed(&[
        "--owner",
        "octo",
        "--count",
        "5",
        "--ratio=0.5",
        "--draft",
        "true",
        "--state",
        "open",
    ]);
    assert_eq!(
        Value::Object(args),
        json!({ "owner": "octo", "count": 5, "ratio": 0.5, "draft": true, "state": "open" })
    );
}

#[test]
fn a_union_takes_the_first_type_the_value_parses_as() {
    assert_eq!(parsed(&["--either", "42"])["either"], json!(42));
    assert_eq!(
        parsed(&["--either", "forty-two"])["either"],
        json!("forty-two")
    );
}

#[test]
fn a_numeric_enum_keeps_its_type() {
    assert_eq!(parsed(&["--level", "2"])["level"], json!(2));
}

#[test]
fn a_value_may_start_with_a_dash() {
    assert_eq!(parsed(&["--count", "-5"])["count"], json!(-5));
    assert_eq!(parsed(&["--owner=--odd"])["owner"], json!("--odd"));
}

#[test]
fn a_value_keeps_an_equals_sign_inside_it() {
    assert_eq!(parsed(&["--owner=a=b"])["owner"], json!("a=b"));
}

#[test]
fn json_gives_the_whole_object() {
    let args = parsed(&["--json", r#"{"owner":"octo","labels":["a"]}"#]);
    assert_eq!(
        Value::Object(args),
        json!({ "owner": "octo", "labels": ["a"] })
    );
}

#[test]
fn json_dash_reads_the_object_from_stdin() {
    let args = parse(&schema(), &argv(&["--json", "-"]), Some(br#"{"count": 1}"#)).unwrap();
    assert_eq!(Value::Object(args), json!({ "count": 1 }));
}

#[test]
fn json_dash_without_stdin_is_a_usage_error() {
    let error = parse(&schema(), &argv(&["--json", "-"]), None).unwrap_err();
    assert!(error.problem().contains("needs a JSON object on stdin"));
    let error = parse(&schema(), &argv(&["--json", "-"]), Some(b"")).unwrap_err();
    assert!(error.problem().contains("needs a JSON object on stdin"));
}

#[test]
fn json_that_is_not_an_object_or_not_json_is_refused() {
    assert!(refused(&["--json", "[1]"]).contains("must be a JSON object"));
    assert!(refused(&["--json", "{oops"]).contains("not valid JSON"));
    let error = parse(&schema(), &argv(&["--json", "-"]), Some(&[0xff, 0xfe])).unwrap_err();
    assert!(error.problem().contains("not UTF-8"));
}

#[test]
fn json_and_flags_cannot_be_combined() {
    assert!(refused(&["--json", "{}", "--count", "1"]).contains("cannot be combined"));
    assert!(refused(&["--count", "1", "--json", "{}"]).contains("cannot be combined"));
}

#[test]
fn a_repeated_flag_is_refused() {
    assert!(refused(&["--count", "1", "--count", "2"]).contains("given twice"));
    assert!(refused(&["--json", "{}", "--json", "{}"]).contains("given twice"));
}

#[test]
fn an_unknown_flag_lists_the_ones_the_tool_takes() {
    let error = parse(&schema(), &argv(&["--nope", "1"]), None).unwrap_err();
    assert!(error.problem().contains("`--nope`"));
    assert!(error.hint().contains("--count"));
    let error = parse(&Map::new(), &argv(&["--nope", "1"]), None).unwrap_err();
    assert!(error.hint().contains("takes no flags"));
}

#[test]
fn a_property_that_is_not_a_scalar_is_not_a_flag() {
    assert!(refused(&["--labels", "a"]).contains("not a flag this tool takes"));
    assert!(refused(&["--filter", "a"]).contains("not a flag this tool takes"));
    assert!(refused(&["--mixed", "a"]).contains("not a flag this tool takes"));
}

#[test]
fn a_property_named_json_is_reachable_only_through_the_whole_object() {
    let args = parsed(&["--json", r#"{"json":"x"}"#]);
    assert_eq!(args["json"], json!("x"));
}

#[test]
fn a_value_of_the_wrong_type_is_refused_with_the_expected_type() {
    assert!(refused(&["--count", "five"]).contains("takes a integer"));
    assert!(refused(&["--draft", "yes"]).contains("takes a boolean"));
    assert!(refused(&["--ratio", "NaN"]).contains("takes a number"));
}

#[test]
fn a_value_outside_the_enum_lists_the_choices() {
    let error = parse(&schema(), &argv(&["--state", "merged"]), None).unwrap_err();
    assert!(error.problem().contains("does not take `merged`"));
    assert!(error.hint().contains("<open|closed>"));
}

#[test]
fn a_flag_without_a_value_and_a_bare_word_are_usage_errors() {
    assert!(refused(&["--count"]).contains("needs a value"));
    assert!(refused(&["count"]).contains("is not a flag"));
    assert!(refused(&["--"]).contains("is not a flag"));
}

#[test]
fn large_integers_survive() {
    assert_eq!(
        parsed(&["--count", "18446744073709551615"])["count"],
        json!(u64::MAX)
    );
}
