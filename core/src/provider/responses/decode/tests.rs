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
            Ok(false) => {}
            Ok(true) => break,
            Err(error) => return (out, Err(error)),
        }
    }
    let ending = decoder.finish(&mut out);
    (out, ending)
}

fn added(index: u32, item: Value) -> Value {
    json!({"type": "response.output_item.added", "output_index": index, "item": item})
}

fn done(index: u32, item: Value) -> Value {
    json!({"type": "response.output_item.done", "output_index": index, "item": item})
}

fn piece(kind: &str, index: u32, delta: &str) -> Value {
    json!({"type": format!("response.{kind}.delta"), "output_index": index, "delta": delta})
}

fn summary(index: u32, part: u32, delta: &str) -> Value {
    let mut event = piece("reasoning_summary_text", index, delta);
    event["summary_index"] = json!(part);
    event
}

fn completed(response: Value) -> Value {
    json!({"type": "response.completed", "response": response})
}

fn message(text: &str) -> Value {
    json!({"type": "message", "role": "assistant",
           "content": [{"type": "output_text", "text": text, "annotations": []}]})
}

fn call(arguments: &str) -> Value {
    json!({"type": "function_call", "id": "fc_1", "call_id": "call_1", "name": "bash",
           "arguments": arguments})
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

/// The text of the reply as a surface shows it.
fn said(deltas: &[ModelDelta]) -> String {
    deltas
        .iter()
        .filter_map(|delta| match delta {
            ModelDelta::Text(text) => Some(text.text.as_str()),
            _ => None,
        })
        .collect()
}

fn thought(deltas: &[ModelDelta]) -> (String, Option<Value>) {
    let mut text = String::new();
    let mut item = None;
    for delta in deltas {
        if let ModelDelta::Reasoning(thought) = delta {
            text.push_str(&thought.text);
            item = thought
                .opaque
                .as_ref()
                .map(|item| item.value().clone())
                .or(item);
        }
    }
    (text, item)
}

#[test]
fn a_reply_with_thinking_text_and_a_call_keeps_its_items_apart() {
    let (deltas, ended) = stream(&[
        json!({"type": "response.created", "response": {"status": "in_progress"}}),
        added(0, json!({"type": "reasoning", "id": "rs_1", "summary": []})),
        json!({"type": "response.reasoning_summary_part.added", "output_index": 0, "summary_index": 0}),
        summary(0, 0, "Look "),
        summary(0, 0, "first."),
        summary(0, 1, "Then act."),
        done(
            0,
            json!({"type": "reasoning", "id": "rs_1", "encrypted_content": "abc", "summary": [
                {"type": "summary_text", "text": "Look first."},
                {"type": "summary_text", "text": "Then act."},
            ]}),
        ),
        added(
            1,
            json!({"type": "message", "role": "assistant", "content": []}),
        ),
        piece("output_text", 1, "Looking."),
        done(1, {
            let mut item = message("Looking.");
            item["phase"] = json!("commentary");
            item
        }),
        added(2, call("")),
        piece("function_call_arguments", 2, "{\"command\":"),
        piece("function_call_arguments", 2, "\"ls\"}"),
        json!({"type": "response.function_call_arguments.done", "output_index": 2,
               "arguments": "{\"command\":\"ls\"}"}),
        done(2, call("{\"command\":\"ls\"}")),
        completed(json!({
            "status": "completed", "model": "gpt-test-2026", "service_tier": "default",
            "usage": {
                "input_tokens": 330, "output_tokens": 50,
                "input_tokens_details": {"cached_tokens": 300, "cache_write_tokens": 20},
                "output_tokens_details": {"reasoning_tokens": 7},
            },
        })),
    ]);
    ended.expect("ends");
    let opaque = |value: Value| Some(ProviderOpaque::new(value));
    let thinks = |text: &str| {
        ModelDelta::Reasoning(
            ReasoningDelta::new(text)
                .with_field(Some(servo_agent_plugin_sdk::ReasoningField::Native))
                .with_block(Some(0)),
        )
    };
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
            thinks("Look "),
            thinks("first."),
            thinks("\n\nThen act."),
            ModelDelta::Reasoning(
                ReasoningDelta::new("")
                    .with_block(Some(0))
                    .with_opaque(opaque(
                        json!({"type": "reasoning", "id": "rs_1", "encrypted_content": "abc",
                        "summary": [
                            {"type": "summary_text", "text": 11},
                            {"type": "summary_text", "text": 9},
                        ]})
                    ))
            ),
            ModelDelta::Text(TextDelta::new("Looking.").with_block(Some(1))),
            ModelDelta::Text(
                TextDelta::new("")
                    .with_block(Some(1))
                    .with_opaque(opaque(json!({"phase": "commentary"})))
            ),
            ModelDelta::ToolCall {
                index: 2,
                id: Some(CallId::new("call_1")),
                name: Some("bash".to_owned()),
                arguments: None,
                opaque: None,
            },
            arguments("{\"command\":"),
            arguments("\"ls\"}"),
            ModelDelta::Served(ServedBy::new(
                Some("gpt-test-2026".to_owned()),
                None,
                Some("default".to_owned())
            )),
        ]
    );
    let (reason, usage) = finish(&deltas);
    assert_eq!(reason, FinishReason::TOOL_CALLS);
    assert_eq!(
        *usage,
        Usage::new(330, 50, Some(300), Some(20)).with_reasoning_tokens(Some(7))
    );
}

