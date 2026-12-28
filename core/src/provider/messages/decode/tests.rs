use serde_json::json;
use servo_agent_sdk::EndpointSecrets;

use super::*;
use crate::provider::http::Decoder as _;

/// Feed `events` through the decoder the way the transport does.
fn stream(events: &[Value]) -> (Vec<ModelDelta>, Result<(), ProviderError>) {
    let mut decoder = Decoder::default();
    let mut out = Vec::new();
    for event in events {
        match decoder.event(&event.to_string(), &mut out) {
            Ok(false) => {}
            Ok(true) => break,
            Err(error) => return (out, Err(error)),
        }
    }
    let ending = decoder.finish(&mut out);
    (out, ending)
}

fn start(usage: Value) -> Value {
    json!({"type": "message_start", "message": {
        "type": "message", "role": "assistant", "model": "claude-opus-5-6",
        "content": [], "stop_reason": null, "usage": usage
    }})
}

fn open(index: u32, block: Value) -> Value {
    json!({"type": "content_block_start", "index": index, "content_block": block})
}

fn piece(index: u32, delta: Value) -> Value {
    json!({"type": "content_block_delta", "index": index, "delta": delta})
}

fn ending(delta: Value, usage: Value) -> Value {
    json!({"type": "message_delta", "delta": delta, "usage": usage})
}

fn stop() -> Value {
    json!({"type": "message_stop"})
}

fn finish(deltas: &[ModelDelta]) -> (&str, &Usage) {
    match deltas.last() {
        Some(ModelDelta::Finish {
            finish_reason,
            usage,
        }) => (finish_reason.as_str(), usage),
        other => panic!("not an ending: {other:?}"),
    }
}

#[test]
fn a_reply_with_thinking_text_and_a_call_keeps_its_blocks_apart() {
    let (deltas, ended) = stream(&[
        start(
            json!({"input_tokens": 10, "cache_creation_input_tokens": 20,
                     "cache_read_input_tokens": 300, "output_tokens": 1}),
        ),
        open(
            0,
            json!({"type": "thinking", "thinking": "", "signature": ""}),
        ),
        json!({"type": "ping"}),
        piece(0, json!({"type": "thinking_delta", "thinking": "hm"})),
        piece(0, json!({"type": "signature_delta", "signature": "sig"})),
        json!({"type": "content_block_stop", "index": 0}),
        open(1, json!({"type": "redacted_thinking", "data": "xyz"})),
        open(2, json!({"type": "text", "text": ""})),
        piece(2, json!({"type": "text_delta", "text": "Looking."})),
        open(
            3,
            json!({"type": "tool_use", "id": "toolu_1", "name": "bash", "input": {}}),
        ),
        piece(3, json!({"type": "input_json_delta", "partial_json": ""})),
        piece(
            3,
            json!({"type": "input_json_delta", "partial_json": "{\"command\":"}),
        ),
        piece(
            3,
            json!({"type": "input_json_delta", "partial_json": "\"ls\"}"}),
        ),
        ending(
            json!({"stop_reason": "tool_use", "stop_sequence": null}),
            json!({"output_tokens": 50, "output_tokens_details": {"thinking_tokens": 7}}),
        ),
        stop(),
    ]);
    ended.expect("ends");
    let opaque = |value: Value| Some(ProviderOpaque::new(value));
    let arguments = |text: &str| ModelDelta::ToolCall {
        index: 3,
        id: None,
        name: None,
        arguments: Some(text.to_owned()),
        opaque: None,
    };
    assert_eq!(
        deltas[0],
        ModelDelta::Usage(Usage::new(330, 1, Some(300), Some(20)))
    );
    assert_eq!(
        deltas[1..deltas.len() - 1],
        [
            ModelDelta::Reasoning(
                ReasoningDelta::new("hm")
                    .with_field(Some(servo_agent_sdk::ReasoningField::Native))
                    .with_block(Some(0))
            ),
            ModelDelta::Reasoning(
                ReasoningDelta::new("")
                    .with_field(Some(servo_agent_sdk::ReasoningField::Native))
                    .with_block(Some(0))
                    .with_opaque(opaque(json!({"type": "thinking", "signature": "sig"})))
            ),
            ModelDelta::Reasoning(
                ReasoningDelta::new("")
                    .with_field(Some(servo_agent_sdk::ReasoningField::Native))
                    .with_block(Some(1))
                    .with_opaque(opaque(json!({"type": "redacted_thinking", "data": "xyz"})))
            ),
            ModelDelta::Text(TextDelta::new("Looking.").with_block(Some(2))),
            ModelDelta::ToolCall {
                index: 3,
                id: Some(CallId::new("toolu_1")),
                name: Some("bash".to_owned()),
                arguments: None,
                opaque: None,
            },
            arguments("{\"command\":"),
            arguments("\"ls\"}"),
            ModelDelta::Served(ServedBy::new(
                Some("claude-opus-5-6".to_owned()),
                None,
                None
            )),
        ]
    );
    let (reason, usage) = finish(&deltas);
    assert_eq!(reason, "tool_calls");
    assert_eq!(
        *usage,
        Usage::new(330, 50, Some(300), Some(20)).with_reasoning_tokens(Some(7))
    );
}

