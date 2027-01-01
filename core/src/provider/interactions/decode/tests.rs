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

fn open(index: u32, step: Value) -> Value {
    json!({"event_type": "step.start", "index": index, "step": step})
}

fn piece(index: u32, delta: Value) -> Value {
    json!({"event_type": "step.delta", "index": index, "delta": delta})
}

fn completed(interaction: Value) -> Value {
    json!({"event_type": "interaction.completed", "interaction": interaction})
}

fn failure(code: &str) -> Value {
    json!({"event_type": "error", "error": {"code": code, "message": "no"}})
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

fn thinking(index: u32, text: &str, opaque: Option<Value>) -> ModelDelta {
    ModelDelta::Reasoning(
        ReasoningDelta::new(text)
            .with_field(Some(servo_agent_plugin_sdk::ReasoningField::Native))
            .with_block(Some(index))
            .with_opaque(opaque.map(ProviderOpaque::new)),
    )
}

fn said(index: u32, text: &str) -> ModelDelta {
    ModelDelta::Text(TextDelta::new(text).with_block(Some(index)))
}

#[test]
fn a_reply_with_thinking_text_and_a_call_keeps_its_steps_apart() {
    let (deltas, ended) = stream(&[
        json!({"event_type": "interaction.created",
               "interaction": {"id": "", "status": "in_progress", "model": "gemini-test"}}),
        open(0, json!({"type": "thought", "signature": ""})),
        piece(
            0,
            json!({"type": "thought_summary", "content": {"type": "text", "text": "hm"}}),
        ),
        piece(0, json!({"type": "thought_signature", "signature": "sig"})),
        json!({"event_type": "step.stop", "index": 0}),
        open(1, json!({"type": "model_output"})),
        piece(1, json!({"type": "text", "text": "Looking."})),
        open(
            2,
            json!({"type": "function_call", "id": "c1", "name": "bash", "arguments": {}}),
        ),
        piece(2, json!({"type": "arguments_delta", "arguments": ""})),
        piece(
            2,
            json!({"type": "arguments_delta", "arguments": "{\"command\":"}),
        ),
        piece(
            2,
            json!({"type": "arguments_delta", "arguments": "\"ls\"}"}),
        ),
        completed(json!({
            "status": "requires_action", "model": "gemini-test-001", "service_tier": "standard",
            "usage": {"total_input_tokens": 330, "total_cached_tokens": 300,
                      "total_output_tokens": 43, "total_thought_tokens": 7, "total_tokens": 380}
        })),
    ]);
    ended.expect("ends");
    let arguments = |text: &str| ModelDelta::ToolCall {
        index: 2,
        id: None,
        name: None,
        arguments: Some(text.to_owned()),
        opaque: None,
    };
    assert_eq!(
        deltas[..deltas.len() - 1],
        [
            thinking(0, "hm", None),
            thinking(0, "", Some(json!({"type": "thought", "signature": "sig"}))),
            said(1, "Looking."),
            ModelDelta::ToolCall {
                index: 2,
                id: Some(CallId::new("c1")),
                name: Some("bash".to_owned()),
                arguments: None,
                opaque: None,
            },
            arguments("{\"command\":"),
            arguments("\"ls\"}"),
            ModelDelta::Served(ServedBy::new(
                Some("gemini-test-001".to_owned()),
                None,
                Some("standard".to_owned())
            )),
        ]
    );
    let (reason, usage) = finish(&deltas);
    assert_eq!(reason, "tool_calls");
    assert_eq!(
        *usage,
        Usage::new(330, 50, Some(300), None).with_reasoning_tokens(Some(7))
    );
}

#[test]
fn a_step_that_opens_with_content_loses_none_of_it() {
    let (deltas, ended) = stream(&[
        open(
            0,
            json!({"type": "thought", "summary": [{"type": "text", "text": "a"}]}),
        ),
        piece(
            0,
            json!({"type": "thought_summary", "content": {"type": "text", "text": "b"}}),
        ),
        open(
            1,
            json!({"type": "model_output", "content": [{"type": "text", "text": "x"}]}),
        ),
        piece(1, json!({"type": "text", "text": "y"})),
        open(
            2,
            json!({"type": "function_call", "id": "c", "name": "bash", "signature": "s",
                   "arguments": {"command": "ls"}}),
        ),
        completed(json!({"status": "requires_action"})),
    ]);
    ended.expect("ends");
    assert_eq!(
        deltas[..4],
        [
            thinking(0, "a", None),
            thinking(0, "b", None),
            said(1, "x"),
            said(1, "y")
        ]
    );
    assert_eq!(
        deltas[4],
        ModelDelta::ToolCall {
            index: 2,
            id: Some(CallId::new("c")),
            name: Some("bash".to_owned()),
            arguments: Some(r#"{"command":"ls"}"#.to_owned()),
            opaque: Some(ProviderOpaque::new(json!({"signature": "s"}))),
        }
    );
}

#[test]
fn every_ending_is_read_as_one_the_loop_knows() {
    for (status, canonical) in [
        ("completed", "stop"),
        ("requires_action", "tool_calls"),
        ("incomplete", "length"),
        ("requires_continuation", "length"),
        ("something_new", "something_new"),
    ] {
        let (deltas, ended) = stream(&[completed(json!({"status": status}))]);
        ended.expect("ends");
        assert_eq!(finish(&deltas).0, canonical, "{status}");
    }
}

#[test]
fn a_failed_reply_is_an_error_with_the_code_it_came_with() {
    // One that names nothing is a stream that broke, which is tried again.
    for status in ["failed", "cancelled", ""] {
        for errors in [json!([]), json!([{"message": "words"}])] {
            let sent = completed(json!({"status": status, "errors": errors}));
            let (_, ended) = stream(&[sent]);
            assert!(matches!(ended, Err(ProviderError::Stream(_))), "{ended:?}");
        }
    }
    let errors = json!([{"message": "words"}]);
    let (deltas, ended) = stream(&[completed(json!({"status": "incomplete", "errors": errors}))]);
    ended.expect("ends");
    assert_eq!(finish(&deltas).0, "length");
    for status in ["failed", "incomplete"] {
        let (_, ended) = stream(&[completed(json!({
            "status": status, "errors": [{"code": "service_unavailable", "message": "busy"}]
        }))]);
        let error = ended.expect_err("failed");
        assert_eq!(error.status(), Some(503));
        assert!(error.is_retryable());
    }
}

#[test]
fn an_incomplete_reply_with_an_unknown_reason_is_cut_off() {
    let errors = json!([{"code": "some_limit", "message": "too much"}]);
    let (deltas, ended) = stream(&[completed(json!({"status": "incomplete", "errors": errors}))]);
    ended.expect("ends");
    assert_eq!(finish(&deltas).0, "length");
    let (_, ended) = stream(&[completed(json!({"status": "failed", "errors": errors}))]);
    assert!(matches!(ended, Err(ProviderError::Decode(_))), "{ended:?}");
}

#[test]
fn a_blocked_answer_is_a_refusal_wherever_it_is_said() {
    for code in [
        "safety",
        "recitation",
        "language",
        "prohibited_content",
        "spii",
        "blocklist",
        "content_blocked",
    ] {
        let ending = json!({"status": "failed", "errors": [{"code": code, "message": "no"}]});
        let body = json!({"error": {"code": code, "message": "no"}}).to_string();
        for deltas in [
            stream(&[failure(code)]).0,
            stream(&[completed(ending.clone())]).0,
            Decoder::body(ending.to_string().as_bytes()).expect("an answer"),
            Decoder::refusal(&body, &EndpointSecrets::default()).expect("a refusal"),
        ] {
            assert_eq!(deltas[0], ModelDelta::Text(TextDelta::new("no")), "{code}");
            assert_eq!(finish(&deltas).0, "refusal", "{code}");
        }
    }
    let secrets = EndpointSecrets::default();
    assert!(Decoder::refusal("<html>", &secrets).is_none());
    let other = json!({"error": {"code": "invalid_request", "message": "no"}});
    assert!(Decoder::refusal(&other.to_string(), &secrets).is_none());
}

#[test]
fn a_refusal_after_some_text_adds_none() {
    let (deltas, ended) = stream(&[
        piece(0, json!({"type": "text", "text": "Well"})),
        failure("safety"),
    ]);
    ended.expect("ends");
    assert_eq!(deltas.len(), 2, "{deltas:?}");
}

#[test]
fn an_error_event_has_the_status_its_code_stands_for() {
    for (code, status) in [
        ("invalid_request", 400),
        ("failed_precondition", 400),
        ("parameter_unknown", 400),
        ("authentication", 401),
        ("permission_denied", 403),
        ("not_found", 404),
        ("model_not_found", 404),
        ("already_exists", 409),
        ("aborted", 409),
        ("out_of_range", 416),
        ("rate_limit_exceeded", 429),
        ("too_many_requests", 429),
        ("cancelled", 499),
        ("api_error", 500),
        ("unimplemented", 501),
        ("service_unavailable", 503),
        ("deadline_exceeded", 504),
    ] {
        let error = stream(&[failure(code)]).1.expect_err("failed");
        assert_eq!(error.status(), Some(status), "{code}");
        assert_eq!(error.code(), Some(code));
    }
    for (code, status) in [("quota_exceeded", 429), ("payment_required", 402)] {
        let error = stream(&[failure(code)]).1.expect_err("failed");
        assert_eq!(error.status(), Some(status), "{code}");
        assert_eq!(error.code(), Some("insufficient_quota"), "{code}");
        assert!(!error.is_retryable(), "{code}");
    }
}

#[test]
fn a_call_the_model_got_wrong_is_asked_for_again_and_an_unknown_failure_is_not() {
    for (code, retried) in [
        ("malformed_function_call", true),
        ("malformed_tool_call", true),
        ("unexpected_tool_call", true),
        ("too_many_tool_calls", false),
        ("missing_thought_signature", false),
        ("new_code", false),
    ] {
        let error = stream(&[failure(code)]).1.expect_err("failed");
        assert_eq!(error.is_retryable(), retried, "{code}");
    }
    // One that says nothing about itself is a stream that broke.
    let unnamed = json!({"event_type": "error", "error": {"message": "words"}});
    let error = stream(&[unnamed]).1.expect_err("failed");
    assert!(matches!(&error, ProviderError::Stream(message) if message.contains("words")));
    let bare = json!({"event_type": "error", "error": {"code": "new_code"}});
    let error = stream(&[bare]).1.expect_err("failed");
    assert!(error.to_string().contains("new_code"), "{error}");
}

#[test]
fn a_stream_that_stops_early_is_an_error() {
    let mut decoder = Decoder::default();
    let mut out = Vec::new();
    let text = piece(0, json!({"type": "text", "text": "hal"}));
    assert!(!decoder.event(&text.to_string(), &mut out).expect("reads"));
    assert!(decoder.event("[DONE]", &mut out).expect("reads"));
    assert_eq!(out.len(), 1);
    assert!(matches!(
        decoder.finish(&mut out),
        Err(ProviderError::Stream(_))
    ));
}

#[test]
fn unknown_events_steps_and_deltas_are_passed_over() {
    let (deltas, ended) = stream(&[
        json!({"event_type": "someday", "index": "x"}),
        json!({"event_type": "interaction.status_update", "status": "in_progress"}),
        open(
            0,
            json!({"type": "google_search_call", "arguments": {"queries": []}}),
        ),
        piece(
            0,
            json!({"type": "google_search_call", "arguments": {"queries": ["x"]}, "signature": "s"}),
        ),
        open(1, json!({"type": "model_output"})),
        piece(1, json!({"type": "image", "data": "aGk="})),
        piece(1, json!({})),
        completed(json!({"status": "completed"})),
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
fn a_whole_reply_decodes_like_a_streamed_one() {
    let body = json!({
        "status": "requires_action", "model": "gemini-test",
        "steps": [
            {"type": "thought", "signature": "sig", "summary": [{"type": "text", "text": "hm"}]},
            {"type": "model_output", "content": [{"type": "text", "text": "ok"}]},
            {"type": "function_call", "id": "c", "name": "bash", "arguments": {"command": "ls"}}
        ],
        "usage": {"total_input_tokens": 3, "total_output_tokens": 4}
    });
    let deltas = Decoder::body(body.to_string().as_bytes()).expect("decodes");
    assert_eq!(deltas.len(), 6, "{deltas:?}");
    assert_eq!(
        deltas[1],
        thinking(0, "", Some(json!({"type": "thought", "signature": "sig"})))
    );
    assert_eq!(finish(&deltas).0, "tool_calls");
    assert_eq!(finish(&deltas).1.output_tokens, 4);
    assert!(Decoder::body(b"<html>").is_err());
}

/// Redaction reads a block's text and not its provider data, and a summary can nest
/// deeper than a log can be read back.
#[test]
fn only_the_text_of_a_summary_is_kept() {
    let step = json!({"type": "thought", "signature": "sig", "summary": [
        {"type": "text", "text": "a", "note": "n"},
        {"type": "image", "data": "aGk=", "mime_type": "image/png"},
        {"type": "text", "text": "b"},
        [[["deep"]]],
    ]});
    let signed = Some(json!({"type": "thought", "signature": "sig"}));
    let expected = [thinking(0, "ab", None), thinking(0, "", signed)];
    let body = json!({"status": "completed", "steps": [step]}).to_string();
    let whole = Decoder::body(body.as_bytes()).expect("decodes");
    assert_eq!(whole[..2], expected);
    let start = json!({"event_type": "step.start", "index": 0, "step": step});
    assert_eq!(stream(&[start]).0, expected);
}

#[test]
fn an_error_page_is_no_api_error() {
    let secrets = EndpointSecrets::default();
    assert_eq!(Decoder::api_error(502, "<html>", &secrets), None);
}
