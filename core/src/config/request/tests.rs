use serde_json::json;

use super::*;

#[test]
fn every_knob_round_trips_through_its_token_and_unknown_tokens_are_refused() {
    for param in RequestParam::ALL {
        assert_eq!(RequestParam::parse(param.as_str()), Some(param));
    }
    assert_eq!(RequestParam::parse("temperature"), None);
    assert_eq!(
        RequestParam::list(),
        "tool_choice, parallel_tool_calls, response_format, strict_tools, \
         max_completion_tokens, seed"
    );
}

#[test]
fn only_the_tool_knobs_need_a_model_that_calls_tools() {
    let needing: Vec<_> = RequestParam::ALL
        .into_iter()
        .filter(|param| param.needs_tool_calling())
        .collect();
    assert_eq!(
        needing,
        [
            RequestParam::ToolChoice,
            RequestParam::ParallelToolCalls,
            RequestParam::StrictTools
        ]
    );
}

#[test]
fn an_unset_profile_sends_nothing() {
    let knobs = RequestKnobs::default();
    assert!(knobs.configured().is_empty());
    assert!(knobs.params().is_empty());
}

#[test]
fn each_knob_is_sent_under_its_wire_name() {
    let knobs = RequestKnobs {
        tool_choice: Some(ToolChoice::Required),
        parallel_tool_calls: Some(false),
        response_format: Some(ResponseFormat::JsonObject),
        strict_tools: Some(true),
        max_completion_tokens: Some(4096),
        seed: Some(-7),
    };

    assert_eq!(knobs.configured(), RequestParam::ALL);
    assert_eq!(
        Value::Object(knobs.params()),
        json!({
            "tool_choice": "required",
            "parallel_tool_calls": false,
            "response_format": {"type": "json_object"},
            "max_completion_tokens": 4096,
            "seed": -7
        }),
        "strict_tools is a dialect, not a body parameter"
    );
}

#[test]
fn strict_tools_off_is_not_a_knob_and_a_schema_format_keeps_its_strictness() {
    let off = RequestKnobs {
        strict_tools: Some(false),
        ..RequestKnobs::default()
    };
    assert!(off.configured().is_empty());

    let schema = json!({"type": "object"});
    let with = ResponseFormat::JsonSchema {
        name: "answer".to_owned(),
        schema: schema.as_object().unwrap().clone(),
        strict: Some(true),
    };
    let without = ResponseFormat::JsonSchema {
        name: "answer".to_owned(),
        schema: schema.as_object().unwrap().clone(),
        strict: None,
    };
    assert_eq!(
        with.wire(),
        json!({"type": "json_schema", "json_schema": {
            "name": "answer", "schema": {"type": "object"}, "strict": true}})
    );
    assert!(without.wire()["json_schema"].get("strict").is_none());
    assert_eq!(ResponseFormat::Text.wire(), json!({"type": "text"}));
}

#[test]
fn tool_choice_parses_its_three_tokens_only() {
    for token in ToolChoice::TOKENS {
        assert_eq!(ToolChoice::parse(token).unwrap().as_str(), token);
    }
    assert_eq!(ToolChoice::parse("Auto"), None);
    assert_eq!(ToolChoice::parse("function"), None);
}