#[test]
fn every_ending_is_read_as_one_the_loop_knows() {
    for (wire, canonical) in [
        ("end_turn", "stop"),
        ("stop_sequence", "stop"),
        ("tool_use", "tool_calls"),
        ("max_tokens", "length"),
        ("model_context_window_exceeded", "length"),
        ("refusal", "refusal"),
        ("something_new", "something_new"),
    ] {
        let (deltas, ended) = stream(&[ending(json!({"stop_reason": wire}), json!({}))]);
        ended.expect("ends");
        assert_eq!(finish(&deltas).0, canonical, "{wire}");
    }
}

#[test]
fn a_silent_refusal_says_why_and_one_with_text_is_left_alone() {
    let refusal = ending(
        json!({"stop_reason": "refusal", "stop_details": {
            "type": "refusal", "category": "cyber", "explanation": "Not this."
        }}),
        json!({"output_tokens": 2}),
    );
    let (deltas, _) = stream(std::slice::from_ref(&refusal));
    assert_eq!(deltas[0], ModelDelta::Text(TextDelta::new("Not this.")));

    let spoken = piece(0, json!({"type": "text_delta", "text": "Well"}));
    let (deltas, _) = stream(&[spoken, refusal]);
    assert_eq!(deltas.len(), 2, "{deltas:?}");
}

#[test]
fn a_reply_that_broke_its_schema_is_an_error() {
    let (_, ended) = stream(&[ending(
        json!({"stop_reason": "schema_enforcement_failed"}),
        json!({}),
    )]);
    assert!(matches!(ended, Err(ProviderError::Stream(_))), "{ended:?}");
}

#[test]
fn a_stream_that_stops_early_is_an_error() {
    let (deltas, ended) = stream(&[
        start(json!({"input_tokens": 1})),
        piece(0, json!({"type": "text_delta", "text": "hal"})),
    ]);
    assert!(matches!(
        deltas[..],
        [ModelDelta::Usage(_), ModelDelta::Text(_)]
    ));
    assert!(matches!(ended, Err(ProviderError::Stream(_))), "{ended:?}");
}

#[test]
fn unknown_events_blocks_and_deltas_are_passed_over() {
    let (deltas, ended) = stream(&[
        json!({"type": "someday", "index": "x"}),
        open(0, json!({"type": "hologram", "data": 1})),
        piece(0, json!({"type": "citations_delta", "citation": {}})),
        ending(json!({"stop_reason": "end_turn"}), json!({})),
        stop(),
    ]);
    ended.expect("ends");
    assert_eq!(deltas.len(), 1, "{deltas:?}");
}

#[test]
fn an_event_that_is_not_json_is_a_decode_error() {
    let outcome = Decoder::default().event("{", &mut Vec::new());
    assert!(matches!(outcome, Err(ProviderError::Decode(_))));
}

#[test]
fn an_error_event_has_the_status_its_type_stands_for() {
    for (kind, status) in [
        ("invalid_request_error", 400),
        ("authentication_error", 401),
        ("billing_error", 402),
        ("permission_error", 403),
        ("not_found_error", 404),
        ("conflict_error", 409),
        ("request_too_large", 413),
        ("rate_limit_error", 429),
        ("api_error", 500),
        ("timeout_error", 504),
        ("overloaded_error", 529),
    ] {
        let (_, ended) =
            stream(&[json!({"type": "error", "error": {"type": kind, "message": "no"}})]);
        assert!(
            matches!(&ended, Err(ProviderError::Status { status: got, error_type, .. })
                if *got == status && error_type.as_deref() == Some(kind)),
            "{kind}: {ended:?}"
        );
    }
    let (_, ended) = stream(&[json!({"type": "error", "error": {"type": "new_error"}})]);
    assert!(matches!(ended, Err(ProviderError::Decode(_))), "{ended:?}");
}

