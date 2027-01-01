use serde_json::json;
use servo_agent_plugin_sdk::EndpointSecrets;

use super::*;
use crate::provider::http::Decoder as _;

/// Feed `events` through the decoder the way the transport does.
fn stream(events: &[Value]) -> (Vec<ModelDelta>, Result<(), ProviderError>) {
    let mut decoder = Decoder::default();
    let mut out = Vec::new();
    for event in events {
        match decoder.event(&event.to_string(), &mut out) {
            Ok(over) => assert!(!over, "only the end of the stream ends a reply"),
            Err(error) => return (out, Err(error)),
        }
    }
    let ending = decoder.finish(&mut out);
    (out, ending)
}

fn parts(parts: Value) -> Value {
    json!({"candidates": [{"content": {"role": "model", "parts": parts}, "index": 0}]})
}

fn ended(reason: &str) -> Value {
    json!({"candidates": [{"finishReason": reason}]})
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

fn signed(signature: &str) -> Option<ProviderOpaque> {
    Some(ProviderOpaque::new(
        json!({ "thoughtSignature": signature }),
    ))
}

fn text(text: &str, block: u32, opaque: Option<ProviderOpaque>) -> ModelDelta {
    ModelDelta::Text(
        TextDelta::new(text)
            .with_block(Some(block))
            .with_opaque(opaque),
    )
}

fn thought(text: &str, block: u32, opaque: Option<ProviderOpaque>) -> ModelDelta {
    ModelDelta::Reasoning(
        ReasoningDelta::new(text)
            .with_field(Some(servo_agent_plugin_sdk::ReasoningField::Native))
            .with_block(Some(block))
            .with_opaque(opaque),
    )
}

#[test]
fn a_reply_with_thoughts_text_and_calls_in_pieces() {
    let (deltas, ending) = stream(&[
        parts(json!([{"text": "h", "thought": true}])),
        parts(json!([{"text": "m", "thought": true}])),
        parts(json!([{"text": "Look"}])),
        parts(json!([{"text": "ing."}])),
        parts(json!([
            {"functionCall": {"id": "f1", "name": "bash", "args": {"command": "ls"}}, "thoughtSignature": "s1"},
            {"functionCall": {"id": "f2", "name": "bash"}}
        ])),
        json!({
            "candidates": [{"content": {"parts": []}, "finishReason": "STOP"}],
            "usageMetadata": {
                "promptTokenCount": 300, "cachedContentTokenCount": 200,
                "candidatesTokenCount": 10, "thoughtsTokenCount": 7,
                "totalTokenCount": 317, "serviceTier": "standard"
            },
            "modelVersion": "gemini-helium-001"
        }),
    ]);
    ending.expect("ends");
    assert_eq!(
        deltas[..4],
        [
            thought("h", 0, None),
            thought("m", 0, None),
            text("Look", 1, None),
            text("ing.", 1, None),
        ]
    );
    assert_eq!(
        deltas[4..6],
        [
            ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::new("f1")),
                name: Some("bash".to_owned()),
                arguments: Some(r#"{"command":"ls"}"#.to_owned()),
                opaque: signed("s1"),
            },
            ModelDelta::ToolCall {
                index: 1,
                id: Some(CallId::new("f2")),
                name: Some("bash".to_owned()),
                arguments: Some("{}".to_owned()),
                opaque: None,
            },
        ]
    );
    let counted = |delta: &&ModelDelta| matches!(delta, ModelDelta::Usage(_));
    let counted = deltas.iter().filter(counted).count();
    assert_eq!(
        deltas[6 + counted],
        ModelDelta::Served(ServedBy::new(
            Some("gemini-helium-001".to_owned()),
            None,
            Some("standard".to_owned())
        ))
    );
    let (reason, usage) = finish(&deltas);
    assert_eq!(reason, "tool_calls");
    assert_eq!(
        *usage,
        Usage::new(300, 17, Some(200), None).with_reasoning_tokens(Some(7))
    );
}