#[test]
fn a_whole_item_adds_what_its_pieces_left_out() {
    let item = json!({"type": "reasoning", "id": "rs_1", "encrypted_content": "abc",
        "summary": [{"type": "summary_text", "text": "a"}, {"type": "summary_text", "text": "b"}]});
    let (deltas, ended) = stream(&[
        summary(0, 0, "a"),
        done(0, item),
        piece("output_text", 1, "he"),
        done(1, message("hello")),
        done(2, call("{}")),
        completed(json!({})),
    ]);
    ended.expect("ends");
    let (text, item) = thought(&deltas);
    assert_eq!(text, "a\n\nb");
    assert!(item.is_some());
    assert_eq!(said(&deltas), "hello");
    assert!(deltas.contains(&ModelDelta::ToolCall {
        index: 2,
        id: None,
        name: None,
        arguments: Some("{}".to_owned()),
        opaque: None,
    }));
}

/// The item goes back with the text that was shown. One that said something else
/// could not be written again, so it is not kept.
#[test]
fn a_thought_that_streamed_differently_is_shown_and_not_kept() {
    let (deltas, _) = stream(&[
        summary(0, 0, "one thing"),
        done(
            0,
            json!({"type": "reasoning", "encrypted_content": "abc",
                   "summary": [{"type": "summary_text", "text": "another"}]}),
        ),
        completed(json!({})),
    ]);
    assert_eq!(thought(&deltas), ("one thing".to_owned(), None));
}

#[test]
fn a_thought_is_kept_only_when_the_model_can_read_it_again() {
    let kept = |item: Value| thought(&stream(&[done(0, item), completed(json!({}))]).0);
    let summary = json!([{"type": "summary_text", "text": "hm"}]);
    let (text, item) = kept(json!({"type": "reasoning", "id": "rs_1", "summary": summary}));
    assert_eq!(
        (text.as_str(), item),
        ("hm", None),
        "only an id and a summary"
    );
    let (_, item) = kept(json!({"type": "reasoning", "summary": [], "encrypted_content": ""}));
    assert_eq!(item, None);
    let (text, item) =
        kept(json!({"type": "reasoning", "summary": [], "encrypted_content": "abc"}));
    assert_eq!(text, "");
    assert!(item.is_some());
    let raw = json!([{"type": "reasoning_text", "text": "raw"}]);
    let (text, item) = kept(json!({"type": "reasoning", "summary": summary, "content": raw}));
    assert_eq!(text, "hm\n\nraw");
    assert_eq!(item.expect("kept")["content"][0]["text"], 3);
}

/// A phase outlives a redaction and a switch of provider, so it is not a place for
/// an endpoint's own words.
#[test]
fn a_phase_the_api_does_not_have_is_not_kept() {
    for (phase, kept) in [
        (json!("final_answer"), true),
        (json!("commentary"), true),
        (json!("some other words"), false),
        (json!(null), false),
    ] {
        let mut item = message("hi");
        item["phase"] = phase.clone();
        let (deltas, _) = stream(&[done(0, item), completed(json!({}))]);
        let has_one = deltas
            .iter()
            .any(|delta| matches!(delta, ModelDelta::Text(text) if text.opaque.is_some()));
        assert_eq!(has_one, kept, "{phase}");
    }
}