/// A gateway that breaks off may say no more than that it did.
#[test]
fn an_error_event_with_neither_a_type_nor_a_code_can_be_retried() {
    let error = |error: Value| {
        let (_, ended) = stream(&[json!({"type": "error", "error": error})]);
        ended.expect_err("an error")
    };
    for unnamed in [json!({"message": "words"}), json!({})] {
        let unnamed = error(unnamed);
        assert!(matches!(unnamed, ProviderError::Stream(_)), "{unnamed}");
    }
    let coded = error(json!({"message": "words", "details": {"error_code": "odd"}}));
    assert!(matches!(coded, ProviderError::Decode(_)), "{coded}");
    assert!(coded.to_string().contains("words"), "{coded}");
}

#[test]
fn an_error_body_gets_the_code_the_loop_acts_on() {
    let secrets = EndpointSecrets::derive(None, Some("sk-test"), [], &Map::new());
    let code = |status, error: Value| {
        Decoder::api_error(status, &json!({"error": error}).to_string(), &secrets)
            .and_then(|error| error.code)
    };
    let bad = |message: &str| json!({"type": "invalid_request_error", "message": message});
    assert_eq!(
        code(
            400,
            bad("prompt is too long: 1000001 tokens > 1000000 maximum")
        )
        .as_deref(),
        Some("context_length_exceeded")
    );
    for message in [
        "messages.1.content.0: Invalid `signature` in `thinking` block. The block is bound to a \
         different conversation.",
        "messages.1.content.0: `thinking` or `redacted_thinking` blocks in the latest assistant \
         message cannot be modified.",
    ] {
        assert_eq!(code(400, bad(message)).as_deref(), Some("invalid_thinking"));
        assert_eq!(code(500, bad(message)), None);
    }
    assert_eq!(
        code(400, bad("adaptive thinking is not supported on this model")),
        None
    );
    let limited = |code: &str| json!({"type": "rate_limit_error", "message": "", "details": {"error_code": code}});
    assert_eq!(
        code(429, limited("enforced_spend_limit_reached")).as_deref(),
        Some("insufficient_quota")
    );
    let billing = json!({"type": "billing_error", "message": "no"});
    assert_eq!(
        code(402, billing.clone()).as_deref(),
        Some("insufficient_quota")
    );
    let (_, ended) = stream(&[json!({"type": "error", "error": billing})]);
    assert_eq!(
        ended.expect_err("an error").code(),
        Some("insufficient_quota")
    );
    assert_eq!(
        code(429, limited("leaks sk-test")).as_deref(),
        Some("leaks [redacted]")
    );
}

#[test]
fn an_error_page_is_no_api_error_unless_it_says_the_request_is_too_large() {
    let secrets = EndpointSecrets::default();
    assert_eq!(Decoder::api_error(502, "<html>", &secrets), None);
    let error = Decoder::api_error(413, "<html>", &secrets).expect("an error");
    assert_eq!(error.code.as_deref(), Some("context_length_exceeded"));
}

#[test]
fn a_whole_reply_decodes_like_a_streamed_one() {
    let body = json!({
        "type": "message", "model": "claude-opus-5-6", "stop_reason": "tool_use",
        "content": [
            {"type": "thinking", "thinking": "hm", "signature": "sig"},
            {"type": "text", "text": "ok"},
            {"type": "tool_use", "id": "toolu_1", "name": "bash", "input": {"command": "ls"}}
        ],
        "usage": {"input_tokens": 3, "output_tokens": 4, "service_tier": "standard"}
    });
    let deltas = Decoder::body(body.to_string().as_bytes()).expect("decodes");
    assert_eq!(deltas.len(), 6, "{deltas:?}");
    assert!(
        matches!(&deltas[3], ModelDelta::ToolCall { arguments: Some(arguments), .. }
        if arguments == r#"{"command":"ls"}"#)
    );
    assert!(matches!(&deltas[4], ModelDelta::Served(served)
        if served.service_tier.as_deref() == Some("standard")));
    assert_eq!(finish(&deltas).1.input_tokens, 3);
    assert!(Decoder::body(b"<html>").is_err());
}