#[test]
fn a_signed_piece_is_never_joined_to_another() {
    let (deltas, _) = stream(&[
        parts(json!([{"text": "One"}, {"text": " two", "thoughtSignature": "s1"}])),
        parts(json!([{"text": " three"}, {"text": " four"}])),
        parts(json!([{"text": "", "thoughtSignature": "s2"}])),
        parts(json!([{"text": "", "thoughtSignature": ""}, {"text": ""}])),
        ended("STOP"),
    ]);
    assert_eq!(
        deltas[..deltas.len() - 1],
        [
            text("One", 0, None),
            text(" two", 1, signed("s1")),
            text(" three", 2, None),
            text(" four", 2, None),
            text("", 3, signed("s2")),
        ]
    );
}

#[test]
fn text_after_a_call_or_a_thought_is_a_new_block() {
    let (deltas, _) = stream(&[
        parts(json!([
            {"text": "a"},
            {"text": "b", "thought": true, "thoughtSignature": "s"},
            {"text": "c"},
            {"functionCall": {"id": "f", "name": "bash", "args": {}}},
            {"text": "d"},
            {"executableCode": {"code": "1"}},
        ])),
        ended("STOP"),
    ]);
    assert_eq!(deltas[0], text("a", 0, None));
    assert_eq!(deltas[1], thought("b", 1, signed("s")));
    assert_eq!(deltas[2], text("c", 2, None));
    assert_eq!(deltas[4], text("d", 3, None));
    assert_eq!(deltas.len(), 6, "{deltas:?}");
}