#[test]
fn an_item_of_an_unexpected_shape_is_read_for_what_it_has() {
    for item in [
        json!({"type": "reasoning", "summary": ["text", 1, null, []], "content": "text"}),
        json!({"type": "reasoning"}),
        json!({"type": "message", "content": ["text", {"text": 1}]}),
        json!({"type": "function_call"}),
        json!("text"),
        json!(null),
    ] {
        let (deltas, ended) = stream(&[done(0, item.clone()), completed(json!({}))]);
        ended.expect("ends");
        assert_eq!(said(&deltas), "", "{item}");
        assert_eq!(thought(&deltas), (String::new(), None), "{item}");
    }
}

#[test]
fn an_unencrypted_thought_is_shown_as_it_streams() {
    let mut raw = piece("reasoning_text", 0, "raw");
    raw["content_index"] = json!(0);
    let (deltas, _) = stream(&[raw, completed(json!({}))]);
    assert_eq!(thought(&deltas).0, "raw");
}

#[test]
fn a_reply_ends_the_way_it_says() {
    let ending = |event: Value| {
        let (deltas, ended) = stream(&[piece("output_text", 0, "hi"), event]);
        ended.expect("ends");
        finish(&deltas).0.to_owned()
    };
    let incomplete = |details: Value| {
        json!({"type": "response.incomplete",
               "response": {"status": "incomplete", "incomplete_details": details}})
    };
    assert_eq!(ending(completed(json!({}))), FinishReason::STOP);
    for (details, reason) in [
        (json!({"reason": "max_output_tokens"}), FinishReason::LENGTH),
        (json!({"reason": "content_filter"}), "content_filter"),
        (json!({"reason": "later\u{202e}added"}), "lateradded"),
        (json!({}), "incomplete"),
        (json!(null), "incomplete"),
    ] {
        assert_eq!(ending(incomplete(details)), reason);
    }
}

#[test]
fn a_refusal_is_the_replys_text_and_its_ending() {
    let refusal =
        json!({"type": "message", "content": [{"type": "refusal", "refusal": "I can't."}]});
    let (deltas, _) = stream(&[
        piece("refusal", 0, "I "),
        piece("refusal", 0, "can't."),
        done(0, refusal.clone()),
        completed(json!({})),
    ]);
    assert_eq!(said(&deltas), "I can't.");
    assert_eq!(finish(&deltas).0, FinishReason::REFUSAL);
    let (deltas, _) = stream(&[done(0, refusal), done(1, call("{}")), completed(json!({}))]);
    assert_eq!(finish(&deltas).0, FinishReason::TOOL_CALLS);
}

#[test]
fn a_stream_that_never_ends_the_reply_is_broken() {
    let (deltas, ended) = stream(&[piece("output_text", 0, "hi")]);
    assert_eq!(said(&deltas), "hi");
    assert!(matches!(ended, Err(ProviderError::Stream(_))));
}

#[test]
fn an_error_in_the_stream_is_what_it_would_be_as_a_response() {
    let failed = |error: Value| json!({"type": "response.failed", "response": {"status": "failed", "error": error}});
    let event =
        |code: Value| json!({"type": "error", "code": code, "message": "why", "param": null});
    let nested = |kind: &str| json!({"type": "error", "error": {"type": kind, "message": "why"}});
    for (sent, status, retried) in [
        (
            failed(json!({"code": "server_error", "message": "why"})),
            500,
            true,
        ),
        (
            failed(json!({"code": "rate_limit_exceeded", "message": "why"})),
            429,
            true,
        ),
        (event(json!("slow_down")), 429, true),
        (event(json!("server_is_overloaded")), 503, true),
        (event(json!("context_length_exceeded")), 400, false),
        (event(json!("invalid_prompt")), 400, false),
        (
            failed(json!({"code": "unsupported_image_media_type", "message": "why"})),
            400,
            false,
        ),
        (event(json!("invalid_image")), 400, false),
        (event(json!("image_too_large")), 400, false),
        (event(json!("misalignment_policy_violation")), 403, false),
        (event(json!("insufficient_quota")), 429, false),
        (event(json!("credit_balance_exhausted")), 429, false),
        (event(json!("project_spend_limit_exceeded")), 429, false),
        (
            event(json!("organization_spend_limit_exceeded")),
            429,
            false,
        ),
        (
            event(json!("organization_usage_limit_exceeded")),
            429,
            false,
        ),
        (nested("insufficient_quota"), 429, false),
        // A gateway's number for no credit.
        (event(json!("402")), 402, false),
        (event(json!(402)), 402, false),
        (nested("rate_limit_error"), 429, true),
        (nested("invalid_request_error"), 400, false),
        (nested("authentication_error"), 401, false),
        (nested("permission_error"), 403, false),
        (nested("not_found_error"), 404, false),
        (nested("server_error"), 500, true),
    ] {
        let error = stream(std::slice::from_ref(&sent)).1.expect_err("an error");
        assert_eq!(error.status(), Some(status), "{sent}");
        assert_eq!(error.is_retryable(), retried, "{sent}");
        assert!(error.to_string().contains("why"), "{error}");
    }
}