#[test]
fn a_call_without_an_id_gets_one_of_its_own() {
    let call = json!({"functionCall": {"name": "bash", "args": {}}});
    let (deltas, _) = stream(&[parts(json!([call, call])), ended("STOP")]);
    let ids: Vec<&str> = deltas
        .iter()
        .filter_map(|delta| match delta {
            ModelDelta::ToolCall { id: Some(id), .. } => Some(id.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(ids.len(), 2);
    assert_ne!(ids[0], ids[1]);
    assert!(ids.iter().all(|id| id.starts_with("call_")), "{ids:?}");
}

#[test]
fn each_ending_in_servos_words() {
    for (reason, wanted) in [
        ("STOP", "stop"),
        ("MAX_TOKENS", "length"),
        ("CONTINUATION", "length"),
        ("SAFETY", "refusal"),
        ("RECITATION", "refusal"),
        ("BLOCKLIST", "refusal"),
        ("PROHIBITED_CONTENT", "refusal"),
        ("SPII", "refusal"),
        ("LANGUAGE", "LANGUAGE"),
        ("OTHER", "OTHER"),
        ("SOMETHING\u{1b}NEW", "SOMETHINGNEW"),
    ] {
        let (deltas, ending) = stream(&[parts(json!([{"text": "hi"}])), ended(reason)]);
        ending.expect("ends");
        assert_eq!(finish(&deltas).0, wanted, "{reason}");
        assert_eq!(deltas.len(), 2, "{reason}: {deltas:?}");
    }
}

#[test]
fn a_cut_off_reply_with_a_call_is_still_cut_off() {
    let (deltas, _) = stream(&[
        parts(json!([{"functionCall": {"id": "f", "name": "bash"}}])),
        ended("MAX_TOKENS"),
    ]);
    assert_eq!(finish(&deltas).0, "length");
}

/// Google's counts grow through a stream, so each report replaces the one before.
#[test]
fn usage_reported_on_every_event_is_counted_once() {
    let report = |thoughts: u64, answer: u64| {
        json!({
            "candidates": [{"content": {"parts": [{"text": "a"}]}}],
            "usageMetadata": {
                "promptTokenCount": 100, "thoughtsTokenCount": thoughts,
                "candidatesTokenCount": answer
            }
        })
    };
    let mut last = report(7, 5);
    last["candidates"][0]["finishReason"] = json!("STOP");
    let (deltas, ending) = stream(&[report(3, 0), report(7, 2), last]);
    ending.expect("ends");
    let usage = finish(&deltas).1;
    assert_eq!(
        (
            usage.input_tokens,
            usage.output_tokens,
            usage.reasoning_tokens
        ),
        (100, 12, Some(7))
    );
}

#[test]
fn a_refusal_without_a_word_says_why() {
    let blocked = json!({"promptFeedback": {"blockReason": "PROHIBITED_CONTENT"}});
    let explained = json!({"candidates": [
        {"finishReason": "SAFETY", "finishMessage": "Try other words."}
    ]});
    let signed_only = json!({"candidates": [{
        "content": {"parts": [{"text": "", "thoughtSignature": "s"}]}, "finishReason": "SAFETY"
    }]});
    let (deltas, ending) = stream(&[signed_only]);
    ending.expect("ends");
    assert!(
        deltas.contains(&ModelDelta::Text(TextDelta::new(
            "The endpoint refused to answer: SAFETY"
        ))),
        "{deltas:?}"
    );
    for (event, says) in [
        (
            blocked,
            "The endpoint refused to answer: PROHIBITED_CONTENT",
        ),
        (ended("SPII"), "The endpoint refused to answer: SPII"),
        (explained, "Try other words."),
    ] {
        let (deltas, ending) = stream(&[event]);
        ending.expect("ends");
        assert_eq!(deltas[0], ModelDelta::Text(TextDelta::new(says)));
        assert_eq!(finish(&deltas).0, "refusal");
    }
}

#[test]
fn an_ending_the_model_can_do_better_than_is_tried_again() {
    for reason in [
        "MALFORMED_FUNCTION_CALL",
        "MALFORMED_RESPONSE",
        "UNEXPECTED_TOOL_CALL",
    ] {
        let event =
            json!({"candidates": [{"finishReason": reason, "finishMessage": "bad syntax"}]});
        let error: servo_agent_plugin_sdk::Error = stream(&[event]).1.expect_err("an error").into();
        assert!(error.is_retryable(), "{reason}");
        assert!(error.to_string().contains(reason), "{error}");
        assert!(error.to_string().contains("bad syntax"), "{error}");
    }
}

#[test]
fn an_ending_the_request_caused_is_not_tried_again() {
    for reason in ["MISSING_THOUGHT_SIGNATURE", "TOO_MANY_TOOL_CALLS"] {
        let error: servo_agent_plugin_sdk::Error =
            stream(&[ended(reason)]).1.expect_err("an error").into();
        assert!(!error.is_retryable(), "{reason}");
        assert_eq!(error.status(), Some(400));
        assert!(error.to_string().contains(reason), "{error}");
    }
}

#[test]
fn a_stream_that_never_says_how_it_ended_is_broken() {
    let (deltas, ending) = stream(&[parts(json!([{"text": "par"}]))]);
    assert_eq!(deltas, [text("par", 0, None)]);
    assert_eq!(ending, Err(http::no_ending()));
    assert_eq!(stream(&[]).1, Err(http::no_ending()));
}

#[test]
fn an_event_that_is_not_the_apis_json_is_a_decode_error() {
    let mut decoder = Decoder::default();
    for data in ["[DONE", r#"{"candidates": 1}"#] {
        assert!(matches!(
            decoder.event(data, &mut Vec::new()),
            Err(ProviderError::Decode(_))
        ));
    }
}

#[test]
fn an_error_inside_a_stream_is_the_same_kind_as_a_status() {
    let error = |error: Value| -> servo_agent_plugin_sdk::Error {
        stream(&[parts(json!([{"text": "par"}])), json!({"error": error})])
            .1
            .expect_err("an error")
            .into()
    };
    for (code, status, retryable) in [
        (400, "INVALID_ARGUMENT", false),
        (403, "PERMISSION_DENIED", false),
        (429, "RESOURCE_EXHAUSTED", true),
        (500, "INTERNAL", true),
        (503, "UNAVAILABLE", true),
        (504, "DEADLINE_EXCEEDED", true),
    ] {
        let error = error(json!({"code": code, "message": "words", "status": status}));
        assert_eq!(error.status(), Some(code));
        assert_eq!(error.is_retryable(), retryable, "{status}");
        assert!(error.to_string().contains("words"), "{error}");
    }
    assert!(error(json!({"code": 402, "status": "RESOURCE_EXHAUSTED"})).is_quota());
    for (unknown, retryable) in [
        (json!({"message": "words"}), true),
        (json!({"code": "slow_down", "message": "words"}), false),
        (json!({"status": "ODD", "message": "words"}), false),
        (json!({"code": 14, "message": "words"}), false),
    ] {
        let unknown = error(unknown);
        assert_eq!(unknown.is_retryable(), retryable, "{unknown}");
        assert_eq!(unknown.status(), None);
        assert!(unknown.to_string().contains("words"), "{unknown}");
    }
}

#[test]
fn an_unknown_key_inside_a_stream_is_an_unknown_key() {
    let event = json!({"error": {
        "code": 400, "message": "API key not valid.", "status": "INVALID_ARGUMENT",
        "details": [{"@type": "other"}, {"reason": "API_KEY_INVALID"}]
    }});
    let error: servo_agent_plugin_sdk::Error = stream(&[event]).1.expect_err("an error").into();
    assert_eq!(error.status(), Some(401));
}

#[test]
fn a_whole_reply_is_read_like_a_streamed_one() {
    let body = json!({
        "candidates": [{
            "content": {"parts": [{"text": "hm", "thought": true}, {"text": "hi", "thoughtSignature": "s"}]},
            "finishReason": "STOP"
        }],
        "usageMetadata": {"promptTokenCount": 3, "candidatesTokenCount": 1}
    });
    let deltas = Decoder::body(body.to_string().as_bytes()).expect("decodes");
    assert_eq!(deltas[0], thought("hm", 0, None));
    assert_eq!(deltas[1], text("hi", 1, signed("s")));
    assert_eq!(finish(&deltas), ("stop", &Usage::new(3, 1, None, None)));
    assert!(Decoder::body(b"<html>").is_err());
    assert!(Decoder::body(b"{}").is_err());
}

#[test]
fn the_body_of_a_failed_response_names_its_kind_and_reason() {
    let secrets = EndpointSecrets::derive(None, Some("sk-secret-key"), [], &Map::new());
    let read = |status: u16, body: Value| Decoder::api_error(status, &body.to_string(), &secrets);
    let error = read(
        400,
        json!({"error": {
            "code": 400, "message": "no", "status": "INVALID_ARGUMENT",
            "details": [{"reason": "API_KEY_INVALID sk-secret-key"}]
        }}),
    )
    .expect("an error");
    assert_eq!(error.kind.as_deref(), Some("INVALID_ARGUMENT"));
    let code = error.code.expect("a code");
    assert!(code.starts_with("API_KEY_INVALID"), "{code}");
    assert!(!code.contains("sk-secret-key"), "{code}");
    let long = format!("{}sk-secret-key", "x".repeat(250));
    let cut = read(400, json!({"error": {"code": 400, "status": long}})).expect("an error");
    assert!(!cut.kind.expect("a kind").contains("sk-se"));
    let gateway = read(
        400,
        json!({"error": {"code": "bad_model", "message": "no"}}),
    );
    assert_eq!(
        gateway.expect("an error").code.as_deref(),
        Some("bad_model")
    );
    assert!(read(400, json!({"error": {"message": "no"}})).is_none());
    assert!(Decoder::api_error(500, "<html>", &secrets).is_none());
}

/// A gateway can end a stream with the line other APIs end theirs with.
#[test]
fn a_done_line_is_passed_over() {
    let mut decoder = Decoder::default();
    let mut out = Vec::new();
    for data in [
        parts(json!([{"text": "hi"}])).to_string(),
        ended("STOP").to_string(),
        "[DONE]".to_owned(),
    ] {
        assert!(!decoder.event(&data, &mut out).expect("reads"));
    }
    decoder.finish(&mut out).expect("ends");
    assert_eq!(finish(&out).0, "stop");
}