#[test]
fn an_error_this_build_does_not_know_is_not_tried_again() {
    for code in [json!("bio_policy"), json!(1234)] {
        let sent = json!({"type": "error", "code": code, "message": "why"});
        let error = stream(&[sent]).1.expect_err("an error");
        assert!(matches!(error, ProviderError::Decode(_)), "{error:?}");
        assert!(!error.is_retryable());
    }
    for sent in [
        json!({"type": "error"}),
        json!({"type": "response.failed", "response": {}}),
    ] {
        let error = stream(&[sent]).1.expect_err("an error");
        assert!(matches!(error, ProviderError::Stream(_)), "{error:?}");
    }
}

#[test]
fn rejected_thinking_is_named_the_way_the_loop_reads_it() {
    let sent = json!({"type": "error", "code": "invalid_encrypted_content", "message": "why"});
    let error = stream(&[sent]).1.expect_err("an error");
    assert_eq!(
        (error.status(), error.code()),
        (Some(400), Some("invalid_thinking"))
    );

    let secrets = EndpointSecrets::derive(None, Some("sk-test"), [], &serde_json::Map::new());
    let code = |code: &str| {
        let body = json!({"error": {"code": code, "message": "m", "type": "t"}}).to_string();
        Decoder::api_error(400, &body, &secrets).expect("one").code
    };
    assert_eq!(
        code("invalid_encrypted_content").as_deref(),
        Some("invalid_thinking")
    );
    assert_eq!(
        code("api_key_spend_limit_exceeded").as_deref(),
        Some("insufficient_quota")
    );
    assert_eq!(
        code("context_length_exceeded").as_deref(),
        Some("context_length_exceeded")
    );
    assert!(Decoder::api_error(502, "<html>", &secrets).is_none());
}

#[test]
fn a_whole_body_reads_like_its_stream() {
    let body = json!({
        "status": "completed", "model": "gpt-test",
        "output": [
            {"type": "reasoning", "id": "rs_1", "summary": [], "encrypted_content": "abc"},
            {"type": "web_search_call", "id": "ws_1"},
            message("Looking."),
            call("{}"),
        ],
        "usage": {"input_tokens": 3, "output_tokens": 2},
    });
    let deltas = Decoder::body(body.to_string().as_bytes()).expect("decodes");
    assert!(thought(&deltas).1.is_some());
    assert_eq!(said(&deltas), "Looking.");
    let (reason, usage) = finish(&deltas);
    assert_eq!(reason, FinishReason::TOOL_CALLS);
    assert_eq!(*usage, Usage::new(3, 2, None, None));
}

#[test]
fn a_body_that_is_an_error_or_no_reply_is_refused() {
    let failed = json!({"status": "failed", "error": {"code": "server_error", "message": "why"}});
    let error = Decoder::body(failed.to_string().as_bytes()).expect_err("an error");
    assert_eq!(error.status(), Some(500));
    assert!(Decoder::body(br#"{"status": "queued"}"#).is_err());
    let error = Decoder::body(b"<html>").expect_err("an error");
    assert!(
        matches!(error, servo_agent_plugin_sdk::Error::Decode(_)),
        "{error:?}"
    );
}

#[test]
fn an_event_that_is_not_json_is_a_decode_error() {
    let mut decoder = Decoder::default();
    let error = decoder
        .event("nope", &mut Vec::new())
        .expect_err("an error");
    assert!(matches!(error, ProviderError::Decode(_)));
}

#[test]
fn a_reply_without_usage_or_a_model_still_ends() {
    let (deltas, ended) = stream(&[completed(json!({}))]);
    ended.expect("ends");
    assert_eq!(deltas.len(), 1);
    assert_eq!(*finish(&deltas).1, Usage::default());
}
