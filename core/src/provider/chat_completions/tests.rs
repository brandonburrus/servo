use servo_agent_plugin_sdk::{ReasoningDelta, TextDelta};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use reqwest::header::{HeaderName, RETRY_AFTER};
use serde_json::json;

use super::*;
use crate::config::{Endpoint, KeySource};
use crate::provider::http::Timeouts;
use crate::provider::http::{
    ERROR_BODY_BYTES, MAX_EVENT_BYTES, api_error_of, data_of, event_end, redact_error,
    retry_after_ms,
};
use reqwest::header::HeaderMap;
use servo_agent_plugin_sdk::{BlobRef, ContentPart, Message, ToolCall, ToolDefinition};

fn endpoint(extra_body: Map<String, Value>) -> Endpoint {
    Endpoint {
        api: DEFAULT_API.to_owned(),
        base_url: "http://127.0.0.1:1/v1".to_owned(),
        key: KeySource::Env("SERVO_TEST_KEY".to_owned()),
        extra_body,
        headers: BTreeMap::new(),
    }
}

fn subject(extra_body: Map<String, Value>) -> ChatCompletions {
    ChatCompletions::with_key(&endpoint(extra_body), "test-model", "sk-test")
        .expect("the client builds")
}

fn request() -> ModelRequest {
    ModelRequest::new(
        "You are servo.".to_owned(),
        vec![Message::User {
            content: vec![ContentPart::Text {
                text: "make notes.txt".to_owned(),
            }],
            name: None,
        }],
        ToolDefinition::bash(),
        Map::new(),
        None,
        false,
        servo_agent_plugin_sdk::Media::default(),
    )
}

/// The reply stream is not `Debug`, so the usual `expect_err` does not apply.
fn expect_error<T>(result: Result<T>) -> Error {
    match result {
        Ok(_) => panic!("expected an error"),
        Err(error) => error,
    }
}

fn body(request: &ModelRequest) -> Value {
    let wire = subject(Map::new()).encode(request).expect("encodes");
    serde_json::from_slice(&wire.body).expect("the body is json")
}

#[test]
fn the_same_request_always_encodes_to_the_same_bytes() {
    let provider = subject(Map::new());
    let request = request();
    let first = provider.encode(&request).expect("encodes");
    let second = provider.encode(&request).expect("encodes");
    assert_eq!(first.body, second.body);
    // Byte-for-byte stable across instances, too: nothing here is random or
    // clock-derived.
    let third = subject(Map::new()).encode(&request).expect("encodes");
    assert_eq!(first.body, third.body);
}

#[test]
fn canonical_reasoning_effort_sets_the_field_and_overrides_configured_values() {
    let mut extra_body = Map::new();
    extra_body.insert("reasoning_effort".to_owned(), json!("low"));
    let mut req = request();
    req.params
        .insert("reasoning_effort".to_owned(), json!("medium"));
    req.reasoning_effort = Some(servo_agent_plugin_sdk::ReasoningEffort::parse("high").unwrap());
    let wire = subject(extra_body).encode(&req).expect("encodes");
    let body: Value = serde_json::from_slice(&wire.body).expect("the body is json");
    assert_eq!(body["reasoning_effort"], "high");
}

#[test]
fn an_absent_reasoning_effort_leaves_no_configured_field_behind() {
    let mut extra_body = Map::new();
    extra_body.insert("reasoning_effort".to_owned(), json!("low"));
    let body = body_with(&request(), extra_body);
    assert!(body.get("reasoning_effort").is_none(), "{body}");

    let mut req = request();
    req.params
        .insert("reasoning_effort".to_owned(), json!("medium"));
    let body = body_with(&req, Map::new());
    assert!(body.get("reasoning_effort").is_none(), "{body}");
}

#[test]
fn the_wire_body_has_the_dialect_shape() {
    let body = body(&request());
    assert_eq!(body["model"], "test-model");
    assert_eq!(body["stream"], true);
    // Streamed usage arrives in a final chunk, and only when it is asked for.
    assert_eq!(body["stream_options"]["include_usage"], true);
    assert_eq!(body["messages"][0]["role"], "system");
    assert_eq!(body["messages"][0]["content"], "You are servo.");
    assert_eq!(body["messages"][1]["role"], "user");
    assert_eq!(body["messages"][1]["content"], "make notes.txt");
    assert_eq!(body["tools"][0]["type"], "function");
    assert_eq!(body["tools"][0]["function"]["name"], "bash");
    assert!(body["tools"][0]["function"]["parameters"]["properties"]["command"].is_object());
}

#[test]
fn an_assistant_turn_with_tool_calls_encodes_as_the_dialect_expects() {
    let mut request = request();
    request.messages.push(Message::Assistant {
        blocks: {
            let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
            if let Some(reasoning) = None::<String>
                && !reasoning.is_empty()
            {
                blocks.push(servo_agent_plugin_sdk::AssistantBlock::reasoning(
                    reasoning, None,
                ));
            }
            let text = String::new();
            if !text.is_empty() {
                blocks.push(servo_agent_plugin_sdk::AssistantBlock::text(text));
            }
            blocks.extend(
                (vec![ToolCall::new(
                    CallId::new("call_7"),
                    "bash".to_owned(),
                    r#"{"command":"touch notes.txt","description":"Create notes"}"#.to_owned(),
                )])
                .into_iter()
                .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
            );
            blocks
        },
        reasoning_details: None,
        reasoning_field: None,
        name: None,
    });
    request.messages.push(Message::Tool {
        tool_call_id: CallId::new("call_7"),
        content: vec![ContentPart::Text {
            text: "exit=0 0.0s\n".to_owned(),
        }],
        is_error: false,
        annotations: Vec::new(),
    });
    let body = body(&request);
    let assistant = &body["messages"][2];
    assert_eq!(assistant["role"], "assistant");
    assert_eq!(assistant["content"], Value::Null);
    assert_eq!(assistant["tool_calls"][0]["id"], "call_7");
    assert_eq!(assistant["tool_calls"][0]["function"]["name"], "bash");
    assert_eq!(
        assistant["tool_calls"][0]["function"]["arguments"],
        r#"{"command":"touch notes.txt","description":"Create notes"}"#
    );
    let tool = &body["messages"][3];
    assert_eq!(tool["role"], "tool");
    assert_eq!(tool["tool_call_id"], "call_7");
    assert_eq!(tool["content"], "exit=0 0.0s\n");
}

#[test]
fn params_beat_extra_body_and_the_fixed_keys_beat_both() {
    let mut extra_body = Map::new();
    extra_body.insert("temperature".to_owned(), json!(0.0));
    extra_body.insert("model".to_owned(), json!("from-config"));
    extra_body.insert("stream".to_owned(), json!(false));
    let mut request = request();
    request.params.insert("temperature".to_owned(), json!(0.7));
    let body = body_with(&request, extra_body);
    assert_eq!(body["temperature"], 0.7);
    assert_eq!(body["model"], "test-model");
    // Streaming is the dialect's own business, so neither a config nor a
    // hook gets to turn it off by accident.
    assert_eq!(body["stream"], true);
}

#[test]
fn no_stream_asks_for_the_whole_reply_and_drops_the_stream_options() {
    let mut request = request();
    request.params.insert("stream".to_owned(), json!(false));
    let body = body(&request);
    assert_eq!(body["stream"], false);
    assert!(body.get("stream_options").is_none());
}

fn body_with(request: &ModelRequest, extra_body: Map<String, Value>) -> Value {
    let wire = subject(extra_body).encode(request).expect("encodes");
    serde_json::from_slice(&wire.body).expect("the body is json")
}

#[test]
fn a_request_without_tools_omits_the_key_entirely() {
    let mut request = request();
    request.tools.clear();
    assert!(body(&request).get("tools").is_none());
}

const PNG_BYTES: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";
const PDF_BYTES: &[u8] = b"%PDF-1.7\n%%EOF\n";

fn attached_request(parts: Vec<ContentPart>, held: &[(&str, &[u8])]) -> ModelRequest {
    let mut request = request();
    request.messages = vec![Message::User {
        content: parts,
        name: None,
    }];
    for (blob, bytes) in held {
        request.media.insert(BlobRef::new(*blob), bytes.to_vec());
    }
    request
}

fn image(blob: &str) -> ContentPart {
    ContentPart::Image {
        media_type: "image/png".to_owned(),
        blob: BlobRef::new(blob),
        name: Some("shot.png".to_owned()),
    }
}

fn text(text: &str) -> ContentPart {
    ContentPart::Text {
        text: text.to_owned(),
    }
}

#[test]
fn an_image_goes_over_as_a_data_url_ahead_of_the_text_it_was_sent_with() {
    let request = attached_request(
        vec![image("sha256:img"), text("what is this?")],
        &[("sha256:img", PNG_BYTES)],
    );
    let body = body(&request);
    assert_eq!(
        body["messages"][1]["content"],
        json!([
            {
                "type": "image_url",
                "image_url": { "url": format!("data:image/png;base64,{}", BASE64.encode(PNG_BYTES)) }
            },
            { "type": "text", "text": "what is this?" }
        ])
    );
}

#[test]
fn a_pdf_goes_over_as_a_file_part_with_its_name() {
    let request = attached_request(
        vec![
            ContentPart::Document {
                media_type: "application/pdf".to_owned(),
                blob: BlobRef::new("sha256:pdf"),
                name: "spec.pdf".to_owned(),
            },
            text("summarize"),
        ],
        &[("sha256:pdf", PDF_BYTES)],
    );
    let body = body(&request);
    assert_eq!(
        body["messages"][1]["content"][0],
        json!({
            "type": "file",
            "file": {
                "filename": "spec.pdf",
                "file_data": format!("data:application/pdf;base64,{}", BASE64.encode(PDF_BYTES))
            }
        })
    );
    assert_eq!(body["messages"][1]["content"][1]["text"], "summarize");
}

/// The request holds references; an encoder given none of the bytes refuses
/// instead of sending a hash where the endpoint expects a picture.
#[test]
fn an_attachment_whose_bytes_were_not_supplied_is_refused_by_name() {
    let request = attached_request(vec![image("sha256:missing"), text("hi")], &[]);
    let error = subject(Map::new())
        .encode(&request)
        .expect_err("no bytes to send");
    assert!(
        matches!(&error, Error::Invalid(message) if message.contains("sha256:missing")),
        "{error:?}"
    );
}

#[test]
fn a_document_that_is_not_a_pdf_is_refused_naming_its_type() {
    let request = attached_request(
        vec![ContentPart::Document {
            media_type: "text/plain".to_owned(),
            blob: BlobRef::new("sha256:doc"),
            name: "notes.txt".to_owned(),
        }],
        &[("sha256:doc", b"words")],
    );
    let error = subject(Map::new())
        .encode(&request)
        .expect_err("only pdf is sent");
    assert!(
        matches!(&error, Error::Invalid(message) if message.contains("text/plain") && message.contains("application/pdf")),
        "{error:?}"
    );
}

#[test]
fn an_attachment_with_no_text_is_still_a_part_list_not_a_bare_string() {
    let request = attached_request(vec![image("sha256:img")], &[("sha256:img", PNG_BYTES)]);
    let body = body(&request);
    assert!(body["messages"][1]["content"].is_array());
}

/// Two encodings of one request are byte-identical, which is what lets a
/// stored hash be checked later by encoding it again.
#[test]
fn a_request_with_attachments_encodes_to_the_same_bytes_every_time() {
    let request = attached_request(
        vec![image("sha256:img"), text("again")],
        &[("sha256:img", PNG_BYTES)],
    );
    let first = subject(Map::new()).encode(&request).expect("encodes");
    let second = subject(Map::new()).encode(&request).expect("encodes");
    assert_eq!(first.body, second.body);
}

#[test]
fn media_not_cited_by_a_message_adds_nothing_to_the_body() {
    let plain = request();
    let mut held = request();
    held.media
        .insert(BlobRef::new("sha256:unused"), vec![1, 2, 3]);
    assert_eq!(
        subject(Map::new()).encode(&plain).expect("encodes").body,
        subject(Map::new()).encode(&held).expect("encodes").body
    );
}

#[test]
fn the_reply_decodes_into_text_tool_calls_usage_and_a_finish() {
    let reply = br#"{"choices":[{"message":{"role":"assistant","content":"working",
            "tool_calls":[{"id":"call_1","type":"function",
            "function":{"name":"bash","arguments":"{\"command\":\"ls\"}"}}]},
            "finish_reason":"tool_calls"}],
            "usage":{"prompt_tokens":11,"completion_tokens":7,"prompt_tokens_details":{"cached_tokens":3}}}"#;
    let deltas = decode_body(reply).expect("decodes");
    assert_eq!(deltas[0], ModelDelta::Text(TextDelta::new("working")));
    assert_eq!(
        deltas[1],
        ModelDelta::ToolCall {
            index: 0,
            id: Some(CallId::new("call_1")),
            name: Some("bash".into()),
            arguments: Some(r#"{"command":"ls"}"#.into()),
            opaque: None,
        }
    );
    assert_eq!(
        deltas[2],
        ModelDelta::Finish {
            finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
            usage: Usage::new(11, 7, Some(3), None),
        }
    );
    assert_eq!(deltas.len(), 3);
}

/// An endpoint older than `tool_calls` sends one `function_call` and says so
/// in the ending. It is the same call, so the loop must execute it rather
/// than end the turn with an unexecuted one.
#[test]
fn the_deprecated_function_call_decodes_as_one_call() {
    let reply = br#"{"choices":[{"message":{"role":"assistant","content":"working",
            "function_call":{"name":"bash","arguments":"{\"command\":\"ls\"}"}},
            "finish_reason":"function_call"}],
            "usage":{"prompt_tokens":5,"completion_tokens":2}}"#;
    let deltas = decode_body(reply).expect("decodes");
    assert_eq!(
        deltas,
        vec![
            ModelDelta::Text(TextDelta::new("working")),
            ModelDelta::ToolCall {
                index: 0,
                id: Some(CallId::new(LEGACY_CALL_ID)),
                name: Some("bash".into()),
                arguments: Some(r#"{"command":"ls"}"#.into()),
                opaque: None,
            },
            ModelDelta::Finish {
                finish_reason: FinishReason::new(FinishReason::TOOL_CALLS),
                usage: Usage::new(5, 2, None, None),
            },
        ]
    );
}

fn usage_of(usage: &str) -> Usage {
    serde_json::from_str::<WireUsage>(usage)
        .expect("the usage object parses")
        .into_usage()
}

#[test]
fn a_gateway_that_nests_reads_and_writes_reports_both() {
    // OpenRouter and OpenAI: reads and writes under `prompt_tokens_details`.
    let usage = usage_of(
        r#"{"prompt_tokens":10339,"completion_tokens":7,
                "prompt_tokens_details":{"cached_tokens":10318,"cache_write_tokens":21}}"#,
    );
    assert_eq!(usage, Usage::new(10_339, 7, Some(10_318), Some(21)));
}

#[test]
fn deepseeks_top_level_hit_count_is_the_cache_read() {
    let usage = usage_of(
        r#"{"prompt_tokens":900,"completion_tokens":4,
                "prompt_cache_hit_tokens":768,"prompt_cache_miss_tokens":132}"#,
    );
    assert_eq!(usage.cached_tokens, Some(768));
    assert_eq!(usage.cache_write_tokens, None);
    assert_eq!(
        usage.input_tokens, 900,
        "the hit count is part of the prompt"
    );
}

#[test]
fn litellms_anthropic_write_count_is_the_cache_write() {
    let usage = usage_of(
        r#"{"prompt_tokens":2000,"completion_tokens":9,
                "prompt_tokens_details":{"cached_tokens":1500},
                "cache_creation_input_tokens":300}"#,
    );
    assert_eq!(usage.cached_tokens, Some(1_500));
    assert_eq!(usage.cache_write_tokens, Some(300));
}

#[test]
fn the_nested_counts_win_where_an_endpoint_sends_both_spellings() {
    let usage = usage_of(
        r#"{"prompt_tokens":100,"completion_tokens":1,
                "prompt_tokens_details":{"cached_tokens":40,"cache_write_tokens":5},
                "prompt_cache_hit_tokens":99,"cache_creation_input_tokens":98}"#,
    );
    assert_eq!(usage.cached_tokens, Some(40));
    assert_eq!(usage.cache_write_tokens, Some(5));
}

#[test]
fn a_zero_is_a_report_and_an_absent_count_is_not() {
    // A miss is the signal a hit rate needs, so zero stays zero.
    let zero = usage_of(
        r#"{"prompt_tokens":10,"completion_tokens":1,
                "prompt_tokens_details":{"cached_tokens":0,"cache_write_tokens":0}}"#,
    );
    assert_eq!(zero.cached_tokens, Some(0));
    assert_eq!(zero.cache_write_tokens, Some(0));

    let silent = usage_of(r#"{"prompt_tokens":10,"completion_tokens":1}"#);
    assert_eq!(silent.cached_tokens, None);
    assert_eq!(silent.cache_write_tokens, None);

    let empty_details =
        usage_of(r#"{"prompt_tokens":10,"completion_tokens":1,"prompt_tokens_details":{}}"#);
    assert_eq!(empty_details.cached_tokens, None);
    assert_eq!(empty_details.cache_write_tokens, None);
}

#[test]
fn a_whole_replys_finish_carries_the_cache_counts() {
    let usage = r#""usage":{"prompt_tokens":50,"completion_tokens":2,
            "prompt_tokens_details":{"cached_tokens":30,"cache_write_tokens":8}}"#;
    let whole = format!(
        r#"{{"choices":[{{"message":{{"content":"hi"}},"finish_reason":"stop"}}],{usage}}}"#
    );
    let deltas = decode_body(whole.as_bytes()).expect("decodes");
    let Some(ModelDelta::Finish { usage: whole, .. }) = deltas.last() else {
        panic!("a reply ends in a finish: {deltas:?}");
    };
    assert_eq!(whole.cached_tokens, Some(30));
    assert_eq!(whole.cache_write_tokens, Some(8));
}

/// The old shape can omit the arguments of a function that takes none. The
/// call still decodes, and the loop's argument parse is what tells the model
/// what was missing.
#[test]
fn a_function_call_without_arguments_still_decodes_the_call() {
    let reply = br#"{"choices":[{"message":{"function_call":{"name":"bash"}}}]}"#;
    let deltas = decode_body(reply).expect("decodes");
    assert_eq!(
        deltas[0],
        ModelDelta::ToolCall {
            index: 0,
            id: Some(CallId::new(LEGACY_CALL_ID)),
            name: Some("bash".into()),
            arguments: Some(String::new()),
            opaque: None,
        }
    );
}

/// A function call with no function to call is not a call.
#[test]
fn a_function_call_without_a_name_is_a_decode_error() {
    let reply = br#"{"choices":[{"message":{"function_call":{"arguments":"{}"}}}]}"#;
    assert!(matches!(decode_body(reply), Err(Error::Decode(_))));
}

/// An endpoint that carries both spellings is still one reply with one call.
#[test]
fn the_modern_tool_calls_shape_wins_when_a_reply_carries_both() {
    let reply = br#"{"choices":[{"message":{"content":"",
            "tool_calls":[{"id":"call_1","type":"function",
            "function":{"name":"bash","arguments":"{\"command\":\"new\"}"}}],
            "function_call":{"name":"bash","arguments":"{\"command\":\"old\"}"}},
            "finish_reason":"tool_calls"}]}"#;
    let deltas = decode_body(reply).expect("decodes");
    let calls: Vec<_> = deltas
        .iter()
        .filter(|delta| matches!(delta, ModelDelta::ToolCall { .. }))
        .collect();
    assert_eq!(calls.len(), 1, "{deltas:?}");
    assert!(matches!(
        calls[0],
        ModelDelta::ToolCall { id: Some(id), arguments: Some(arguments), .. }
            if id.as_str() == "call_1" && arguments.as_str() == r#"{"command":"new"}"#
    ));
}

/// The vocabulary is open for a reason: an ending servo does not know is
/// recorded as the endpoint wrote it.
#[test]
fn an_unknown_ending_is_recorded_as_the_endpoint_wrote_it() {
    let reply = br#"{"choices":[{"message":{"content":""},"finish_reason":"content_filter"}]}"#;
    let deltas = decode_body(reply).expect("decodes");
    assert!(matches!(
        &deltas[0],
        ModelDelta::Finish { finish_reason, .. }
            if finish_reason.as_str() == "content_filter"
    ));
}

#[test]
fn a_reply_without_usage_or_a_finish_reason_still_decodes() {
    let reply = br#"{"choices":[{"message":{"content":"done"}}]}"#;
    let deltas = decode_body(reply).expect("decodes");
    assert_eq!(
        deltas[1],
        ModelDelta::Finish {
            finish_reason: FinishReason::new(FinishReason::STOP),
            usage: Usage::default(),
        }
    );
}

/// Thinking-mode endpoints send the thought before the answer, and it goes
/// over as its own delta so a surface can draw the wait rather than the reply.
#[test]
fn a_reasoning_content_becomes_a_delta_before_the_text() {
    let reply = br#"{"choices":[{"message":{"reasoning_content":"counting","content":"three"}}]}"#;
    let deltas = decode_body(reply).expect("decodes");
    assert_eq!(
        deltas[0],
        ModelDelta::Reasoning(ReasoningDelta::new("counting"))
    );
    assert_eq!(deltas[1], ModelDelta::Text(TextDelta::new("three")));
}

/// The streaming path reads the same field out of each chunk, ahead of that
/// chunk's content.
#[tokio::test]
async fn a_streamed_thought_arrives_before_the_words() {
    let (base_url, server) = serve_once(sse(&[
        r#"{"choices":[{"delta":{"reasoning_content":"thinking"}}]}"#,
        r#"{"choices":[{"delta":{"content":"hi"}}]}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
    ]))
    .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let mut deltas = Vec::new();
    while let Some(delta) = futures::StreamExt::next(&mut stream).await {
        deltas.push(delta.expect("a delta"));
    }
    server.await.expect("the server finishes");
    assert_eq!(
        deltas[0],
        ModelDelta::Reasoning(ReasoningDelta::new("thinking"))
    );
    assert_eq!(deltas[1], ModelDelta::Text(TextDelta::new("hi")));
}

#[test]
fn an_empty_content_is_not_a_delta() {
    let reply = br#"{"choices":[{"message":{"content":"","tool_calls":[]}}]}"#;
    let deltas = decode_body(reply).expect("decodes");
    assert_eq!(deltas.len(), 1);
}

#[test]
fn a_malformed_reply_is_a_decode_error_not_a_stream_error() {
    // Decode is not retryable; letting a 200 with junk be retried would hide
    // a broken endpoint behind six identical failures.
    assert!(matches!(
        decode_body(b"not json"),
        Err(error) if matches!(error, Error::Decode(_)) && !error.is_retryable()
    ));
    assert!(matches!(
        decode_body(br#"{"choices":[]}"#),
        Err(Error::Decode(_))
    ));
}

/// A fixed reading of the clock, so a date's wait is a number a test can name.
fn now() -> jiff::Timestamp {
    "2015-10-21T07:28:00Z".parse().expect("a timestamp")
}

fn waits(headers: &[(&str, &str)]) -> Option<u64> {
    let mut map = HeaderMap::new();
    for (name, value) in headers {
        map.insert(
            HeaderName::from_bytes(name.as_bytes()).expect("a header name"),
            value.parse().expect("a header value"),
        );
    }
    retry_after_ms(&map, now())
}

#[test]
fn a_retry_after_in_seconds_is_carried_in_milliseconds() {
    assert_eq!(waits(&[("retry-after", "2")]), Some(2_000));
    assert_eq!(waits(&[("retry-after", " 7 ")]), Some(7_000));
    assert_eq!(waits(&[]), None);
}

#[test]
fn retry_after_ms_is_read_in_milliseconds_and_a_decimal_rounds_up() {
    assert_eq!(waits(&[("retry-after-ms", "1500")]), Some(1_500));
    assert_eq!(waits(&[("retry-after-ms", "0")]), Some(0));
    assert_eq!(waits(&[("retry-after-ms", "1500.2")]), Some(1_501));
    assert_eq!(waits(&[("retry-after-ms", "1500.0")]), Some(1_500));
}

#[test]
fn retry_after_ms_wins_over_the_seconds_form_which_wins_over_a_date() {
    let date = "Wed, 21 Oct 2015 07:28:30 GMT";
    assert_eq!(
        waits(&[
            ("retry-after-ms", "250"),
            ("retry-after", "9"),
            ("x-unrelated", "1")
        ]),
        Some(250)
    );
    assert_eq!(waits(&[("retry-after", "9")]), Some(9_000));
    assert_eq!(waits(&[("retry-after", date)]), Some(30_000));
    assert_eq!(
        waits(&[("retry-after-ms", "250"), ("retry-after", date)]),
        Some(250)
    );
}

#[test]
fn a_retry_after_date_is_measured_against_the_clock() {
    assert_eq!(
        waits(&[("retry-after", "Wed, 21 Oct 2015 07:28:30 GMT")]),
        Some(30_000)
    );
    // The clock has milliseconds and the date does not: the wait is the gap.
    let mut headers = HeaderMap::new();
    headers.insert(
        RETRY_AFTER,
        "Wed, 21 Oct 2015 07:28:30 GMT"
            .parse()
            .expect("a header value"),
    );
    let later: jiff::Timestamp = "2015-10-21T07:28:00.250Z".parse().expect("a timestamp");
    assert_eq!(retry_after_ms(&headers, later), Some(29_750));
}

#[test]
fn a_retry_after_date_already_past_is_a_wait_of_zero() {
    assert_eq!(
        waits(&[("retry-after", "Wed, 21 Oct 2015 07:27:00 GMT")]),
        Some(0)
    );
    assert_eq!(
        waits(&[("retry-after", "Wed, 21 Oct 2015 07:28:00 GMT")]),
        Some(0),
        "a date that is now"
    );
}

#[test]
fn a_retry_after_that_is_not_a_wait_leaves_the_pacing_to_the_backoff() {
    for garbage in [
        "",
        "soon",
        "-5",
        "2.5",
        "1e3",
        "+4",
        "Wed, 32 Oct 2015 07:28:30 GMT",
        "Tue, 21 Oct 2015 07:28:30 GMT",
    ] {
        assert_eq!(waits(&[("retry-after", garbage)]), None, "{garbage:?}");
    }
    for garbage in ["", "soon", "-5", "NaN", "inf", "1e3", ".5", "5."] {
        assert_eq!(waits(&[("retry-after-ms", garbage)]), None, "{garbage:?}");
    }
}

/// A malformed millisecond header is no answer, so the standard header after
/// it still gets to pace the retry.
#[test]
fn a_malformed_retry_after_ms_falls_through_to_retry_after() {
    assert_eq!(
        waits(&[("retry-after-ms", "soon"), ("retry-after", "3")]),
        Some(3_000)
    );
}

#[test]
fn a_huge_retry_after_saturates_instead_of_overflowing() {
    assert_eq!(
        waits(&[("retry-after", "18446744073709551615")]),
        Some(u64::MAX)
    );
    assert_eq!(
        waits(&[("retry-after", "99999999999999999999999999")]),
        Some(u64::MAX)
    );
    assert_eq!(
        waits(&[("retry-after-ms", "99999999999999999999999999.5")]),
        Some(u64::MAX)
    );
    assert_eq!(
        waits(&[("retry-after", "Thu, 30 Dec 9999 12:00:00 GMT")]),
        Some(251_956_758_720_000)
    );
}

/// One request to a real socket, with the request bytes captured.
async fn serve_once(response: String) -> (String, tokio::task::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let address: SocketAddr = listener.local_addr().expect("has an address");
    let handle = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accepts");
        let mut request = Vec::new();
        let mut chunk = [0_u8; 4_096];
        loop {
            let read = socket.read(&mut chunk).await.expect("reads");
            if read == 0 {
                break;
            }
            request.extend_from_slice(&chunk[..read]);
            let text = String::from_utf8_lossy(&request);
            if let Some(head) = text.find("\r\n\r\n") {
                let length = text[..head]
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                if request.len() >= head + 4 + length {
                    break;
                }
            }
        }
        socket.write_all(response.as_bytes()).await.expect("writes");
        socket.flush().await.expect("flushes");
        String::from_utf8_lossy(&request).into_owned()
    });
    (format!("http://{address}"), handle)
}

fn served(response: &str) -> ChatCompletions {
    ChatCompletions::with_key(
        &Endpoint {
            api: DEFAULT_API.to_owned(),
            base_url: response.to_owned(),
            key: KeySource::Env("SERVO_TEST_KEY".to_owned()),
            extra_body: Map::new(),
            headers: BTreeMap::new(),
        },
        "test-model",
        "sk-test",
    )
    .expect("the client builds")
}

fn post(body: &str) -> String {
    let content_type = "content-type: application/json\r\n";
    let length = format!("content-length: {}\r\n", body.len());
    format!("HTTP/1.1 200 OK\r\n{content_type}{length}connection: close\r\n\r\n{body}")
}
fn sse(chunks: &[&str]) -> String {
    let mut body = String::new();
    for chunk in chunks {
        body.push_str("data: ");
        body.push_str(chunk);
        body.push_str("\n\n");
    }
    body.push_str("data: [DONE]\n\n");
    format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[tokio::test]
async fn a_request_reaches_the_endpoint_and_its_reply_becomes_deltas() {
    let (base_url, server) = serve_once(sse(&[
        r#"{"choices":[{"delta":{"content":"hi"}}]}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        r#"{"choices":[],"usage":{"prompt_tokens":3,"completion_tokens":1}}"#,
    ]))
    .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let sent = wire.body.clone();
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let mut deltas = Vec::new();
    while let Some(delta) = futures::StreamExt::next(&mut stream).await {
        deltas.push(delta.expect("a delta"));
    }
    assert_eq!(deltas.len(), 2);
    assert_eq!(deltas[0], ModelDelta::Text(TextDelta::new("hi")));
    assert!(
        matches!(&deltas[1], ModelDelta::Finish { finish_reason, usage } if finish_reason.as_str() == "stop"
                && usage.input_tokens == 3 && usage.output_tokens == 1),
        "{:?}",
        deltas[1]
    );
    let captured = server.await.expect("the server finishes");
    assert!(
        captured.starts_with("POST /chat/completions HTTP/1.1"),
        "{captured}"
    );
    assert!(captured.contains("accept: text/event-stream"), "{captured}");
    assert!(
        captured.contains("authorization: Bearer sk-test"),
        "{captured}"
    );
    // The body arrived byte-for-byte as encoded.
    assert!(
        captured.ends_with(std::str::from_utf8(&sent).expect("utf-8 body")),
        "{captured}"
    );
}

/// A reply whose events end with bare CRs, as a server may send them.
fn sse_cr(chunks: &[&str]) -> String {
    let mut body = String::new();
    for chunk in chunks {
        body.push_str("data: ");
        body.push_str(chunk);
        body.push_str("\r\r");
    }
    body.push_str("data: [DONE]\r\r");
    format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[test]
fn a_blank_line_is_any_two_line_endings() {
    // A terminator split across reads is not an event: the second half has
    // not arrived, so there is nothing to hand on yet.
    assert_eq!(event_end(b"data: 1\r"), None);
    assert_eq!(event_end(b"data: 1\r\n"), None);
    assert_eq!(event_end(b"data: 1\n"), None);
    for terminator in ["\n\n", "\r\r", "\r\n\r\n", "\r\n\r", "\n\r\n"] {
        let buffer = format!("data: 1{terminator}data: 2\n\n");
        let end = event_end(buffer.as_bytes()).expect("one event");
        assert_eq!(
            end,
            "data: 1".len() + terminator.len(),
            "{terminator:?} ended the event at {end}"
        );
    }
}

#[test]
fn a_payload_of_several_lines_joins_on_any_line_ending() {
    let data = data_of(b"event: chunk\rdata: {\rdata: 1}\r\r");
    assert_eq!(data.as_deref(), Some("{\n1}"));
}

#[tokio::test]
async fn a_reply_whose_events_end_with_carriage_returns_still_streams() {
    let (base_url, server) = serve_once(sse_cr(&[
        r#"{"choices":[{"delta":{"content":"hi"}}]}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
    ]))
    .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let mut deltas = Vec::new();
    while let Some(delta) = futures::StreamExt::next(&mut stream).await {
        deltas.push(delta.expect("a delta"));
    }
    server.await.expect("the server finishes");
    assert_eq!(deltas[0], ModelDelta::Text(TextDelta::new("hi")));
    assert!(
        matches!(&deltas[1], ModelDelta::Finish { finish_reason, .. } if finish_reason.as_str() == "stop"),
        "{:?}",
        deltas[1]
    );
}

#[tokio::test]
async fn a_configured_header_reaches_the_wire() {
    let (base_url, server) = serve_once(sse(&[
        r#"{"choices":[{"delta":{"content":"hi"}}]}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
    ]))
    .await;
    let mut endpoint = endpoint(Map::new());
    endpoint.base_url = base_url;
    endpoint.headers = BTreeMap::from([
        ("user-agent".to_owned(), "servo/0.0.0".to_owned()),
        ("x-opencode-session".to_owned(), "ses_123".to_owned()),
    ]);
    let provider = ChatCompletions::with_key(&endpoint, "test-model", "sk-test").expect("builds");
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    while let Some(delta) = futures::StreamExt::next(&mut stream).await {
        delta.expect("a delta");
    }
    let captured = server.await.expect("the server finishes");
    assert!(
        captured.contains("x-opencode-session: ses_123"),
        "{captured}"
    );
    assert!(captured.contains("user-agent: servo/0.0.0"), "{captured}");
    // The endpoint's own headers are still exactly one each.
    assert_eq!(captured.matches("authorization:").count(), 1, "{captured}");
}

#[test]
fn a_header_the_http_layer_rejects_fails_at_startup() {
    let mut bad_name = endpoint(Map::new());
    bad_name.headers = BTreeMap::from([("no spaces".to_owned(), "v".to_owned())]);
    assert!(
        ChatCompletions::with_key(&bad_name, "test-model", "sk-test").is_err(),
        "a malformed name is a config error, not a failed request"
    );

    let mut bad_value = endpoint(Map::new());
    bad_value.headers = BTreeMap::from([("x-session".to_owned(), "a\nb".to_owned())]);
    assert!(
        ChatCompletions::with_key(&bad_value, "test-model", "sk-test").is_err(),
        "a value with a newline would split the request"
    );
}

#[tokio::test]
async fn a_delta_arrives_before_the_reply_ends() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let address: SocketAddr = listener.local_addr().expect("has an address");
    let (release, released) = tokio::sync::oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accepts");
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
            )
            .await
            .expect("writes");
        socket
            .write_all(b"data: {\"choices\":[{\"delta\":{\"content\":\"first\"}}]}\n\n")
            .await
            .expect("writes");
        socket.flush().await.expect("flushes");
        // The rest is only sent once the first delta has been handed out, so
        // a reader that waited for the whole body would hang here.
        released.await.expect("the rest is asked for");
        socket
            .write_all(b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n")
            .await
            .expect("writes");
        socket.flush().await.expect("flushes");
    });
    let provider = served(&format!("http://{address}"));
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let first = tokio::time::timeout(
        Duration::from_secs(10),
        futures::StreamExt::next(&mut stream),
    )
    .await
    .expect("the first delta arrives while the reply is still open")
    .expect("a delta")
    .expect("a delta");
    assert_eq!(first, ModelDelta::Text(TextDelta::new("first")));
    release.send(()).expect("the server is waiting");
    server.await.expect("the server finishes");
}

#[tokio::test]
async fn a_tool_call_arrives_in_pieces_and_the_usage_comes_last() {
    let (base_url, server) = serve_once(sse(&[
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"bash","arguments":""}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"{\"command\":"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"function":{"arguments":"\"ls\"}"}}]}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
            r#"{"choices":[],"usage":{"prompt_tokens":9,"completion_tokens":4}}"#,
        ]))
        .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let deltas = collect(provider, wire).await;
    assert_eq!(deltas.len(), 4, "{deltas:?}");
    assert_eq!(
        deltas[0],
        ModelDelta::ToolCall {
            index: 0,
            id: Some("call_1".into()),
            name: Some("bash".into()),
            arguments: Some(String::new()),
            opaque: None,
        }
    );
    assert_eq!(
        deltas[1],
        ModelDelta::ToolCall {
            index: 0,
            id: None,
            name: None,
            arguments: Some("{\"command\":".into()),
            opaque: None,
        }
    );
    assert_eq!(
        deltas[2],
        ModelDelta::ToolCall {
            index: 0,
            id: None,
            name: None,
            arguments: Some("\"ls\"}".into()),
            opaque: None,
        }
    );
    // One ending, with the reason from one chunk and the counts from another.
    assert!(
        matches!(&deltas[3], ModelDelta::Finish { finish_reason, usage }
                if finish_reason.as_str() == "tool_calls"
                    && usage.input_tokens == 9
                    && usage.output_tokens == 4),
        "{:?}",
        deltas[3]
    );
    server.await.expect("the server finishes");
}

/// A gateway may send each parallel call whole with no index. Both arrive
/// under position 0, so their distinct ids are what tells the calls apart.
#[tokio::test]
async fn parallel_calls_without_indices_keep_their_ids() {
    let (base_url, server) = serve_once(sse(&[
            r#"{"choices":[{"delta":{"tool_calls":[{"id":"call_a","function":{"name":"bash","arguments":"{\"command\":\"ls\"}"}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"id":"call_b","function":{"name":"bash","arguments":"{\"command\":\"pwd\"}"}}]}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
        ]))
        .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let deltas = collect(provider, wire).await;
    let calls: Vec<_> = deltas
        .iter()
        .filter(|delta| matches!(delta, ModelDelta::ToolCall { .. }))
        .collect();
    assert_eq!(calls.len(), 2, "{deltas:?}");
    assert!(matches!(
        calls[0],
        ModelDelta::ToolCall { index: 0, id: Some(id), .. } if id.as_str() == "call_a"
    ));
    assert!(matches!(
        calls[1],
        ModelDelta::ToolCall { index: 0, id: Some(id), .. } if id.as_str() == "call_b"
    ));
    server.await.expect("the server finishes");
}

#[tokio::test]
async fn a_streamed_function_call_arrives_in_pieces_and_ends_as_a_tool_call() {
    let (base_url, server) = serve_once(sse(&[
        r#"{"choices":[{"delta":{"function_call":{"name":"bash","arguments":""}}}]}"#,
        r#"{"choices":[{"delta":{"function_call":{"arguments":"{\"command\":"}}}]}"#,
        r#"{"choices":[{"delta":{"function_call":{"arguments":"\"ls\"}"}}}]}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"function_call"}]}"#,
        r#"{"choices":[],"usage":{"prompt_tokens":7,"completion_tokens":3}}"#,
    ]))
    .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let deltas = collect(provider, wire).await;
    assert_eq!(deltas.len(), 4, "{deltas:?}");
    assert_eq!(
        deltas[0],
        ModelDelta::ToolCall {
            index: 0,
            id: Some(CallId::new(LEGACY_CALL_ID)),
            name: Some("bash".into()),
            arguments: Some(String::new()),
            opaque: None,
        }
    );
    assert_eq!(
        deltas[1],
        ModelDelta::ToolCall {
            index: 0,
            id: None,
            name: None,
            arguments: Some("{\"command\":".into()),
            opaque: None,
        }
    );
    assert_eq!(
        deltas[2],
        ModelDelta::ToolCall {
            index: 0,
            id: None,
            name: None,
            arguments: Some("\"ls\"}".into()),
            opaque: None,
        }
    );
    assert!(
        matches!(&deltas[3], ModelDelta::Finish { finish_reason, usage }
                if finish_reason.as_str() == "tool_calls"
                    && usage.input_tokens == 7
                    && usage.output_tokens == 3),
        "{:?}",
        deltas[3]
    );
    server.await.expect("the server finishes");
}

/// The older shape has no id and may spell the name a piece at a time, so a
/// delta that carries the name carries all of it so far: a reply that only
/// recorded the piece it was handed would end up calling `sh`.
#[tokio::test]
async fn a_streamed_function_call_name_arrives_in_pieces() {
    let (base_url, server) = serve_once(sse(&[
        r#"{"choices":[{"delta":{"function_call":{"name":"ba"}}}]}"#,
        r#"{"choices":[{"delta":{"function_call":{"name":"sh"}}}]}"#,
        r#"{"choices":[{"delta":{"function_call":{"arguments":"{\"command\":\"ls\"}"}}}]}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"function_call"}]}"#,
    ]))
    .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let deltas = collect(provider, wire).await;
    assert_eq!(
        deltas[0],
        ModelDelta::ToolCall {
            index: 0,
            id: Some(CallId::new(LEGACY_CALL_ID)),
            name: Some("ba".into()),
            arguments: None,
            opaque: None,
        }
    );
    assert_eq!(
        deltas[1],
        ModelDelta::ToolCall {
            index: 0,
            id: Some(CallId::new(LEGACY_CALL_ID)),
            name: Some("bash".into()),
            arguments: None,
            opaque: None,
        }
    );
    server.await.expect("the server finishes");
}

#[tokio::test]
async fn a_stream_that_carries_both_shapes_runs_one_call() {
    let (base_url, server) = serve_once(sse(&[
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call_1","function":{"name":"bash","arguments":"{\"command\":\"new\"}"}}]}}]}"#,
            r#"{"choices":[{"delta":{"function_call":{"name":"bash","arguments":"{\"command\":\"old\"}"}}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
        ]))
        .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let deltas = collect(provider, wire).await;
    let calls: Vec<_> = deltas
        .iter()
        .filter(|delta| matches!(delta, ModelDelta::ToolCall { .. }))
        .collect();
    assert_eq!(calls.len(), 1, "{deltas:?}");
    assert!(matches!(
        calls[0],
        ModelDelta::ToolCall { id: Some(id), arguments: Some(arguments), .. }
            if id.as_str() == "call_1" && arguments.as_str() == r#"{"command":"new"}"#
    ));
    server.await.expect("the server finishes");
}

#[tokio::test]
async fn an_empty_function_call_chunk_is_not_a_call() {
    let (base_url, server) = serve_once(sse(&[
        r#"{"choices":[{"delta":{"function_call":{}}}]}"#,
        r#"{"choices":[{"delta":{"content":"hi"}}]}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
    ]))
    .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let deltas = collect(provider, wire).await;
    assert_eq!(
        deltas,
        vec![
            ModelDelta::Text(TextDelta::new("hi")),
            ModelDelta::Finish {
                finish_reason: FinishReason::new(FinishReason::STOP),
                usage: Usage::default(),
            },
        ]
    );
    server.await.expect("the server finishes");
}

#[tokio::test]
async fn a_stream_that_breaks_after_the_first_delta_is_not_retryable() {
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"half\"}}]}\n\n";
    // The body promises more than the socket delivers, which is how a
    // connection dropped mid-reply looks to the reader.
    let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len() + 64
        ))
        .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let first = futures::StreamExt::next(&mut stream)
        .await
        .expect("a delta")
        .expect("a delta");
    assert_eq!(first, ModelDelta::Text(TextDelta::new("half")));
    let error = futures::StreamExt::next(&mut stream)
        .await
        .expect("an error")
        .expect_err("the reply did not end");
    assert!(
        !error.is_retryable(),
        "a retry would repeat the text already applied: {error}"
    );
    assert!(format!("{error}").contains("broke off"), "{error}");
}

#[tokio::test]
async fn a_stream_that_closes_without_a_completion_signal_fails() {
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"half\"}}]}\n\n";
    let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let first = futures::StreamExt::next(&mut stream)
        .await
        .expect("a delta")
        .expect("a delta");
    assert_eq!(first, ModelDelta::Text(TextDelta::new("half")));
    let error = futures::StreamExt::next(&mut stream)
        .await
        .expect("an error")
        .expect_err("the reply never said it ended");
    assert!(!error.is_retryable(), "{error}");
    assert!(
        format!("{error}").contains("without a completion signal"),
        "text without an ending is not a reply: {error}"
    );
    assert!(
        futures::StreamExt::next(&mut stream).await.is_none(),
        "a failed reply is over"
    );
}

#[tokio::test]
async fn a_done_without_a_blank_line_after_it_ends_the_reply_once() {
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]";
    let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let deltas = collect(provider, wire).await;
    assert_eq!(deltas.len(), 2, "{deltas:?}");
    assert_eq!(deltas[0], ModelDelta::Text(TextDelta::new("hi")));
    assert!(
        matches!(&deltas[1], ModelDelta::Finish { finish_reason, .. }
                if finish_reason.as_str() == "stop"),
        "{:?}",
        deltas[1]
    );
}

#[tokio::test]
async fn a_done_without_a_finish_reason_fails_instead_of_inventing_stop() {
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\ndata: [DONE]";
    let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let first = futures::StreamExt::next(&mut stream)
        .await
        .expect("a delta")
        .expect("a delta");
    assert_eq!(first, ModelDelta::Text(TextDelta::new("hi")));
    let error = futures::StreamExt::next(&mut stream)
        .await
        .expect("an error")
        .expect_err("the reply never named its ending");
    assert!(!error.is_retryable(), "{error}");
    assert!(format!("{error}").contains("completion signal"), "{error}");
}

#[tokio::test]
async fn a_byte_order_mark_ahead_of_the_first_event_is_not_part_of_it() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let address: SocketAddr = listener.local_addr().expect("has an address");
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accepts");
        // The request is read before the reply starts: closing a socket with
        // request bytes still unread resets the connection under the reader.
        let mut request = Vec::new();
        let mut chunk = [0_u8; 4_096];
        while let read = socket.read(&mut chunk).await.expect("reads")
            && read > 0
        {
            request.extend_from_slice(&chunk[..read]);
            let text = String::from_utf8_lossy(&request);
            if let Some(head) = text.find("\r\n\r\n") {
                let length = text[..head]
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                if request.len() >= head + 4 + length {
                    break;
                }
            }
        }
        let body = "data: {\"choices\":[{\"delta\":{\"content\":\"first\"}}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n";
        let head = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            body.len() + 3
        );
        socket.write_all(head.as_bytes()).await.expect("writes");
        // A mark is three bytes, and a socket can hand over a prefix of them:
        // the reader has to wait for the rest instead of reading the prefix as
        // the first field name, which would drop the event it opens.
        socket.write_all(&[0xEF, 0xBB]).await.expect("writes");
        socket.flush().await.expect("flushes");
        tokio::time::sleep(Duration::from_millis(50)).await;
        socket.write_all(b"\xBF").await.expect("writes");
        socket.write_all(body.as_bytes()).await.expect("writes");
        socket.flush().await.expect("flushes");
    });
    let mut provider = served(&format!("http://{address}"));
    provider.0.timeouts = Timeouts {
        request: Duration::from_millis(30),
        first_byte: Duration::from_secs(1),
        stream_idle: Duration::from_millis(200),
    };
    let wire = provider.encode(&request()).expect("encodes");
    let deltas = collect(provider, wire).await;
    assert_eq!(
        deltas[0],
        ModelDelta::Text(TextDelta::new("first")),
        "the event behind the mark was read: {deltas:?}"
    );
    assert!(
        matches!(&deltas[1], ModelDelta::Finish { finish_reason, .. }
                if finish_reason.as_str() == "stop"),
        "{:?}",
        deltas[1]
    );
    server.await.expect("the server finishes");
}

#[tokio::test]
async fn several_events_in_one_read_are_all_read() {
    // Each event is under the limit and together they are over it, which is
    // what a healthy stream looks like when the transport coalesces reads.
    let text = "x".repeat(MAX_EVENT_BYTES / 3);
    let mut body = String::new();
    for _ in 0..3 {
        body.push_str(&format!(
            "data: {}\n\n",
            json!({ "choices": [{ "delta": { "content": text } }] })
        ));
    }
    body.push_str("data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n");
    body.push_str("data: [DONE]\n\n");
    let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let deltas = collect(provider, wire).await;
    assert_eq!(deltas.len(), 4, "{} deltas", deltas.len());
    assert!(
        matches!(&deltas[3], ModelDelta::Finish { .. }),
        "{:?}",
        deltas[3]
    );
}

#[tokio::test]
async fn one_event_over_the_limit_fails_the_reply() {
    let oversized = "x".repeat(MAX_EVENT_BYTES);
    let body = format!(
        "data: {}\n\n",
        json!({ "choices": [{ "delta": { "content": oversized } }] })
    );
    let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let error = futures::StreamExt::next(&mut stream)
        .await
        .expect("an error")
        .expect_err("the event is over the limit");
    assert!(matches!(error, Error::Stream(_)), "{error}");
    assert!(
        format!("{error}").contains(&MAX_EVENT_BYTES.to_string()),
        "{error}"
    );
}

#[tokio::test]
async fn only_the_first_of_several_answers_is_decoded() {
    let (base_url, _server) = serve_once(sse(&[
        r#"{"choices":[{"index":0,"delta":{"content":"a"}},{"index":1,"delta":{"content":"b"}}]}"#,
        r#"{"choices":[{"index":1,"delta":{"content":"B"}}]}"#,
        r#"{"choices":[{"index":1,"delta":{},"finish_reason":"stop"}]}"#,
        r#"{"choices":[{"index":0,"delta":{},"finish_reason":"length"}]}"#,
    ]))
    .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let deltas = collect(provider, wire).await;
    assert_eq!(deltas.len(), 2, "{deltas:?}");
    assert_eq!(deltas[0], ModelDelta::Text(TextDelta::new("a")));
    assert!(
        matches!(&deltas[1], ModelDelta::Finish { finish_reason, .. }
                if finish_reason.as_str() == "length"),
        "the answer that was read is the one that ends it: {:?}",
        deltas[1]
    );
}

/// A reply that says something and then stops without saying it is done fails
/// as a reply that could not finish, not as one the wrapper may retry: the text
/// is already queued for the screen, so a second attempt would show it twice.
#[tokio::test]
async fn a_reply_that_breaks_after_text_is_not_retryable() {
    let body = "data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n";
    let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let first = futures::StreamExt::next(&mut stream)
        .await
        .expect("a delta")
        .expect("the text is read");
    assert_eq!(first, ModelDelta::Text(TextDelta::new("hi")));
    let error = futures::StreamExt::next(&mut stream)
        .await
        .expect("an error")
        .expect_err("the reply never said it was done");
    assert!(!error.is_retryable(), "a retry would repeat `hi`: {error}");
    assert!(!matches!(error, Error::Stream(_)), "{error}");
    assert!(
        format!("{error}").contains("the reply broke off"),
        "{error}"
    );
    assert!(
        futures::StreamExt::next(&mut stream).await.is_none(),
        "the stream is over after one failure"
    );
}

#[tokio::test]
async fn a_chunk_that_is_not_json_fails_the_reply() {
    let (base_url, _server) = serve_once(sse(&["not json"])).await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let error = futures::StreamExt::next(&mut stream)
        .await
        .expect("an error")
        .expect_err("the chunk does not decode");
    assert!(matches!(error, Error::Decode(_)), "{error}");
}

#[tokio::test]
async fn a_whole_reply_is_read_when_the_stream_is_turned_off() {
    let (base_url, server) = serve_once(post(
        r#"{"choices":[{"message":{"content":"hi","tool_calls":[]},"finish_reason":"stop"}]}"#,
    ))
    .await;
    let provider = served(&base_url);
    let mut request = request();
    request.params.insert("stream".to_owned(), json!(false));
    let wire = provider.encode(&request).expect("encodes");
    let deltas = collect(provider, wire).await;
    assert_eq!(deltas[0], ModelDelta::Text(TextDelta::new("hi")));
    let captured = server.await.expect("the server finishes");
    assert!(captured.contains("accept: application/json"), "{captured}");
}

#[test]
fn an_event_ends_at_a_blank_line_in_either_ending() {
    assert_eq!(event_end(b"data: 1\n\n"), Some(9));
    assert_eq!(event_end(b"data: 1\r\n\r\n"), Some(11));
    assert_eq!(
        event_end(b"data: 1\n"),
        None,
        "a single newline is not the end"
    );
    // Two events in one read are found one at a time.
    assert_eq!(event_end(b"data: 1\n\ndata: 2\n\n"), Some(9));
}

#[test]
fn an_event_payload_is_the_data_lines_joined() {
    assert_eq!(
        data_of(b"event: x\ndata: {\"a\":1}\n\n").as_deref(),
        Some("{\"a\":1}")
    );
    assert_eq!(
        data_of(b"data: one\ndata: two\n\n").as_deref(),
        Some("one\ntwo")
    );
    assert_eq!(
        data_of(b": keep-alive\n\n"),
        None,
        "a comment carries nothing"
    );
}

async fn collect(provider: ChatCompletions, wire: WireRequest) -> Vec<ModelDelta> {
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let mut deltas = Vec::new();
    while let Some(delta) = futures::StreamExt::next(&mut stream).await {
        deltas.push(delta.expect("a delta"));
    }
    deltas
}

#[tokio::test]
async fn a_rate_limit_becomes_a_retryable_status_error_with_its_hint() {
    let (base_url, server) = serve_once(
            "HTTP/1.1 429 Too Many Requests\r\nretry-after: 2\r\ncontent-length: 10\r\nconnection: close\r\n\r\nslow down!".to_owned(),
        )
        .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);
    assert!(
        matches!(error, Error::Status { status: 429, .. }),
        "{error:?}"
    );
    assert!(error.is_retryable());
    assert_eq!(error.retry_after(), Some(Duration::from_secs(2)));
    assert!(error.to_string().contains("slow down!"), "{error}");
    server.await.expect("the server finishes");
}

#[tokio::test]
async fn a_status_failure_names_the_url_it_earned() {
    let (base_url, server) = serve_once(
        "HTTP/1.1 404 Not Found\r\ncontent-length: 9\r\nconnection: close\r\n\r\nNot Found"
            .to_owned(),
    )
    .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);
    // The status alone does not say which URL was asked for, and a 404 is
    // almost always the URL.
    let shown = error.to_string();
    assert!(shown.starts_with("HTTP 404: "), "{shown}");
    assert!(shown.contains("/chat/completions"), "{shown}");
    assert!(shown.contains("Not Found"), "{shown}");
    assert!(
        shown.contains(&format!("{base_url}/chat/completions")),
        "{shown}"
    );
    server.await.expect("the server finishes");
}

#[tokio::test]
async fn a_status_failure_does_not_echo_the_key_back() {
    let body = r#"{"error":{"message":"invalid api key sk-test"}}"#;
    let (base_url, server) = serve_once(format!(
            "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);
    let shown = format!("{error}");
    assert_eq!(error.status(), Some(401));
    assert!(!shown.contains("sk-test"), "{shown}");
    assert!(shown.contains("[redacted]"), "{shown}");
    assert!(
        shown.contains(&format!("{base_url}/chat/completions")),
        "{shown}"
    );
    server.await.expect("the server finishes");
}

/// The link in an endpoint's refusal is where the person goes to fix it. The
/// path can name their account, so only the host is kept.
#[tokio::test]
async fn a_status_failure_says_which_site_the_endpoint_linked_to() {
    let body = r#"{"error":{"message":"limit reached, see https://help.test/wrk_01/billing"}}"#;
    let (base_url, server) = serve_once(format!(
            "HTTP/1.1 429 Too Many Requests\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);
    let shown = format!("{error}");
    assert!(
        shown.ends_with("limit reached, see https://help.test"),
        "{shown}"
    );
    server.await.expect("the server finishes");
}

#[tokio::test]
async fn a_transport_failure_names_the_url_it_tried() {
    let provider = served("http://127.0.0.1:1/v1");
    let wire = provider.encode(&request()).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);
    let shown = format!("{error}");
    assert!(shown.contains("127.0.0.1:1/v1/chat/completions"), "{shown}");
}

fn credentialed_endpoint(base_url: String) -> Endpoint {
    Endpoint {
        api: DEFAULT_API.to_owned(),
        base_url,
        key: KeySource::Env("SERVO_TEST_KEY".to_owned()),
        extra_body: Map::from_iter([(
            "credentials".to_owned(),
            json!({"token": "nested-body-secret-123"}),
        )]),
        headers: BTreeMap::from([(
            "x-api-key".to_owned(),
            "configured-header-secret-123".to_owned(),
        )]),
    }
}

fn credential_echo() -> &'static str {
    "endpoint-url-password endpoint-query-secret-123 endpoint-fragment-secret-123 \
         sk-endpoint-api-key configured-header-secret-123 nested-body-secret-123"
}

fn assert_scrubbed(shown: &str) {
    for secret in [
        "endpoint-url-password",
        "endpoint-query-secret-123",
        "endpoint-fragment-secret-123",
        "sk-endpoint-api-key",
        "configured-header-secret-123",
        "nested-body-secret-123",
    ] {
        assert!(!shown.contains(secret), "{secret} leaked: {shown}");
    }
}

#[tokio::test]
async fn a_credentialed_endpoint_does_not_echo_credentials_in_a_status_error() {
    let body = format!(r#"{{"error":{{"message":"{}"}}}}"#, credential_echo());
    let response = format!(
        "HTTP/1.1 401 Unauthorized\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let (address, server) = serve_once(response).await;
    let base_url = format!(
        "http://endpoint-user:endpoint-url-password@{}/v1?api-key=endpoint-query-secret-123#endpoint-fragment-secret-123",
        address.strip_prefix("http://").expect("http address")
    );
    let provider = ChatCompletions::with_key(
        &credentialed_endpoint(base_url),
        "test-model",
        "sk-endpoint-api-key",
    )
    .expect("the client builds");
    let wire = provider.encode(&request()).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);
    let shown = format!("{error}");
    assert_eq!(error.status(), Some(401));
    assert_scrubbed(&shown);
    assert!(shown.contains("http://[redacted]@127.0.0.1:"), "{shown}");
    assert!(shown.contains("/v1/chat/completions?[redacted]"), "{shown}");
    server.await.expect("the server finishes");
}

#[tokio::test]
async fn a_credentialed_endpoint_does_not_leak_through_transport_errors() {
    // A fixed port nothing serves. One that was bound and freed can go to another
    // test before the request is sent.
    let address = "127.0.0.1:1";
    let base_url = format!(
        "http://endpoint-user:endpoint-url-password@{address}/v1?api-key=endpoint-query-secret-123#endpoint-fragment-secret-123"
    );
    let provider = ChatCompletions::with_key(
        &credentialed_endpoint(base_url),
        "test-model",
        "sk-endpoint-api-key",
    )
    .expect("the client builds");
    let wire = provider.encode(&request()).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);
    assert!(matches!(error, Error::Connect(_)), "{error:?}");
    assert_scrubbed(&error.to_string());
}

#[tokio::test]
async fn a_credentialed_endpoint_does_not_leak_through_decode_errors() {
    // A type this build does not know keeps the failure a decode error.
    let body = format!(
        r#"{{"error":{{"type":"gateway_error","message":"{}"}}}}"#,
        credential_echo()
    );
    let (address, server) = serve_once(post(&body)).await;
    let base_url = format!(
        "http://endpoint-user:endpoint-url-password@{}/v1?api-key=endpoint-query-secret-123#endpoint-fragment-secret-123",
        address.strip_prefix("http://").expect("http address")
    );
    let provider = ChatCompletions::with_key(
        &credentialed_endpoint(base_url),
        "test-model",
        "sk-endpoint-api-key",
    )
    .expect("the client builds");
    let mut request = request();
    request.params.insert("stream".to_owned(), json!(false));
    let wire = provider.encode(&request).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);
    assert!(matches!(error, Error::Decode(_)), "{error:?}");
    assert_scrubbed(&error.to_string());
    server.await.expect("the server finishes");
}

#[tokio::test]
async fn a_credentialed_endpoint_does_not_leak_through_stream_errors() {
    let event = format!(r#"{{"error":{{"message":"{}"}}}}"#, credential_echo());
    let (address, server) = serve_once(sse(&[&event])).await;
    let base_url = format!(
        "http://endpoint-user:endpoint-url-password@{}/v1?api-key=endpoint-query-secret-123#endpoint-fragment-secret-123",
        address.strip_prefix("http://").expect("http address")
    );
    let provider = ChatCompletions::with_key(
        &credentialed_endpoint(base_url),
        "test-model",
        "sk-endpoint-api-key",
    )
    .expect("the client builds");
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let error = futures::StreamExt::next(&mut stream)
        .await
        .expect("an error")
        .expect_err("the endpoint reported an error");
    assert_scrubbed(&error.to_string());
    server.await.expect("the server finishes");
}

fn test_secrets() -> servo_agent_plugin_sdk::EndpointSecrets {
    servo_agent_plugin_sdk::EndpointSecrets::derive(None, Some("sk-test"), [], &Map::new())
}

fn envelope(body: &str) -> Option<(Option<String>, Option<String>, Option<String>)> {
    api_error_of(body, &test_secrets()).map(|error| (error.kind, error.code, error.param))
}

fn strings(
    kind: Option<&str>,
    code: Option<&str>,
    param: Option<&str>,
) -> Option<(Option<String>, Option<String>, Option<String>)> {
    Some((
        kind.map(str::to_owned),
        code.map(str::to_owned),
        param.map(str::to_owned),
    ))
}

#[test]
fn an_error_envelope_gives_its_type_code_and_param() {
    assert_eq!(
        envelope(
            r#"{"error":{"message":"too long","type":"invalid_request_error","code":"context_length_exceeded","param":"messages"}}"#
        ),
        strings(
            Some("invalid_request_error"),
            Some("context_length_exceeded"),
            Some("messages")
        )
    );
}

#[test]
fn a_numeric_code_is_kept_as_its_digits() {
    assert_eq!(
        envelope(r#"{"error":{"code":429,"type":"x"}}"#),
        strings(Some("x"), Some("429"), None)
    );
}

#[test]
fn a_field_the_envelope_leaves_out_is_none() {
    assert_eq!(
        envelope(r#"{"error":{"type":"server_error"}}"#),
        strings(Some("server_error"), None, None)
    );
    assert_eq!(
        envelope(r#"{"error":{"code":null,"param":"","type":7}}"#),
        None,
        "null, empty, and mistyped fields say nothing"
    );
    assert_eq!(
        envelope(r#"{"error":{"message":"only words"}}"#),
        None,
        "an envelope with no field to read is no envelope"
    );
}

/// A body that is not the envelope is still the endpoint's answer: it is the
/// message's job, and no part of it is guessed at.
#[test]
fn a_body_that_is_not_the_envelope_gives_nothing() {
    for body in [
        "",
        "   ",
        "not json",
        "<html><body>502 Bad Gateway</body></html>",
        "[]",
        "null",
        r#"{"error":"flat words"}"#,
        r#"{"error":["a"]}"#,
        r#"{"message":"no envelope"}"#,
        r#"{"error":{"code":"x""#,
    ] {
        assert_eq!(envelope(body), None, "{body:?}");
    }
}

/// The text of a message is never read for an over-limit or a quota: only the
/// structured fields say so.
#[test]
fn words_in_a_message_do_not_become_a_code() {
    assert_eq!(
        envelope(r#"{"error":{"message":"maximum context length exceeded: insufficient_quota"}}"#),
        None
    );
}

/// One request per connection until the test ends, counted, for a retry that
/// must be seen stopping or not.
async fn serve_counted(response: String) -> (String, std::sync::Arc<std::sync::atomic::AtomicU32>) {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let address: SocketAddr = listener.local_addr().expect("has an address");
    let seen = Arc::new(AtomicU32::new(0));
    let counter = Arc::clone(&seen);
    tokio::spawn(async move {
        loop {
            let Ok((mut socket, _)) = listener.accept().await else {
                return;
            };
            let mut request = Vec::new();
            let mut chunk = [0_u8; 4_096];
            loop {
                let Ok(read) = socket.read(&mut chunk).await else {
                    break;
                };
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..read]);
                if String::from_utf8_lossy(&request).contains("\r\n\r\n") {
                    break;
                }
            }
            counter.fetch_add(1, Ordering::SeqCst);
            let _ = socket.write_all(response.as_bytes()).await;
            let _ = socket.flush().await;
        }
    });
    (format!("http://{address}"), seen)
}

fn failing(status: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

#[tokio::test]
async fn a_status_failure_carries_what_the_error_envelope_said() {
    let body = r#"{"error":{"message":"You exceeded your current quota","type":"insufficient_quota","code":"insufficient_quota","param":null}}"#;
    let (base_url, server) = serve_once(failing("429 Too Many Requests", body)).await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);

    let Error::Status {
        status,
        message,
        api_error,
        ..
    } = &error
    else {
        panic!("a status error: {error:?}");
    };
    assert_eq!(*status, 429);
    let api_error = api_error.as_deref().expect("the envelope was read");
    assert_eq!(api_error.kind.as_deref(), Some("insufficient_quota"));
    assert_eq!(api_error.code.as_deref(), Some("insufficient_quota"));
    assert_eq!(api_error.param, None);
    // The words are the url, then what the envelope's message said.
    assert_eq!(
        *message,
        format!("{base_url}/chat/completions: You exceeded your current quota")
    );
    assert!(error.is_quota());
    assert!(!error.is_retryable());
    server.await.expect("the server finishes");
}

/// OpenRouter numbers the error and names no quota, in the body of a failed response or
/// inside a stream.
#[tokio::test]
async fn a_402_means_there_is_no_credit_whatever_its_body_says() {
    use futures::StreamExt as _;

    let body = r#"{"error":{"code":402,"message":"Insufficient credits"}}"#;
    let streamed = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\ndata: {body}\n\n"
    );
    for response in [failing("402 Payment Required", body), streamed] {
        let (base_url, server) = serve_once(response).await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let sent = provider.send(wire, CancellationToken::new()).await;
        let error = match sent {
            Err(error) => error,
            Ok(mut stream) => stream
                .next()
                .await
                .expect("an event")
                .expect_err("an error"),
        };
        assert!(error.is_quota(), "{error:?}");
        assert!(!error.is_retryable(), "{error:?}");
        server.await.expect("the server finishes");
    }
}

/// Redacting the body as text can break its JSON: `"token":null` loses its
/// quotes-free value to the placeholder. The envelope is read first, so a
/// permanent 429 is still known as one.
#[tokio::test]
async fn an_envelope_that_redaction_would_break_is_still_read() {
    let body = r#"{"error":{"message":"quota","code":"insufficient_quota"},"token":null}"#;
    let (base_url, server) = serve_once(failing("429 Too Many Requests", body)).await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);

    assert!(error.is_quota(), "{error:?}");
    assert!(!error.is_retryable(), "{error:?}");
    let message = error.to_string();
    assert!(message.ends_with(": quota"), "{message}");
    server.await.expect("the server finishes");
}

/// Each field is redacted on its own, after the control characters that
/// could hide the key from the match are gone.
#[tokio::test]
async fn no_field_of_the_error_envelope_carries_the_key() {
    let body = serde_json::json!({"error": {
        "type": "sk-test",
        "code": "Bearer sk-test",
        "param": "sk-te\u{7}st and api_key=hunter2hunter2",
    }})
    .to_string();
    let (base_url, server) = serve_once(failing("401 Unauthorized", &body)).await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);

    let Error::Status {
        api_error: Some(api_error),
        ..
    } = &error
    else {
        panic!("a status error with its envelope: {error:?}");
    };
    assert_eq!(api_error.kind.as_deref(), Some("[redacted]"));
    assert_eq!(api_error.code.as_deref(), Some("Bearer [redacted]"));
    assert_eq!(
        api_error.param.as_deref(),
        Some("[redacted] and api_key=[redacted]")
    );
    server.await.expect("the server finishes");
}

#[tokio::test]
async fn a_body_that_is_not_json_leaves_the_message_as_it_was_and_only_a_kind() {
    let (base_url, server) =
        serve_once(failing("502 Bad Gateway", "<html>bad gateway</html>")).await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);

    let Error::Status { message, .. } = &error else {
        panic!("a status error: {error:?}");
    };
    let said = (error.error_type(), error.code(), error.param());
    assert_eq!(said, (None, None, None));
    assert_eq!(crate::retry::error_kind(&error).as_str(), "server");
    assert_eq!(
        *message,
        format!("{base_url}/chat/completions: <html>bad gateway</html>")
    );
    assert!(error.is_retryable());
    server.await.expect("the server finishes");
}

#[tokio::test]
async fn a_key_echoed_into_the_code_is_redacted_before_it_is_read() {
    let body =
        r#"{"error":{"message":"bad key","type":"sk-test","code":"sk-test","param":"sk-test"}}"#;
    let (base_url, server) = serve_once(failing("401 Unauthorized", body)).await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);

    let Error::Status { api_error, .. } = &error else {
        panic!("a status error: {error:?}");
    };
    let api_error = api_error.as_deref().expect("the envelope was read");
    for field in [&api_error.kind, &api_error.code, &api_error.param] {
        let field = field.as_deref().expect("a field");
        assert!(!field.contains("sk-test"), "{api_error:?}");
        assert!(field.contains("[redacted]"), "{api_error:?}");
    }
    assert!(!format!("{error}").contains("sk-test"));
    server.await.expect("the server finishes");
}

/// A permanent 429 must not spend the attempts a transient one gets, and the
/// failure the turn ends with is the endpoint's own words, logged as `quota`.
#[tokio::test]
async fn an_exhausted_quota_stops_the_real_retry_wrapper_after_one_request() {
    use crate::retry::{RetryPolicy, attempt_with_retry, error_kind};
    use std::sync::atomic::Ordering;

    let body =
        r#"{"error":{"message":"You exceeded your current quota","code":"insufficient_quota"}}"#;
    let (base_url, seen) = serve_counted(failing("429 Too Many Requests", body)).await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");

    let outcome = attempt_with_retry(
        &RetryPolicy::immediate(),
        &CancellationToken::new(),
        || {
            let (provider, wire) = (&provider, wire.clone());
            async move {
                provider
                    .send(wire, CancellationToken::new())
                    .await
                    .map(|_| ())
            }
        },
        |_| {},
    )
    .await;

    let error = outcome.expect_err("the account has no quota left");
    assert_eq!(seen.load(Ordering::SeqCst), 1, "no second request was made");
    assert_eq!(error_kind(&error).as_str(), "quota");
    assert!(
        error
            .to_string()
            .contains("You exceeded your current quota"),
        "{error}"
    );
}

#[tokio::test]
async fn a_plain_rate_limit_still_spends_every_attempt() {
    use crate::retry::{RetryPolicy, attempt_with_retry, error_kind};
    use std::sync::atomic::Ordering;

    let body = r#"{"error":{"message":"slow down","code":"rate_limit_exceeded"}}"#;
    let (base_url, seen) = serve_counted(failing("429 Too Many Requests", body)).await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let policy = RetryPolicy {
        max_attempts: 3,
        ..RetryPolicy::immediate()
    };

    let outcome = attempt_with_retry(
        &policy,
        &CancellationToken::new(),
        || {
            let (provider, wire) = (&provider, wire.clone());
            async move {
                provider
                    .send(wire, CancellationToken::new())
                    .await
                    .map(|_| ())
            }
        },
        |_| {},
    )
    .await;

    let error = outcome.expect_err("every attempt was refused");
    assert_eq!(seen.load(Ordering::SeqCst), 3);
    assert_eq!(error_kind(&error).as_str(), "rate_limit");
}
#[tokio::test]
async fn a_streamed_endpoint_error_does_not_echo_the_key_back() {
    let (base_url, server) =
        serve_once(sse(&[r#"{"error":{"message":"invalid api key sk-test"}}"#])).await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let error = futures::StreamExt::next(&mut stream)
        .await
        .expect("an error")
        .expect_err("the endpoint reported an error");
    let shown = format!("{error}");
    assert!(!shown.contains("sk-test"), "{shown}");
    assert!(shown.contains("[redacted]"), "{shown}");
    server.await.expect("the server finishes");
}

#[tokio::test]
async fn a_whole_reply_error_body_does_not_echo_the_key_back() {
    let (base_url, server) =
        serve_once(post(r#"{"error":{"message":"invalid api key sk-test"}}"#)).await;
    let provider = served(&base_url);
    let mut request = request();
    request.params.insert("stream".to_owned(), json!(false));
    let wire = provider.encode(&request).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);
    let shown = format!("{error}");
    assert!(matches!(error, Error::Stream(_)), "{shown}");
    assert!(!shown.contains("sk-test"), "{shown}");
    assert!(shown.contains("[redacted]"), "{shown}");
    server.await.expect("the server finishes");
}

#[tokio::test]
async fn a_quota_status_error_keeps_the_envelope_and_is_permanent() {
    let (base_url, server) = serve_once(post(
            r#"{"error":{"type":"insufficient_quota","code":"insufficient_quota","message":"quota spent","param":"model"}}"#,
        ))
        .await;
    let provider = served(&base_url);
    let mut request = request();
    request.params.insert("stream".to_owned(), json!(false));
    let wire = provider.encode(&request).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);
    assert!(
        matches!(error, Error::Status { status: 429, .. }),
        "{error:?}"
    );
    assert_eq!(error.error_type(), Some("insufficient_quota"));
    assert_eq!(error.code(), Some("insufficient_quota"));
    assert_eq!(error.param(), Some("model"));
    assert!(!error.is_retryable());
    server.await.expect("the server finishes");
}

#[tokio::test]
async fn a_context_length_error_is_typed_and_carries_its_code() {
    let (base_url, server) = serve_once(sse(&[
            r#"{"error":{"type":"invalid_request_error","code":"context_length_exceeded","message":"too many tokens","param":"messages"}}"#,
        ]))
        .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let error = futures::StreamExt::next(&mut stream)
        .await
        .expect("an error")
        .expect_err("the endpoint reported context overflow");
    assert!(
        matches!(error, Error::Status { status: 400, .. }),
        "{error:?}"
    );
    assert!(error.is_context_length());
    assert_eq!(error.code(), Some("context_length_exceeded"));
    assert_eq!(error.param(), Some("messages"));
    assert!(!error.is_retryable());
    server.await.expect("the server finishes");
}

#[tokio::test]
async fn a_server_error_chunk_is_a_typed_retryable_status() {
    let (base_url, server) = serve_once(sse(&[
        r#"{"error":{"type":"server_error","code":500,"message":"upstream failed"}}"#,
    ]))
    .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let error = futures::StreamExt::next(&mut stream)
        .await
        .expect("an error")
        .expect_err("the endpoint reported an error");
    assert!(
        matches!(error, Error::Status { status: 500, .. }),
        "{error:?}"
    );
    assert_eq!(error.code(), Some("500"));
    assert!(error.is_retryable());
    server.await.expect("the server finishes");
}

/// The error an in-band `error` object is reported as, streamed or whole.
async fn in_band(error: &str) -> (Error, Error) {
    let body = format!(r#"{{"error":{error}}}"#);
    let (base_url, _server) = serve_once(sse(&[body.as_str()])).await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let streamed = futures::StreamExt::next(&mut stream)
        .await
        .expect("an error")
        .expect_err("the endpoint reported an error");
    let whole = decode_body(body.as_bytes()).expect_err("the endpoint reported an error");
    (streamed, whole)
}

/// A gateway often says only what went wrong. With nothing to say it will not
/// pass, the request is tried again, within the retry limit.
#[tokio::test]
async fn an_in_band_error_with_only_a_message_is_retryable() {
    let (streamed, whole) = in_band(r#"{"message":"upstream overloaded"}"#).await;
    for error in [streamed, whole] {
        assert!(
            matches!(&error, Error::Stream(text) if text.contains("upstream overloaded")),
            "{error:?}"
        );
        assert!(error.is_retryable());
    }
}

#[tokio::test]
async fn an_in_band_numeric_code_is_its_http_status() {
    for (error, status, retryable) in [
        (r#"{"code":502,"message":"bad gateway"}"#, 502, true),
        (r#"{"code":429,"message":"slow down"}"#, 429, true),
        (r#"{"code":"503"}"#, 503, true),
        (r#"{"type":"upstream_error","code":502}"#, 502, true),
        (r#"{"code":400,"message":"bad request"}"#, 400, false),
    ] {
        let (streamed, whole) = in_band(error).await;
        for found in [streamed, whole] {
            assert!(
                matches!(found, Error::Status { status: got, .. } if got == status),
                "{error}: {found:?}"
            );
            assert_eq!(found.is_retryable(), retryable, "{error}");
        }
    }
}

#[tokio::test]
async fn an_error_is_logged_as_the_kind_the_endpoint_said_it_is() {
    for (status, error, kind) in [
        (
            "429 Too Many Requests",
            r#"{"code":"rate_limit_exceeded"}"#,
            "rate_limit",
        ),
        (
            "429 Too Many Requests",
            r#"{"type":"insufficient_quota"}"#,
            "quota",
        ),
        (
            "400 Bad Request",
            r#"{"code":"context_length_exceeded"}"#,
            "context_length",
        ),
        // The words decide where a gateway answers with a status of its own.
        (
            "500 Internal Server Error",
            r#"{"type":"overloaded_error"}"#,
            "overloaded",
        ),
        (
            "400 Bad Request",
            r#"{"type":"authentication_error"}"#,
            "invalid_key",
        ),
        ("502 Bad Gateway", r#"{"code":502}"#, "server"),
        (
            "400 Bad Request",
            r#"{"type":"invalid_request_error"}"#,
            "invalid_request",
        ),
    ] {
        let (base_url, _server) =
            serve_once(failing(status, &format!(r#"{{"error":{error}}}"#))).await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        let refused = expect_error(provider.send(wire, CancellationToken::new()).await);
        let (streamed, _) = in_band(error).await;
        for found in [refused, streamed] {
            assert_eq!(crate::retry::error_kind(&found).as_str(), kind, "{error}");
        }
    }
}

/// An endpoint that answers `200` with an error in a body that is not streamed.
#[tokio::test]
async fn an_error_in_a_whole_reply_is_logged_as_its_kind() {
    let body = r#"{"error":{"type":"overloaded_error","message":"busy"}}"#;
    let (base_url, _server) = serve_once(failing("200 OK", body)).await;
    let provider = served(&base_url);
    let mut request = request();
    request
        .params
        .insert("stream".to_owned(), Value::Bool(false));
    let wire = provider.encode(&request).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);
    assert_eq!(crate::retry::error_kind(&error).as_str(), "overloaded");
}

/// A type or code that is named and not one this build knows, and a number that
/// is no error status, are still not retried blindly.
#[tokio::test]
async fn an_unrecognised_in_band_error_is_still_not_retried() {
    for error in [
        r#"{"type":"content_policy","message":"no"}"#,
        r#"{"code":"invalid_api_key","message":"no"}"#,
        r#"{"code":1311,"message":"no"}"#,
        r#"{"code":200,"message":"no"}"#,
    ] {
        let (streamed, whole) = in_band(error).await;
        for found in [streamed, whole] {
            assert!(matches!(found, Error::Decode(_)), "{error}: {found:?}");
            assert!(!found.is_retryable(), "{error}");
        }
    }
}

#[test]
fn a_whole_reply_call_id_is_optional() {
    let deltas = decode_body(
            br#"{"choices":[{"message":{"tool_calls":[{"function":{"name":"bash","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}"#,
        )
        .expect("decodes");
    assert!(matches!(
        &deltas[0],
        ModelDelta::ToolCall { id: None, name: Some(name), .. } if name == "bash"
    ));
}

fn short_timeouts() -> Timeouts {
    Timeouts {
        request: Duration::from_millis(120),
        first_byte: Duration::from_millis(80),
        stream_idle: Duration::from_millis(80),
    }
}

async fn hanging_response(
    response_head: String,
    first_chunk: Option<Vec<u8>>,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let address = listener.local_addr().expect("has an address");
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accepts");
        let mut request = Vec::new();
        let mut chunk = [0_u8; 4_096];
        loop {
            let read = socket.read(&mut chunk).await.expect("reads");
            if read == 0 {
                break;
            }
            request.extend_from_slice(&chunk[..read]);
            if String::from_utf8_lossy(&request).contains("\r\n\r\n") {
                break;
            }
        }
        socket
            .write_all(response_head.as_bytes())
            .await
            .expect("writes headers");
        if let Some(chunk) = first_chunk {
            socket.write_all(&chunk).await.expect("writes chunk");
            socket.flush().await.expect("flushes");
        }
        tokio::time::sleep(Duration::from_secs(10)).await;
        drop(socket);
    });
    (format!("http://{address}"), server)
}

#[tokio::test]
async fn a_silent_endpoint_times_out_waiting_for_headers() {
    let (base_url, server) = hanging_response(String::new(), None).await;
    let mut provider = served(&base_url);
    provider.0.timeouts = short_timeouts();
    let wire = provider.encode(&request()).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);
    assert!(matches!(error, Error::Timeout(_)), "{error:?}");
    assert!(error.is_retryable());
    server.abort();
}

/// An endpoint sends nothing, headers included, until a whole reply is written.
#[tokio::test]
async fn a_whole_reply_may_keep_its_headers_waiting_for_as_long_as_it_may_take() {
    let (base_url, server) = hanging_response(String::new(), None).await;
    let mut provider = served(&base_url);
    provider.0.timeouts = short_timeouts();
    let mut request = request();
    request.params.insert("stream".to_owned(), json!(false));
    let wire = provider.encode(&request).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);
    assert!(matches!(error, Error::Timeout(_)), "{error:?}");
    assert!(format!("{error}").contains("within 120ms"), "{error}");
    server.abort();
}

#[tokio::test]
async fn a_stream_that_goes_idle_between_chunks_times_out_retryably() {
    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
    let event = b"data: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\n".to_vec();
    let (base_url, server) = hanging_response(head.to_owned(), Some(event)).await;
    let mut provider = served(&base_url);
    provider.0.timeouts = short_timeouts();
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    assert_eq!(
        futures::StreamExt::next(&mut stream)
            .await
            .expect("a delta")
            .expect("a delta"),
        ModelDelta::Text(TextDelta::new("hi"))
    );
    let error = futures::StreamExt::next(&mut stream)
        .await
        .expect("an error")
        .expect_err("the stream went idle");
    assert!(matches!(error, Error::Other(_)), "{error:?}");
    assert!(!error.is_retryable());
    assert!(format!("{error}").contains("idle for 80ms"), "{error}");
    server.abort();
}

#[tokio::test]
async fn a_stream_that_goes_idle_before_its_first_delta_times_out_retryably() {
    let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";
    let (base_url, server) = hanging_response(head.to_owned(), None).await;
    let mut provider = served(&base_url);
    provider.0.timeouts = short_timeouts();
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let error = futures::StreamExt::next(&mut stream)
        .await
        .expect("an error")
        .expect_err("the stream went idle");
    assert!(matches!(error, Error::Timeout(_)), "{error:?}");
    assert!(error.is_retryable());
    server.abort();
}

#[tokio::test]
async fn a_whole_reply_times_out_after_headers_with_no_body() {
    let head = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 10\r\nconnection: close\r\n\r\n";
    let (base_url, server) = hanging_response(head.to_owned(), None).await;
    let mut provider = served(&base_url);
    provider.0.timeouts = short_timeouts();
    let mut request = request();
    request.params.insert("stream".to_owned(), json!(false));
    let wire = provider.encode(&request).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);
    assert!(matches!(error, Error::Timeout(_)), "{error:?}");
    server.abort();
}

#[tokio::test]
async fn a_stream_that_keeps_sending_chunks_is_not_cut_by_a_total_deadline() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let address = listener.local_addr().expect("has an address");
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accepts");
        let mut request = Vec::new();
        let mut chunk = [0_u8; 4_096];
        while !String::from_utf8_lossy(&request).contains("\r\n\r\n") {
            let read = socket.read(&mut chunk).await.expect("reads");
            if read == 0 {
                return;
            }
            request.extend_from_slice(&chunk[..read]);
        }
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
            )
            .await
            .expect("headers");
        for _ in 0..10 {
            tokio::time::sleep(Duration::from_millis(25)).await;
            socket
                .write_all(b"data: {\"choices\":[{\"delta\":{\"content\":\"x\"}}]}\n\n")
                .await
                .expect("chunk");
            socket.flush().await.expect("flush");
        }
        socket
            .write_all(b"data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n")
            .await
            .expect("finish");
        socket.flush().await.expect("flush");
        drop(socket);
    });
    let provider = served(&format!("http://{address}"));
    let wire = provider.encode(&request()).expect("encodes");
    let deltas = collect(provider, wire).await;
    assert_eq!(deltas.len(), 11, "{deltas:?}");
    assert!(matches!(&deltas[10], ModelDelta::Finish { .. }));
    server.await.expect("the server finishes");
}

/// An endpoint that takes the request and hangs up has answered nothing, so asking again
/// repeats nothing.
#[tokio::test]
async fn a_connection_closed_before_the_response_is_a_retryable_stream_error() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let address = listener.local_addr().expect("has an address");
    let server = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accepts");
        let mut request = [0u8; 1024];
        let read = socket.read(&mut request).await.expect("reads the request");
        assert!(read > 0, "the request arrived");
    });
    let provider = served(&format!("http://{address}"));
    let wire = provider.encode(&request()).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);
    assert!(matches!(error, Error::Stream(_)), "{error:?}");
    assert!(error.is_retryable());
    server.await.expect("the server finishes");
}

#[tokio::test]
async fn an_unreachable_endpoint_is_a_connect_error() {
    // A fixed port nothing serves. One that was bound and freed can go to another
    // test before the request is sent.
    let address = "127.0.0.1:1";
    let provider = served(&format!("http://{address}"));
    let wire = provider.encode(&request()).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);
    assert!(matches!(error, Error::Connect(_)), "{error:?}");
    assert!(error.is_retryable());
}

#[tokio::test]
async fn a_cancelled_token_stops_the_request() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let address = listener.local_addr().expect("has an address");
    // Accept and then say nothing: the client waits for a reply.
    let server = tokio::spawn(async move {
        let (_socket, _) = listener.accept().await.expect("accepts");
        tokio::time::sleep(Duration::from_secs(30)).await;
    });
    let provider = served(&format!("http://{address}"));
    let wire = provider.encode(&request()).expect("encodes");
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(50)).await;
        token.cancel();
    });
    let error = expect_error(provider.send(wire, cancel).await);
    assert!(matches!(error, Error::Other(_)), "{error:?}");
    assert!(!error.is_retryable());
    server.abort();
}

#[test]
fn the_key_never_appears_in_debug() {
    let rendered = format!("{:?}", subject(Map::new()));
    assert!(!rendered.contains("sk-test"), "{rendered}");
}

#[test]
fn credentials_in_the_url_or_extra_body_stay_out_of_debug_output() {
    let mut extra_body = Map::new();
    extra_body.insert("token".to_owned(), Value::from("body-secret"));
    let mut provider = subject(extra_body);
    provider.0.base_url = "https://user:url-secret@host.test/v1?key=query-secret".to_owned();
    let rendered = format!("{provider:?}");
    for secret in ["url-secret", "query-secret", "body-secret"] {
        assert!(!rendered.contains(secret), "{rendered}");
    }
    assert!(rendered.contains("host.test"), "{rendered}");
    assert!(rendered.contains("token"), "{rendered}");
}

/// Annotations are the session's record of a result, not part of the
/// conversation: every encoder version sends an annotated result as the bytes it
/// sends without them.
#[test]
fn no_encoder_version_sends_output_annotations() {
    let mut plain = request();
    plain.messages.push(Message::assistant_blocks(vec![
        servo_agent_plugin_sdk::AssistantBlock::tool_call(ToolCall::new(
            CallId::new("call_7"),
            "bash".to_owned(),
            r#"{"command":"ls sub","description":"List"}"#.to_owned(),
        )),
    ]));
    plain
        .messages
        .push(Message::tool_text(CallId::new("call_7"), "exit=0 0.0s\n"));
    let mut annotated = plain.clone();
    let Some(Message::Tool { annotations, .. }) = annotated.messages.last_mut() else {
        panic!("the last message is the result");
    };
    annotations.push(servo_agent_plugin_sdk::protocol::OutputAnnotation::new(
        "attached",
        json!({ "paths": ["ANNOTATION-MARKER"] }),
    ));

    for &version in SUPPORTED_ENCODER_VERSIONS {
        let bytes = |req: &ModelRequest| {
            let Ok(wire) = encode_body_at(version, "test-model", &Map::new(), req) else {
                panic!("version {version} encodes");
            };
            wire.body
        };
        assert_eq!(bytes(&annotated), bytes(&plain), "version {version}");
    }
}

#[test]
fn the_encoder_version_is_pinned() {
    // Changing this without changing the bytes, or the other way round, makes
    // stored `body_sha256` values uninterpretable.
    assert_eq!(subject(Map::new()).encoder_version(), 9);
    assert_eq!(subject(Map::new()).id(), "chat_completions");
}

/// An endpoint whose key variable is unset says which one rather than
/// sending an empty key.
#[test]
fn a_key_that_is_not_in_the_environment_names_the_variable_it_came_from() {
    let mut endpoint = endpoint(Map::new());
    endpoint.key = KeySource::Env("SERVO_TEST_KEY_THAT_IS_NOT_SET".to_owned());
    let error = crate::provider::resolve_key(&endpoint, &BTreeMap::new(), None)
        .expect_err("an unset variable has no key");
    assert!(
        error
            .to_string()
            .contains("the environment variable SERVO_TEST_KEY_THAT_IS_NOT_SET is not set"),
        "{error}"
    );

    endpoint.key = KeySource::Env("PATH".to_owned());
    let env = BTreeMap::from([("PATH".to_owned(), "/bin".to_owned())]);
    crate::provider::resolve_key(&endpoint, &env, None)
        .expect("a variable that is set provides the key");
}

/// What the model thought goes back with the turn it thought it in: an
/// endpoint in thinking mode rejects a tool continuation that drops it.
#[test]
fn an_assistant_turn_echoes_its_reasoning() {
    let mut request = request();
    request.messages.push(Message::Assistant {
        blocks: {
            let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
            if let Some(reasoning) = Some("counting".to_owned())
                && !reasoning.is_empty()
            {
                blocks.push(servo_agent_plugin_sdk::AssistantBlock::reasoning(
                    reasoning, None,
                ));
            }
            let text = "three".to_owned();
            if !text.is_empty() {
                blocks.push(servo_agent_plugin_sdk::AssistantBlock::text(text));
            }
            blocks.extend(
                (Vec::<servo_agent_plugin_sdk::ToolCall>::new())
                    .into_iter()
                    .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
            );
            blocks
        },
        reasoning_details: None,
        reasoning_field: None,
        name: None,
    });
    let body = body(&request);
    assert_eq!(body["messages"][2]["reasoning_content"], "counting");
}

/// A turn that did not reason sends no such field, so an endpoint that never
/// reasons sees the bytes it always did.
#[test]
fn a_turn_that_did_not_reason_carries_no_reasoning_field() {
    let mut request = request();
    request.messages.push(Message::Assistant {
        blocks: {
            let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
            if let Some(reasoning) = None::<String>
                && !reasoning.is_empty()
            {
                blocks.push(servo_agent_plugin_sdk::AssistantBlock::reasoning(
                    reasoning, None,
                ));
            }
            let text = "on it".to_owned();
            if !text.is_empty() {
                blocks.push(servo_agent_plugin_sdk::AssistantBlock::text(text));
            }
            blocks.extend(
                (Vec::<servo_agent_plugin_sdk::ToolCall>::new())
                    .into_iter()
                    .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
            );
            blocks
        },
        reasoning_details: None,
        reasoning_field: None,
        name: None,
    });
    let body = body(&request);
    assert_eq!(body["messages"][2].get("reasoning_content"), None);
}

#[test]
fn an_assistant_turn_with_text_encodes_that_text() {
    let mut request = request();
    request.messages.push(Message::Assistant {
        blocks: {
            let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
            if let Some(reasoning) = None::<String>
                && !reasoning.is_empty()
            {
                blocks.push(servo_agent_plugin_sdk::AssistantBlock::reasoning(
                    reasoning, None,
                ));
            }
            let text = "on it".to_owned();
            if !text.is_empty() {
                blocks.push(servo_agent_plugin_sdk::AssistantBlock::text(text));
            }
            blocks.extend(
                (Vec::<servo_agent_plugin_sdk::ToolCall>::new())
                    .into_iter()
                    .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
            );
            blocks
        },
        reasoning_details: None,
        reasoning_field: None,
        name: None,
    });
    let body = body(&request);
    assert_eq!(body["messages"][2]["content"], "on it");
    assert_eq!(
        body["messages"][2].get("tool_calls"),
        None,
        "a turn with no calls carries none"
    );
}

/// A cancel that lands before the next chunk arrives ends the reply where it
/// is, and the error says the turn was cancelled rather than that the
/// endpoint failed.
#[tokio::test]
async fn a_reply_cancelled_between_chunks_ends_as_cancelled() {
    let (base_url, _server) = serve_once(sse(&[
        r#"{"choices":[{"delta":{"content":"hi"}}]}"#,
        r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
    ]))
    .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let cancel = CancellationToken::new();
    let mut stream = provider.send(wire, cancel.clone()).await.expect("sends");
    cancel.cancel();
    let error = futures::StreamExt::next(&mut stream)
        .await
        .expect("an error")
        .expect_err("a cancelled reply does not finish");
    assert!(!error.is_retryable(), "{error}");
    assert!(format!("{error}").contains("cancel"), "{error}");
}

/// A line that is not a `data:` payload carries nothing to decode, and the
/// events around it are still read.
#[tokio::test]
async fn an_event_with_no_payload_is_skipped() {
    let body =
        ": keepalive\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"hi\"}}]}\n\ndata: [DONE]\n\n";
    let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let first = futures::StreamExt::next(&mut stream)
        .await
        .expect("a delta")
        .expect("a delta");
    assert_eq!(first, ModelDelta::Text(TextDelta::new("hi")));
}

/// An endpoint that reports a failure mid-stream is reported with what it
/// said, and the reply stops there.
#[tokio::test]
async fn an_error_reported_mid_stream_says_what_the_endpoint_said() {
    let (base_url, _server) = serve_once(sse(&[r#"{"error":{"message":"overloaded"}}"#])).await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let error = futures::StreamExt::next(&mut stream)
        .await
        .expect("an error")
        .expect_err("the endpoint failed");
    assert!(format!("{error}").contains("overloaded"), "{error}");
}

/// An event that grows past the limit without ever ending is a failure of the
/// stream rather than a buffer that keeps growing.
#[tokio::test]
async fn an_event_that_never_ends_is_refused_once_it_is_too_long() {
    let body = format!("data: {}", "x".repeat(MAX_EVENT_BYTES + 1));
    let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let error = futures::StreamExt::next(&mut stream)
        .await
        .expect("an error")
        .expect_err("the event is too long");
    assert!(format!("{error}").contains("grew past"), "{error}");
}

#[tokio::test]
async fn a_key_straddling_the_failure_body_limit_does_not_leak_its_prefix() {
    let mut body = "a".repeat(ERROR_BODY_BYTES - 5);
    body.push_str("sk-test");
    body.push_str("tail");
    let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 500 Internal Server Error\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);
    let quoted = format!("{error}");
    assert!(!quoted.contains("sk-"), "{quoted}");
    assert!(quoted.contains("[red"), "{quoted}");
}

/// A tool call with one result, the shape every tool round has.
fn call(id: &str) -> Message {
    Message::Assistant {
        blocks: {
            let mut blocks: Vec<servo_agent_plugin_sdk::AssistantBlock> = Vec::new();
            if let Some(reasoning) = None::<String>
                && !reasoning.is_empty()
            {
                blocks.push(servo_agent_plugin_sdk::AssistantBlock::reasoning(
                    reasoning, None,
                ));
            }
            let text = String::new();
            if !text.is_empty() {
                blocks.push(servo_agent_plugin_sdk::AssistantBlock::text(text));
            }
            blocks.extend(
                (vec![ToolCall::new(
                    CallId::new(id),
                    "bash".to_owned(),
                    r#"{"command":"true","description":"Run"}"#.to_owned(),
                )])
                .into_iter()
                .map(servo_agent_plugin_sdk::AssistantBlock::ToolCall),
            );
            blocks
        },
        reasoning_details: None,
        reasoning_field: None,
        name: None,
    }
}

fn result(id: &str, text: &str) -> Message {
    Message::Tool {
        tool_call_id: CallId::new(id),
        content: vec![ContentPart::Text {
            text: text.to_owned(),
        }],
        is_error: false,
        annotations: Vec::new(),
    }
}

fn marked(messages: Vec<Message>) -> ModelRequest {
    ModelRequest::new(
        request().system_prompt,
        messages,
        request().tools,
        request().params,
        request().reasoning_effort,
        true,
        request().media,
    )
}

/// What sessions in other folders send as well ends at a marker of its own, and a
/// request that names no such part is written as before.
#[test]
fn a_shared_part_of_the_system_prompt_has_a_marker_of_its_own() {
    let mut req = marked(request().messages);
    let whole = body(&req);
    let text = req.system_prompt.clone();
    req.shared_prompt = Some(4);
    let split = body(&req);

    let marker = json!({"type": "ephemeral"});
    assert_eq!(
        split["messages"][0]["content"],
        json!([
            {"type": "text", "text": text[..4], "cache_control": marker},
            {"type": "text", "text": text[4..], "cache_control": marker},
        ])
    );
    assert_eq!(whole["messages"][0]["content"][0]["text"], text);
    assert_eq!(
        whole["messages"][0]["content"].as_array().map(Vec::len),
        Some(1)
    );
    assert!(split.to_string().matches("ephemeral").count() <= 4);

    req.cache_markers = false;
    let plain = body(&req);
    assert_eq!(plain["messages"][0]["content"], text);
}

/// The wire indexes that carry a `cache_control` key, whatever the content form.
fn breakpoints_in(body: &Value) -> Vec<usize> {
    let carries = |message: &Value| {
        message["content"]
            .as_array()
            .is_some_and(|parts| parts.iter().any(|part| part.get("cache_control").is_some()))
    };
    body["messages"]
        .as_array()
        .expect("messages")
        .iter()
        .enumerate()
        .filter(|(_, message)| carries(message))
        .map(|(index, _)| index)
        .collect()
}

#[test]
fn a_request_without_markers_has_no_cache_control_and_keeps_plain_strings() {
    let mut request = request();
    request.messages.push(call("c1"));
    request.messages.push(result("c1", "exit=0\n"));
    let wire = String::from_utf8(subject(Map::new()).encode(&request).unwrap().body).unwrap();
    assert!(!wire.contains("cache_control"), "{wire}");
    let body = body(&request);
    assert_eq!(body["messages"][0]["content"], "You are servo.");
    assert_eq!(body["messages"][1]["content"], "make notes.txt");
    assert_eq!(body["messages"][3]["content"], "exit=0\n");
}

#[test]
fn a_developer_message_uses_the_developer_role_and_is_never_a_user_message() {
    let mut request = request();
    request.messages.clear();
    request.messages.push(Message::developer("a job settled"));
    let body = body(&request);
    assert_eq!(body["messages"].as_array().unwrap().len(), 2);
    let message = &body["messages"][1];
    assert_eq!(message["role"], "developer");
    assert_eq!(message["content"], "a job settled");
    assert!(!body.to_string().contains("\"role\":\"user\""));
}

#[test]
fn a_marked_developer_message_is_a_markable_text_part() {
    let body = body(&marked(vec![
        Message::user("first"),
        Message::assistant("done"),
        Message::developer("a job settled"),
    ]));
    assert_eq!(breakpoints_in(&body), [0, 1, 3]);
    assert_eq!(
        body["messages"][3]["content"],
        json!([{"cache_control": {"type": "ephemeral"}, "text": "a job settled", "type": "text"}])
    );
}

#[test]
fn a_marked_message_from_elsewhere_is_one_markable_text_part() {
    let text = |text: &str| ContentPart::Text {
        text: text.to_owned(),
    };
    let body = body(&marked(vec![Message::outside(
        "acme/app#7",
        vec![text("[t begins]\n"), text("it crashes"), text("\n[t ends]")],
    )]));
    assert_eq!(breakpoints_in(&body), [0, 1]);
    assert_eq!(
        body["messages"][1]["content"],
        json!([{"cache_control": {"type": "ephemeral"}, "text": "[t begins]\nit crashes\n[t ends]", "type": "text"}])
    );
}

#[test]
fn a_first_request_marks_the_system_prompt_and_the_task() {
    let body = body(&marked(vec![Message::user("make notes.txt")]));
    assert_eq!(breakpoints_in(&body), [0, 1]);
    assert_eq!(
        body["messages"][0]["content"],
        json!([{"cache_control": {"type": "ephemeral"}, "text": "You are servo.", "type": "text"}])
    );
    assert_eq!(body["messages"][1]["content"][0]["text"], "make notes.txt");
}

#[test]
fn a_tool_round_marks_where_the_last_request_ended_and_where_this_one_does() {
    let body = body(&marked(vec![
        Message::user("task"),
        call("c1"),
        result("c1", "first"),
        call("c2"),
        result("c2", "second"),
    ]));
    // Wire: 0 system, 1 task, 2 call, 3 first, 4 call, 5 second. The last
    // request ended at `first`, the newest result before this call.
    assert_eq!(breakpoints_in(&body), [0, 3, 5]);
    // Every system, user, and tool message is parts, marked or not.
    for index in [0, 1, 3, 5] {
        assert!(body["messages"][index]["content"].is_array(), "{index}");
    }
    assert!(
        body["messages"][2]["content"].is_null(),
        "assistant stays plain"
    );
}

#[test]
fn several_results_after_one_call_mark_the_task_and_the_last_result_only() {
    let calls = call("c1").tool_calls();
    let two_calls = Message::assistant_blocks(vec![
        servo_agent_plugin_sdk::AssistantBlock::ToolCall(calls[0].clone()),
        servo_agent_plugin_sdk::AssistantBlock::ToolCall(calls[0].clone()),
    ]);
    let body = body(&marked(vec![
        Message::user("task"),
        two_calls,
        result("c1", "a"),
        result("c1", "b"),
    ]));
    assert_eq!(breakpoints_in(&body), [0, 1, 4]);
}

#[test]
fn a_new_turn_marks_the_end_of_the_turn_before() {
    let body = body(&marked(vec![
        Message::user("one"),
        Message::assistant("done"),
        Message::user("two"),
    ]));
    assert_eq!(breakpoints_in(&body), [0, 1, 3]);
}

#[test]
fn an_assistant_is_never_marked_so_adjacent_ones_cost_a_breakpoint() {
    // A drop can leave two assistant messages side by side. The slot before
    // the newest one is then an assistant, which cannot carry a breakpoint.
    let body = body(&marked(vec![
        Message::user("one"),
        Message::assistant("a"),
        Message::assistant("b"),
        Message::user("two"),
    ]));
    assert_eq!(breakpoints_in(&body), [0, 4]);
}

#[test]
fn a_transcript_that_opens_with_an_assistant_marks_the_system_prompt_once() {
    let body = body(&marked(vec![
        Message::assistant("a summary"),
        Message::user("two"),
    ]));
    assert_eq!(breakpoints_in(&body), [0, 2]);
}

#[test]
fn a_request_with_no_messages_marks_only_the_system_prompt() {
    assert_eq!(breakpoints_in(&body(&marked(Vec::new()))), [0]);
}

#[test]
fn no_shape_carries_more_breakpoints_than_the_provider_allows() {
    for rounds in 0..12 {
        let mut messages = vec![Message::user("task")];
        for round in 0..rounds {
            messages.push(call("c"));
            messages.push(result("c", &format!("result {round}")));
            if round % 3 == 2 {
                messages.push(Message::assistant("answer"));
                messages.push(Message::user("next"));
            }
        }
        let count = breakpoints_in(&body(&marked(messages))).len();
        assert!(count <= MAX_CACHE_MARKERS, "{rounds} rounds: {count}");
    }
}

#[test]
fn an_empty_text_is_never_marked() {
    let body = body(&marked(vec![
        Message::user("task"),
        call("c1"),
        result("c1", ""),
        Message::user(""),
    ]));
    // The empty result and the empty last message are parts without a marker.
    assert_eq!(breakpoints_in(&body), [0, 1]);
    assert_eq!(body["messages"][3]["content"][0]["text"], "");
    assert_eq!(body["messages"][4]["content"][0]["text"], "");
}

#[test]
fn a_marker_lands_on_the_last_part_of_a_multi_part_message() {
    let request = marked(vec![Message::User {
        content: vec![
            ContentPart::Text {
                text: "first".to_owned(),
            },
            ContentPart::Text {
                text: "second".to_owned(),
            },
        ],
        name: None,
    }]);
    let body = body(&request);
    let parts = body["messages"][1]["content"].as_array().unwrap();
    assert!(parts[0].get("cache_control").is_none());
    assert_eq!(parts[1]["cache_control"], json!({"type": "ephemeral"}));
}

#[test]
fn the_same_marked_request_always_encodes_to_the_same_bytes() {
    let request = marked(vec![Message::user("one"), call("c1"), result("c1", "x")]);
    let first = subject(Map::new()).encode(&request).expect("encodes");
    let second = subject(Map::new()).encode(&request).expect("encodes");
    assert_eq!(first.body, second.body);
}

#[test]
fn a_marker_that_moves_on_changes_that_key_and_nothing_else() {
    // Request 2 is request 1 plus a reply and a result. What request 1 marked
    // at its end is still marked, and every earlier message is otherwise the
    // same bytes, so the provider finds the entry it wrote.
    let first = marked(vec![Message::user("task")]);
    let mut second = first.clone();
    second.messages.push(call("c1"));
    second.messages.push(result("c1", "out"));
    let (before, after) = (body(&first), body(&second));
    assert_eq!(before["messages"][0], after["messages"][0]);
    assert_eq!(before["messages"][1], after["messages"][1]);
    assert_eq!(before["tools"], after["tools"]);
}

#[test]
fn markers_do_not_change_a_request_that_asked_for_none() {
    let plain = request();
    let mut flagged = request();
    flagged.cache_markers = false;
    assert_eq!(
        subject(Map::new()).encode(&plain).unwrap().body,
        subject(Map::new()).encode(&flagged).unwrap().body
    );
}

/// A failure body quoted back to the caller is cut at the limit on a character
/// boundary, so the quote is still text.
#[tokio::test]
async fn a_long_failure_body_is_cut_on_a_character_boundary() {
    let mut body = "a".repeat(ERROR_BODY_BYTES - 1);
    body.push('é');
    body.push_str("tail");
    let (base_url, _server) = serve_once(format!(
            "HTTP/1.1 500 Internal Server Error\r\ncontent-type: text/plain\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        ))
        .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let error = expect_error(provider.send(wire, CancellationToken::new()).await);
    let quoted = format!("{error}");
    assert!(quoted.contains('…'), "{quoted}");
    assert!(!quoted.contains("tail"), "the body is cut: {quoted}");
}

#[test]
fn the_endpoint_path_is_joined_before_a_query_or_fragment() {
    for (base, expected) in [
        ("http://host/v1/", "http://host/v1/chat/completions"),
        (
            "http://host/v1/?api-version=1",
            "http://host/v1/chat/completions?api-version=1",
        ),
        (
            "http://host/v1#frag",
            "http://host/v1/chat/completions#frag",
        ),
        (
            "http://host/v1/?api-version=1#frag",
            "http://host/v1/chat/completions?api-version=1#frag",
        ),
    ] {
        let mut endpoint = endpoint(Map::new());
        endpoint.base_url = base.to_owned();
        let provider = ChatCompletions::with_key(&endpoint, "test-model", "sk-test").unwrap();
        let (url, _) = (API.url)(&provider.0.base_url, "m", true).expect("a url");
        assert_eq!(url, expected, "{base}");
    }
}

use proptest::prelude::*;

fn reference_data(event: &[u8]) -> Option<String> {
    let event = String::from_utf8_lossy(event);
    let mut lines = Vec::new();
    for line in event.split(['\r', '\n']) {
        if line.is_empty() || line.starts_with(':') {
            continue;
        }
        if let Some(rest) = line.strip_prefix("data:") {
            lines.push(rest.strip_prefix(' ').unwrap_or(rest).to_owned());
        }
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(128))]

    /// A found event boundary stays in bounds, is reproducible, and is the
    /// same boundary when the buffer is cut exactly there.
    #[test]
    fn an_event_boundary_is_stable(buffer in prop::collection::vec(any::<u8>(), 0..256)) {
        let first = event_end(&buffer);
        prop_assert_eq!(first, event_end(&buffer));
        match first {
            Some(end) => {
                prop_assert!(end > 0 && end <= buffer.len());
                prop_assert_eq!(event_end(&buffer[..end]), Some(end));
            }
            None => {
                let mut extended = buffer.clone();
                extended.extend_from_slice(b"\n\n");
                let end = event_end(&extended).expect("a blank line ends an event");
                prop_assert!(end <= extended.len());
            }
        }
    }

    /// The data payload is the non-comment `data:` lines joined by newlines,
    /// with one optional leading space removed from each.
    #[test]
    fn data_lines_are_decoded_like_the_stream_format(event in prop::collection::vec(any::<u8>(), 0..512)) {
        prop_assert_eq!(data_of(&event), reference_data(&event));
    }

    /// Any text encodes to the same bytes twice and matches the versioned
    /// encoder for the current version.
    #[test]
    fn encoding_any_text_is_deterministic(
        system in "[a-zA-Z0-9 \\n\\t\"\\\\<>&é😀]{0,60}",
        texts in prop::collection::vec("[a-zA-Z0-9 \\n\\t\"\\\\<>&é😀]{0,40}", 0..4),
    ) {
        let messages = texts
            .into_iter()
            .map(|text| Message::User {
                content: vec![ContentPart::Text { text }],
                name: None,
            })
            .collect();
        let req = ModelRequest::new(
            system,
            messages,
            ToolDefinition::bash(),
            Map::new(),
            None,
            false,
            servo_agent_plugin_sdk::Media::default(),
        );
        let first = encode_body("test-model", &Map::new(), &req).expect("encodes");
        let second = encode_body("test-model", &Map::new(), &req).expect("encodes");
        let versioned = match encode_body_at(ENCODER_VERSION, "test-model", &Map::new(), &req) {
            Ok(encoded) => encoded,
            Err(_) => panic!("current version encodes"),
        };
        prop_assert_eq!(&first.body, &second.body);
        prop_assert_eq!(&first.body, &versioned.body);
    }
}

/// What the encoder sends for the dialect a model declared. Every choice is
/// default-off, so a request that sets none of them is the bytes it always was.
mod dialect {
    use super::*;
    use servo_agent_plugin_sdk::{Dialect, ReasoningEcho, SystemRole};

    fn developer() -> Dialect {
        Dialect::default().with_system_role(SystemRole::Developer)
    }

    fn echoing(reasoning_echo: ReasoningEcho) -> Dialect {
        Dialect::default().with_reasoning_echo(reasoning_echo)
    }

    fn assistant(reasoning: Option<&str>, reasoning_details: Option<Vec<Value>>) -> Message {
        Message::Assistant {
            blocks: reasoning
                .map(|thought| servo_agent_plugin_sdk::AssistantBlock::reasoning(thought, None))
                .into_iter()
                .chain([servo_agent_plugin_sdk::AssistantBlock::text("three")])
                .collect(),
            name: None,
            reasoning_details,
            reasoning_field: None,
        }
    }

    fn with_assistant(message: Message, dialect: Dialect) -> ModelRequest {
        let mut req = request();
        req.messages.push(message);
        req.dialect = dialect;
        req
    }

    fn encode_error(req: &ModelRequest) -> String {
        match subject(Map::new()).encode(req) {
            Ok(_) => panic!("expected the request to be refused"),
            Err(Error::Invalid(message)) => message,
            Err(other) => panic!("expected Error::Invalid, got {other:?}"),
        }
    }

    /// A request that sets nothing encodes to exactly these bytes, which is
    /// what keeps the current encoder valid for every stored `body_sha256`.
    #[test]
    fn a_default_request_encodes_to_the_pinned_bytes() {
        let mut req = request();
        req.tools.clear();
        let wire = subject(Map::new()).encode(&req).expect("encodes");
        assert_eq!(
            String::from_utf8(wire.body).expect("utf-8"),
            r#"{"messages":[{"content":"You are servo.","role":"system"},{"content":"make notes.txt","role":"user"}],"model":"test-model","stream":true,"stream_options":{"include_usage":true}}"#
        );
        assert_eq!(ENCODER_VERSION, 9);
    }

    #[test]
    fn a_default_dialect_sends_the_system_role_and_the_untouched_tools() {
        let body = body(&request());
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(
            body["tools"],
            serde_json::to_value(ToolDefinition::bash()).expect("serializes")
        );
    }

    #[test]
    fn a_developer_dialect_sends_the_first_message_as_developer() {
        let mut req = request();
        req.dialect = developer();
        let body = body(&req);
        assert_eq!(body["messages"][0]["role"], "developer");
        assert_eq!(body["messages"][0]["content"], "You are servo.");
        assert_eq!(body["messages"][1]["role"], "user");
    }

    #[test]
    fn a_developer_dialect_with_cache_markers_keeps_the_marked_text_part() {
        let mut req = marked(request().messages);
        req.dialect = developer();
        let body = body(&req);
        assert_eq!(body["messages"][0]["role"], "developer");
        assert_eq!(
            body["messages"][0]["content"][0]["cache_control"]["type"],
            "ephemeral"
        );
    }

    #[test]
    fn a_developer_dialect_changes_only_the_role() {
        let plain = body(&request());
        let mut req = request();
        req.dialect = developer();
        let mut changed = body(&req);
        assert_eq!(changed["messages"][0]["role"], "developer");
        changed["messages"][0]["role"] = json!("system");
        assert_eq!(changed, plain);
    }

    fn named_user(name: Option<&str>) -> Message {
        Message::User {
            content: vec![text("hello")],
            name: name.map(str::to_owned),
        }
    }

    #[test]
    fn a_named_user_and_assistant_message_carry_the_name() {
        let mut req = request();
        req.messages = vec![
            named_user(Some("ada")),
            Message::Assistant {
                blocks: vec![servo_agent_plugin_sdk::AssistantBlock::text(
                    "hi".to_owned(),
                )],
                reasoning_details: None,
                reasoning_field: None,
                name: Some("servo".to_owned()),
            },
        ];
        let body = body(&req);
        assert_eq!(body["messages"][1]["name"], "ada");
        assert_eq!(body["messages"][2]["name"], "servo");
    }

    #[test]
    fn a_named_user_message_with_attachments_carries_the_name_too() {
        let mut req = attached_request(
            vec![image("sha256:img"), text("look")],
            &[("sha256:img", PNG_BYTES)],
        );
        req.messages = vec![Message::User {
            content: vec![image("sha256:img"), text("look")],
            name: Some("ada".to_owned()),
        }];
        let body = body(&req);
        assert_eq!(body["messages"][1]["name"], "ada");
        assert!(body["messages"][1]["content"].is_array());
    }

    #[test]
    fn an_absent_or_blank_name_adds_no_key() {
        for name in [None, Some(""), Some("  \t")] {
            let mut req = request();
            req.messages = vec![named_user(name)];
            let body = body(&req);
            assert!(body["messages"][1].get("name").is_none(), "{name:?}");
        }
    }

    #[test]
    fn a_tool_message_never_carries_a_name() {
        let mut req = request();
        req.messages
            .push(Message::tool_text(CallId::new("call_1"), "ok"));
        let body = body(&req);
        assert!(body["messages"][2].get("name").is_none());
    }

    fn with_param(key: &str, value: Value) -> ModelRequest {
        let mut req = request();
        req.params.insert(key.to_owned(), value);
        req
    }

    #[test]
    fn each_valid_knob_travels_in_the_body_under_its_wire_name() {
        for (key, value) in [
            ("tool_choice", json!("auto")),
            ("tool_choice", json!("none")),
            ("tool_choice", json!("required")),
            ("parallel_tool_calls", json!(true)),
            ("parallel_tool_calls", json!(false)),
            ("max_completion_tokens", json!(4096)),
            ("seed", json!(7)),
            ("seed", json!(0)),
            ("seed", json!(-3)),
            ("response_format", json!({"type": "text"})),
            ("response_format", json!({"type": "json_object"})),
            (
                "response_format",
                json!({"type": "json_schema", "json_schema": {"name": "answer", "schema": {"type": "object"}, "strict": true}}),
            ),
        ] {
            let body = body(&with_param(key, value.clone()));
            assert_eq!(body[key], value, "{key}");
        }
    }

    /// A `model.request` hook may force one tool, or narrow the set, with
    /// the object forms the endpoint takes. Config writes only the strings.
    #[test]
    fn the_object_forms_of_tool_choice_travel_as_a_hook_wrote_them() {
        for value in [
            json!({"type": "function", "function": {"name": "bash"}}),
            json!({"type": "allowed_tools", "allowed_tools": {"mode": "auto", "tools": []}}),
            json!({"type": "custom", "custom": {"name": "grep"}}),
        ] {
            let body = body(&with_param("tool_choice", value.clone()));
            assert_eq!(body["tool_choice"], value);
        }
    }

    /// A summarizer asks for prose with a `null` of its own, which has to
    /// beat a format the endpoint adds to every request.
    #[test]
    fn a_null_response_format_is_left_out_of_the_body() {
        let format = json!({"type": "json_object"});
        let extra = Map::from_iter([("response_format".to_owned(), format.clone())]);
        let null = with_param("response_format", Value::Null);
        let sent = |extra: &Map<String, Value>, request: &ModelRequest| {
            let wire = subject(extra.clone()).encode(request).expect("encodes");
            wire.body
        };
        let parsed =
            |body: Vec<u8>| serde_json::from_slice::<Value>(&body).expect("the body is json");

        assert!(parsed(sent(&extra, &null)).get("response_format").is_none());
        assert_eq!(parsed(sent(&extra, &request()))["response_format"], format);
        // An endpoint that names no format is sent the bytes it always was.
        assert_eq!(sent(&Map::new(), &null), sent(&Map::new(), &request()));
    }

    #[test]
    fn a_null_knob_counts_as_unset() {
        for key in [
            "tool_choice",
            "parallel_tool_calls",
            "max_completion_tokens",
            "seed",
            "response_format",
        ] {
            subject(Map::new())
                .encode(&with_param(key, Value::Null))
                .unwrap_or_else(|error| panic!("{key}: {error}"));
        }
    }

    #[test]
    fn a_bad_knob_is_refused_at_encode_time_naming_the_key() {
        for (key, value) in [
            ("tool_choice", json!("sometimes")),
            ("tool_choice", json!(true)),
            ("tool_choice", json!({"type": "function"})),
            ("tool_choice", json!({"type": "function", "function": {}})),
            (
                "tool_choice",
                json!({"type": "function", "function": {"name": ""}}),
            ),
            (
                "tool_choice",
                json!({"type": "function", "function": "bash"}),
            ),
            ("tool_choice", json!({})),
            ("tool_choice", json!({"type": ""})),
            ("tool_choice", json!({"type": 7})),
            ("parallel_tool_calls", json!("yes")),
            ("parallel_tool_calls", json!(1)),
            ("max_completion_tokens", json!(0)),
            ("max_completion_tokens", json!(-5)),
            ("max_completion_tokens", json!(1.5)),
            ("max_completion_tokens", json!("many")),
            ("seed", json!(1.5)),
            ("seed", json!("seven")),
            ("response_format", json!("json_object")),
            ("response_format", json!({})),
            ("response_format", json!({"type": "xml"})),
            ("response_format", json!({"type": 7})),
            ("response_format", json!({"type": "json_schema"})),
            (
                "response_format",
                json!({"type": "json_schema", "json_schema": "x"}),
            ),
            (
                "response_format",
                json!({"type": "json_schema", "json_schema": {"schema": {}}}),
            ),
            (
                "response_format",
                json!({"type": "json_schema", "json_schema": {"name": ""}}),
            ),
        ] {
            let message = encode_error(&with_param(key, value.clone()));
            assert!(message.contains(key), "{key} {value}: {message}");
        }
    }

    /// OpenAI rejects a request that names both limits, so servo refuses it
    /// instead of sending one that fails there with a worse message.
    #[test]
    fn both_output_limits_are_refused_with_a_hint() {
        let mut req = with_param("max_completion_tokens", json!(100));
        req.params.insert("max_tokens".to_owned(), json!(100));
        let message = encode_error(&req);
        assert!(
            message.contains("max_tokens") && message.contains("max_completion_tokens"),
            "{message}"
        );
        assert!(message.contains("remove"), "{message}");

        // The legacy limit may come from the endpoint's extra body.
        let extra = json!({"max_tokens": 50})
            .as_object()
            .cloned()
            .expect("object");
        let error = subject(extra).encode(&with_param("max_completion_tokens", json!(100)));
        assert!(matches!(error, Err(Error::Invalid(_))));
    }

    #[test]
    fn either_output_limit_alone_is_sent() {
        assert_eq!(
            body(&with_param("max_tokens", json!(100)))["max_tokens"],
            100
        );
        let body = body(&with_param("max_completion_tokens", json!(100)));
        assert_eq!(body["max_completion_tokens"], 100);
        assert!(body.get("max_tokens").is_none());
    }

    fn strict() -> Dialect {
        Dialect::default().with_strict_tools(true)
    }

    fn strict_body(tools: Vec<ToolDefinition>) -> Value {
        let mut req = request();
        req.tools = tools;
        req.dialect = strict();
        body(&req)
    }

    fn tool(parameters: Value) -> ToolDefinition {
        let mut tool = ToolDefinition::bash().remove(0);
        tool.function.name = "probe".to_owned();
        tool.function.description = "a probe".to_owned();
        tool.function.parameters = parameters;
        tool
    }

    #[test]
    fn strict_tools_rewrite_the_bash_schema_to_the_strict_form() {
        let mut expected = serde_json::to_value(&ToolDefinition::bash()[0]).expect("serializes");
        let function = &mut expected["function"];
        function["strict"] = json!(true);
        function["parameters"]["additionalProperties"] = json!(false);
        function["parameters"]["required"] =
            json!(["description", "command", "dir", "timeout", "shell"]);
        function["parameters"]["properties"]["dir"]["type"] = json!(["string", "null"]);
        function["parameters"]["properties"]["shell"]["type"] = json!(["string", "null"]);
        function["parameters"]["properties"]["timeout"]["type"] = json!(["integer", "null"]);
        assert_eq!(strict_body(ToolDefinition::bash())["tools"][0], expected);
    }

    /// The rewrite is the encoder's: the constant the model is documented
    /// against, and its pinned test, stay as they are.
    #[test]
    fn the_strict_rewrite_leaves_the_request_and_the_constant_untouched() {
        let mut req = request();
        req.dialect = strict();
        let before = req.tools.clone();
        subject(Map::new()).encode(&req).expect("encodes");
        assert_eq!(req.tools, before);
        assert_eq!(ToolDefinition::bash(), before);
        assert!(
            before[0]
                .function
                .parameters
                .get("additionalProperties")
                .is_none(),
            "the constant is not strict"
        );
    }

    #[test]
    fn a_tool_already_in_the_strict_form_is_left_as_it_is() {
        let already = json!({
            "type": "object",
            "properties": {
                "path": {"type": "string"},
                "depth": {"type": ["integer", "null"]}
            },
            "required": ["path", "depth"],
            "additionalProperties": false
        });
        let tools = strict_body(vec![tool(already.clone())])["tools"].clone();
        assert_eq!(
            tools[0]["function"]["parameters"]["properties"],
            already["properties"]
        );
        assert_eq!(
            tools[0]["function"]["parameters"]["additionalProperties"],
            false
        );
        assert_eq!(
            tools[0]["function"]["parameters"]["required"],
            json!(["path", "depth"])
        );
        assert_eq!(tools[0]["function"]["strict"], true);

        // Rewriting what was already rewritten changes nothing further.
        let again =
            strict_body(vec![tool(tools[0]["function"]["parameters"].clone())])["tools"].clone();
        assert_eq!(
            again[0]["function"]["parameters"],
            tools[0]["function"]["parameters"]
        );
    }

    /// Every keyword that restricts an optional property has to admit
    /// `null`, or a strict model cannot say the property was not given.
    #[test]
    fn an_optional_property_admits_null_under_every_keyword_that_restricts_it() {
        let text = || json!({"type": "string"});
        let number = || json!({"type": "integer"});
        let nothing = || json!({"type": "null"});
        let tools = strict_body(vec![tool(json!({
            "type": "object",
            "properties": {
                "any": {"anyOf": [text(), number()]},
                "choice": {"type": "string", "enum": ["a", "b"]},
                "either": {"type": ["string", "integer"]},
                "free": {"description": "anything"},
                "listed": {"enum": [1, 2]},
                "nothing": {"type": "null"},
                "one": {"oneOf": [text(), number()]}
            }
        }))])["tools"]
            .clone();
        let properties = &tools[0]["function"]["parameters"]["properties"];
        assert_eq!(
            properties["any"],
            json!({"anyOf": [text(), number(), nothing()]})
        );
        assert_eq!(
            properties["choice"],
            json!({"type": ["string", "null"], "enum": ["a", "b", null]})
        );
        assert_eq!(
            properties["either"],
            json!({"type": ["string", "integer", "null"]})
        );
        assert_eq!(properties["free"], json!({"description": "anything"}));
        assert_eq!(properties["listed"], json!({"enum": [1, 2, null]}));
        assert_eq!(properties["nothing"], nothing());
        assert_eq!(
            properties["one"],
            json!({"oneOf": [text(), number(), nothing()]})
        );
    }

    /// A second `null` would be a duplicate in a `type` or `enum` list, and
    /// a second branch that matches it breaks `oneOf`'s exactly-one rule.
    #[test]
    fn an_optional_property_that_already_admits_null_is_left_as_it_is() {
        let properties = json!({
            "any": {"anyOf": [{"type": "string"}, {"type": "null"}]},
            "choice": {"type": ["string", "null"], "enum": ["a", null]},
            "one": {"oneOf": [{"type": ["string", "null"]}, {"type": "integer"}]},
            "picked": {"oneOf": [{"enum": [null]}, {"type": "integer"}]}
        });
        let tools = strict_body(vec![tool(json!({
            "type": "object",
            "properties": properties.clone()
        }))])["tools"]
            .clone();
        assert_eq!(tools[0]["function"]["parameters"]["properties"], properties);
    }

    /// Required properties keep the shape their tool declared: the model
    /// always gives them.
    #[test]
    fn a_required_property_is_not_made_nullable() {
        let properties = json!({
            "any": {"anyOf": [{"type": "string"}]},
            "choice": {"type": "string", "enum": ["a"]},
            "either": {"type": ["string", "integer"]}
        });
        let tools = strict_body(vec![tool(json!({
            "type": "object",
            "properties": properties.clone(),
            "required": ["any", "choice", "either"]
        }))])["tools"]
            .clone();
        assert_eq!(tools[0]["function"]["parameters"]["properties"], properties);
    }

    /// A schema with nothing to rewrite is made strict without inventing
    /// properties, and one that is not an object schema is not touched.
    #[test]
    fn a_tool_with_no_properties_or_no_object_schema_is_handled() {
        let tools =
            strict_body(vec![tool(json!({"type": "object"})), tool(Value::Null)])["tools"].clone();
        assert_eq!(
            tools[0]["function"]["parameters"]["additionalProperties"],
            false
        );
        assert_eq!(tools[0]["function"]["parameters"]["required"], json!([]));
        assert_eq!(tools[1]["function"]["parameters"], Value::Null);
        assert_eq!(tools[1]["function"]["strict"], true);
    }

    #[test]
    fn a_strict_request_encodes_to_the_same_bytes_every_time() {
        let mut req = request();
        req.dialect = strict();
        let first = subject(Map::new()).encode(&req).expect("encodes");
        let second = subject(Map::new()).encode(&req).expect("encodes");
        assert_eq!(first.body, second.body);
    }

    #[test]
    fn strict_tools_do_nothing_to_a_request_without_tools() {
        let mut req = request();
        req.tools.clear();
        let plain = subject(Map::new()).encode(&req).expect("encodes").body;
        req.dialect = strict();
        assert_eq!(
            subject(Map::new()).encode(&req).expect("encodes").body,
            plain
        );
    }

    /// The rewrite makes `dir` and `timeout` required-but-nullable, so a model
    /// that obeys it sends `null` for them. The loop parses with `BashArgs`,
    /// which must read that as absent.
    #[test]
    fn a_bash_call_with_null_optionals_parses_like_one_without_them() {
        let nulls: servo_agent_plugin_sdk::BashArgs = serde_json::from_str(
            r#"{"command":"ls","description":"List files","dir":null,"timeout":null}"#,
        )
        .expect("null optionals are accepted");
        let absent: servo_agent_plugin_sdk::BashArgs =
            serde_json::from_str(r#"{"command":"ls","description":"List files"}"#)
                .expect("absent optionals are accepted");
        assert_eq!(nulls, absent);
        assert!(nulls.dir.is_none() && nulls.timeout.is_none());
    }

    fn audio(media_type: &str) -> ContentPart {
        ContentPart::Audio {
            media_type: media_type.to_owned(),
            blob: BlobRef::new("sha256:aud"),
            name: "memo".to_owned(),
        }
    }

    const AUDIO_BYTES: &[u8] = b"RIFF\x24\0\0\0WAVEfmt ";

    #[test]
    fn a_wav_and_an_mp3_go_over_as_input_audio_in_message_order() {
        for (media_type, format) in [
            ("audio/wav", "wav"),
            ("audio/x-wav", "wav"),
            ("audio/mpeg", "mp3"),
            ("audio/mp3", "mp3"),
        ] {
            let req = attached_request(
                vec![text("transcribe"), audio(media_type)],
                &[("sha256:aud", AUDIO_BYTES)],
            );
            let body = body(&req);
            assert_eq!(
                body["messages"][1]["content"],
                json!([
                    { "type": "text", "text": "transcribe" },
                    {
                        "type": "input_audio",
                        "input_audio": { "data": BASE64.encode(AUDIO_BYTES), "format": format }
                    }
                ]),
                "{media_type}"
            );
        }
    }

    #[test]
    fn an_audio_type_the_endpoint_cannot_take_is_refused_naming_it() {
        for media_type in ["audio/ogg", "audio/flac", "audio/wave", ""] {
            let req = attached_request(
                vec![audio(media_type), text("hi")],
                &[("sha256:aud", AUDIO_BYTES)],
            );
            let message = encode_error(&req);
            assert!(message.contains(media_type), "{message}");
            assert!(
                message.contains("wav") && message.contains("mp3"),
                "{message}"
            );
        }
    }

    #[test]
    fn audio_whose_bytes_were_not_supplied_is_refused_by_name() {
        let req = attached_request(vec![audio("audio/wav"), text("hi")], &[]);
        let message = encode_error(&req);
        assert!(message.contains("sha256:aud"), "{message}");
    }

    /// A breakpoint goes on the text the person wrote; audio is not text and
    /// takes none, whether it comes first or last.
    #[test]
    fn audio_is_never_marked_as_a_cache_breakpoint() {
        let mut req = marked(Vec::new());
        req.messages = vec![Message::User {
            content: vec![audio("audio/wav"), text("transcribe")],
            name: None,
        }];
        req.media
            .insert(BlobRef::new("sha256:aud"), AUDIO_BYTES.to_vec());
        let first = body(&req);
        let content = &first["messages"][1]["content"];
        assert!(content[0].get("cache_control").is_none());
        assert_eq!(content[1]["cache_control"]["type"], "ephemeral");

        req.messages = vec![Message::User {
            content: vec![text("transcribe"), audio("audio/wav")],
            name: None,
        }];
        let second = body(&req);
        let content = &second["messages"][1]["content"];
        assert!(content[1].get("cache_control").is_none());
        assert!(content[0].get("cache_control").is_none());
    }

    fn details() -> Vec<Value> {
        vec![
            json!({"type": "reasoning.text", "index": 0, "text": "counting", "signature": "sig"}),
            json!({"type": "reasoning.encrypted", "index": 1, "data": "opaque"}),
        ]
    }

    fn echoed(message: &Value) -> (Option<&Value>, Option<&Value>, Option<&Value>) {
        (
            message.get("reasoning_content"),
            message.get("reasoning"),
            message.get("reasoning_details"),
        )
    }

    #[test]
    fn the_default_echo_is_reasoning_content() {
        let req = with_assistant(assistant(Some("counting"), None), Dialect::default());
        let body = body(&req);
        assert_eq!(body["messages"][2]["reasoning_content"], "counting");
        assert_eq!(
            echoed(&body["messages"][2]),
            (Some(&json!("counting")), None, None)
        );
    }

    /// A thought the endpoint sent as `reasoning`, as the transcript holds it.
    fn from_reasoning(text: &str) -> Message {
        arrived(text, servo_agent_plugin_sdk::ReasoningField::Reasoning)
    }

    fn arrived(text: &str, field: servo_agent_plugin_sdk::ReasoningField) -> Message {
        let mut message = assistant(Some(text), None);
        if let Message::Assistant {
            reasoning_field, ..
        } = &mut message
        {
            *reasoning_field = Some(field);
        }
        message
    }

    /// Nothing declared: an endpoint that answered under `reasoning` was never
    /// sent it back, and a strict one rejects the field it does not know.
    #[test]
    fn an_undeclared_echo_sends_back_only_what_arrived_as_reasoning_content() {
        for text in ["counting", ""] {
            let req = with_assistant(from_reasoning(text), Dialect::default());
            assert_eq!(
                echoed(&body(&req)["messages"][2]),
                (None, None, None),
                "{text:?}"
            );
        }
    }

    /// Thinking from another API goes only to an endpoint that names a shape for it.
    #[test]
    fn a_thought_from_another_api_needs_a_declared_echo() {
        let thought = || arrived("counting", servo_agent_plugin_sdk::ReasoningField::Native);
        let echo_of = |echo| {
            let mut dialect = Dialect::default();
            dialect.reasoning_echo = echo;
            let body = body(&with_assistant(thought(), dialect));
            let message = &body["messages"][2];
            ["reasoning_content", "reasoning", "reasoning_details"]
                .map(|field| message.get(field).cloned())
        };
        let counting = Some(json!("counting"));
        assert_eq!(echo_of(ReasoningEcho::Undeclared), [None, None, None]);
        assert_eq!(
            echo_of(ReasoningEcho::ReasoningContent),
            [counting, None, None]
        );
        assert_eq!(echo_of(ReasoningEcho::None), [None, None, None]);
    }

    /// What a message costs is what the encoder sends of it, so the rule that sizes
    /// reasoning has to answer as this one does for every shape and every origin.
    #[test]
    fn reasoning_is_sized_as_it_is_sent() {
        let messages = [
            assistant(Some("counting"), None),
            assistant(Some("counting"), Some(details())),
            assistant(None, Some(details())),
            assistant(None, None),
            from_reasoning("counting"),
            arrived("counting", servo_agent_plugin_sdk::ReasoningField::Native),
        ];
        for echo in [
            ReasoningEcho::Undeclared,
            ReasoningEcho::ReasoningContent,
            ReasoningEcho::Reasoning,
            ReasoningEcho::ReasoningDetails,
            ReasoningEcho::None,
        ] {
            for message in &messages {
                let sent = body(&with_assistant(message.clone(), echoing(echo)));
                let sent = match echoed(&sent["messages"][2]) {
                    (Some(text), None, None) | (None, Some(text), None) => {
                        text.as_str().expect("a string").len()
                    }
                    // Every string in the entries of `details`.
                    (None, None, Some(_)) => {
                        "reasoning.textcountingsig".len() + "reasoning.encryptedopaque".len()
                    }
                    (None, None, None) => 0,
                    other => panic!("one shape at most: {other:?}"),
                };
                assert_eq!(
                    crate::fold::echoed_len(message, "chat_completions", echo),
                    sent,
                    "{echo:?} {message:?}"
                );
            }
        }
    }

    /// A request to a `reasoning_content` endpoint keeps the bytes it had.
    #[test]
    fn an_undeclared_echo_of_reasoning_content_encodes_to_the_pinned_bytes() {
        let mut req = with_assistant(assistant(Some("counting"), None), Dialect::default());
        req.tools.clear();
        let wire = subject(Map::new()).encode(&req).expect("encodes");
        assert_eq!(
            String::from_utf8(wire.body).expect("utf-8"),
            r#"{"messages":[{"content":"You are servo.","role":"system"},{"content":"make notes.txt","role":"user"},{"content":"three","reasoning_content":"counting","role":"assistant"}],"model":"test-model","stream":true,"stream_options":{"include_usage":true}}"#
        );
    }

    /// A declaration, from config or the catalog, names the field for every
    /// thought, however it arrived.
    #[test]
    fn a_declared_echo_sends_a_reasoning_thought_under_the_field_it_names() {
        let counting = json!("counting");
        for (echo, expected) in [
            (
                ReasoningEcho::ReasoningContent,
                (Some(&counting), None, None),
            ),
            (ReasoningEcho::Reasoning, (None, Some(&counting), None)),
            (ReasoningEcho::None, (None, None, None)),
        ] {
            let req = with_assistant(from_reasoning("counting"), echoing(echo));
            assert_eq!(echoed(&body(&req)["messages"][2]), expected, "{echo:?}");
        }
    }

    #[test]
    fn the_reasoning_echo_sends_the_text_under_reasoning() {
        let req = with_assistant(
            assistant(Some("counting"), None),
            echoing(ReasoningEcho::Reasoning),
        );
        let body = body(&req);
        assert_eq!(
            echoed(&body["messages"][2]),
            (None, Some(&json!("counting")), None)
        );
    }

    #[test]
    fn the_details_echo_sends_the_stored_details_verbatim_and_no_text() {
        let req = with_assistant(
            assistant(Some("counting"), Some(details())),
            echoing(ReasoningEcho::ReasoningDetails),
        );
        let body = body(&req);
        assert_eq!(
            echoed(&body["messages"][2]),
            (None, None, Some(&Value::Array(details())))
        );
    }

    /// Details the endpoint never sent are not rebuilt from the text: a
    /// guessed `reasoning_details` is one the endpoint may reject.
    #[test]
    fn the_details_echo_without_stored_details_sends_nothing() {
        let req = with_assistant(
            assistant(Some("counting"), None),
            echoing(ReasoningEcho::ReasoningDetails),
        );
        let body = body(&req);
        assert_eq!(echoed(&body["messages"][2]), (None, None, None));
    }

    #[test]
    fn the_none_echo_never_sends_reasoning() {
        let req = with_assistant(
            assistant(Some("counting"), Some(details())),
            echoing(ReasoningEcho::None),
        );
        let body = body(&req);
        assert_eq!(echoed(&body["messages"][2]), (None, None, None));
    }

    /// Details held on a message are not an echo under a text shape: the text
    /// goes, the details stay in the log.
    #[test]
    fn details_on_a_message_are_not_sent_under_a_text_echo() {
        for echo in [ReasoningEcho::ReasoningContent, ReasoningEcho::Reasoning] {
            let req = with_assistant(assistant(Some("counting"), Some(details())), echoing(echo));
            let body = body(&req);
            assert!(body["messages"][2].get("reasoning_details").is_none());
            let text = body["messages"][2]
                .get("reasoning_content")
                .or_else(|| body["messages"][2].get("reasoning"));
            assert_eq!(text, Some(&json!("counting")), "{echo:?}");
        }
    }

    #[test]
    fn a_turn_that_did_not_reason_sends_none_under_every_echo() {
        for echo in [
            ReasoningEcho::ReasoningContent,
            ReasoningEcho::Reasoning,
            ReasoningEcho::ReasoningDetails,
            ReasoningEcho::None,
        ] {
            let req = with_assistant(assistant(None, None), echoing(echo));
            let body = body(&req);
            assert_eq!(echoed(&body["messages"][2]), (None, None, None), "{echo:?}");
        }
    }

    /// Empty text is today's behavior: the field is sent, empty.
    #[test]
    fn empty_reasoning_text_is_still_sent_under_the_text_shapes() {
        let req = with_assistant(assistant(Some(""), None), Dialect::default());
        assert_eq!(body(&req)["messages"][2]["reasoning_content"], "");
        let req = with_assistant(assistant(Some(""), None), echoing(ReasoningEcho::Reasoning));
        assert_eq!(body(&req)["messages"][2]["reasoning"], "");
    }

    #[test]
    fn a_name_and_an_echo_ride_the_same_assistant_message() {
        let mut message = assistant(Some("counting"), None);
        if let Message::Assistant { name, .. } = &mut message {
            *name = Some("servo".to_owned());
        }
        let body = body(&with_assistant(message, Dialect::default()));
        assert_eq!(body["messages"][2]["name"], "servo");
        assert_eq!(body["messages"][2]["reasoning_content"], "counting");
    }

    #[test]
    fn a_name_is_encoded_in_marker_mode_as_well() {
        let mut req = marked(vec![named_user(Some("ada"))]);
        req.dialect = Dialect::default();
        let body = body(&req);
        assert_eq!(body["messages"][1]["name"], "ada");
    }
}

/// The fields F112 reads beyond the base reply. Each is decoded from a whole
/// body and from a stream, and the two must agree: the loop cannot tell which
/// mode produced a reply.
mod coverage {
    use super::*;

    /// What a reply amounts to once its deltas are folded, which is all the
    /// loop sees of the difference between a stream and a whole body.
    #[derive(Debug, Default, PartialEq)]
    struct Folded {
        text: String,
        reasoning: String,
        details: Option<Vec<Value>>,
        served: Option<servo_agent_plugin_sdk::ServedBy>,
        calls: usize,
        finish: Option<(String, Usage)>,
    }

    fn fold(deltas: &[ModelDelta]) -> Folded {
        let mut folded = Folded::default();
        for delta in deltas {
            match delta {
                ModelDelta::Text(TextDelta { text, .. }) => folded.text.push_str(text),
                ModelDelta::Reasoning(ReasoningDelta { text, details, .. }) => {
                    folded.reasoning.push_str(text);
                    if let Some(details) = details {
                        crate::reasoning_details::append(
                            folded.details.get_or_insert_with(Vec::new),
                            details.clone(),
                        );
                    }
                }
                ModelDelta::Served(served) => folded.served = Some(served.clone()),
                ModelDelta::ToolCall { id, .. } => folded.calls += usize::from(id.is_some()),
                ModelDelta::Finish {
                    finish_reason,
                    usage,
                } => folded.finish = Some((finish_reason.as_str().to_owned(), *usage)),
                _ => {}
            }
        }
        folded
    }

    async fn streamed(chunks: &[&str]) -> Vec<ModelDelta> {
        let (base_url, _server) = serve_once(sse(chunks)).await;
        let provider = served(&base_url);
        let wire = provider.encode(&request()).expect("encodes");
        collect(provider, wire).await
    }

    /// Both modes, folded, asserted equal, and the shared result returned.
    async fn both(whole: &str, chunks: &[&str]) -> Folded {
        let whole = fold(&decode_body(whole.as_bytes()).expect("the whole body decodes"));
        let streamed = fold(&streamed(chunks).await);
        assert_eq!(whole, streamed, "a stream and a whole body must agree");
        whole
    }

    fn reasoning_tokens_of(usage: &str) -> Option<u64> {
        usage_of(usage).reasoning_tokens
    }

    #[test]
    fn reasoning_tokens_are_read_from_the_completion_details_and_not_added_to_the_output() {
        let usage = usage_of(
            r#"{"prompt_tokens":10,"completion_tokens":50,
                "completion_tokens_details":{"reasoning_tokens":30}}"#,
        );
        assert_eq!(usage.reasoning_tokens, Some(30));
        assert_eq!(usage.output_tokens, 50, "the thought is already in the 50");
    }

    #[test]
    fn a_reply_that_reports_no_reasoning_tokens_leaves_the_count_absent() {
        assert_eq!(
            reasoning_tokens_of(r#"{"prompt_tokens":1,"completion_tokens":2}"#),
            None
        );
        assert_eq!(
            reasoning_tokens_of(
                r#"{"prompt_tokens":1,"completion_tokens":2,"completion_tokens_details":{}}"#
            ),
            None
        );
        assert_eq!(
            reasoning_tokens_of(
                r#"{"prompt_tokens":1,"completion_tokens":2,
                    "completion_tokens_details":{"reasoning_tokens":null}}"#
            ),
            None
        );
    }

    #[test]
    fn a_reported_zero_reasoning_tokens_is_a_report() {
        assert_eq!(
            reasoning_tokens_of(
                r#"{"prompt_tokens":1,"completion_tokens":2,
                    "completion_tokens_details":{"reasoning_tokens":0}}"#
            ),
            Some(0)
        );
    }

    #[tokio::test]
    async fn reasoning_tokens_reach_the_finish_of_a_stream_and_of_a_whole_body() {
        let usage = r#""usage":{"prompt_tokens":4,"completion_tokens":9,"completion_tokens_details":{"reasoning_tokens":6}}"#;
        let whole = format!(
            r#"{{"choices":[{{"message":{{"content":"hi"}},"finish_reason":"stop"}}],{usage}}}"#
        );
        let chunks = [
            r#"{"choices":[{"delta":{"content":"hi"}}]}"#.to_owned(),
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#.to_owned(),
            format!(r#"{{"choices":[],{usage}}}"#),
        ];
        let chunks: Vec<&str> = chunks.iter().map(String::as_str).collect();
        let folded = both(&whole, &chunks).await;
        let (_, usage) = folded.finish.expect("a finish");
        assert_eq!(usage.reasoning_tokens, Some(6));
    }

    /// The served fields and the ending of one reply, whole and streamed.
    async fn labelled(model: &str, fingerprint: &str, tier: &str, ending: &str) -> Folded {
        let envelope = serde_json::json!({
            "model": model,
            "system_fingerprint": fingerprint,
            "service_tier": tier,
        });
        let with = |choices: Value| {
            let mut body = envelope.clone();
            body["choices"] = choices;
            body.to_string()
        };
        let whole = with(serde_json::json!([
            {"message": {"content": "hi"}, "finish_reason": ending}
        ]));
        let chunks = [
            with(serde_json::json!([{"delta": {"content": "hi"}}])),
            with(serde_json::json!([{"delta": {}, "finish_reason": ending}])),
        ];
        let chunks: Vec<&str> = chunks.iter().map(String::as_str).collect();
        both(&whole, &chunks).await
    }

    /// What an endpoint calls itself is printed on a terminal and written to
    /// the log, so control characters go and the length is bounded, and a
    /// known ending still matches what it was.
    #[tokio::test]
    async fn names_an_endpoint_reports_lose_control_characters_and_are_bounded() {
        let long = "é".repeat(400);
        let folded = labelled(
            "gpt\u{1b}[31m-5\r\n",
            &long,
            "de\u{7}fault\u{0}",
            "content\u{8}_filter",
        )
        .await;

        let served = folded.served.expect("the reply names what served it");
        assert_eq!(served.model.as_deref(), Some("gpt[31m-5"));
        assert_eq!(served.system_fingerprint, Some("é".repeat(256)));
        assert_eq!(served.service_tier.as_deref(), Some("default"));
        assert_eq!(folded.finish.expect("a finish").0, "content_filter");
    }

    #[tokio::test]
    async fn a_name_at_the_bound_is_kept_whole_and_one_of_only_controls_is_absent() {
        let at_bound = "m".repeat(256);
        let folded = labelled(&at_bound, "\u{1b}\u{7}", "default", "stop").await;

        let served = folded.served.expect("the reply names what served it");
        assert_eq!(served.model, Some(at_bound));
        assert_eq!(served.system_fingerprint, None);
        assert_eq!(folded.finish.expect("a finish").0, "stop");

        let folded = labelled("gpt-5", "fp_1", "default", &"z".repeat(1_000)).await;
        assert_eq!(folded.finish.expect("a finish").0, "z".repeat(256));
    }

    /// A direction override is not a control character, yet a terminal that
    /// honours it draws the rest of the warning backwards.
    #[tokio::test]
    async fn names_an_endpoint_reports_lose_direction_overrides() {
        let folded = labelled(
            "gpt\u{202e}-5\u{2066}x\u{2069}",
            "fp\u{200f}_\u{61c}1",
            "de\u{200e}fault",
            "st\u{202a}op",
        )
        .await;

        let served = folded.served.expect("the reply names what served it");
        assert_eq!(served.model.as_deref(), Some("gpt-5x"));
        assert_eq!(served.system_fingerprint.as_deref(), Some("fp_1"));
        assert_eq!(served.service_tier.as_deref(), Some("default"));
        assert_eq!(folded.finish.expect("a finish").0, "stop");
    }

    #[test]
    fn an_error_envelope_is_cleaned_and_bounded_and_still_read_for_what_it_says() {
        let body = serde_json::json!({"error": {
            "type": "insufficient\u{1b}_quota",
            "code": "context_length_exceeded\u{0}",
            "param": "p".repeat(400),
        }});

        let error = api_error_of(&body.to_string(), &test_secrets()).expect("the envelope is read");

        assert_eq!(error.kind.as_deref(), Some("insufficient_quota"));
        assert_eq!(error.code.as_deref(), Some("context_length_exceeded"));
        assert_eq!(error.param, Some("p".repeat(256)));
        assert_eq!(
            api_error_of(r#"{"error":{"type":"\u001b"}}"#, &test_secrets()),
            None,
            "a field of only controls says nothing"
        );
    }

    fn finish_of(deltas: &[ModelDelta]) -> &str {
        match deltas.last() {
            Some(ModelDelta::Finish { finish_reason, .. }) => finish_reason.as_str(),
            other => panic!("a reply ends in a finish: {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_refusal_is_the_replys_text_and_ends_it_as_a_refusal() {
        let whole = r#"{"choices":[{"message":{"content":null,"refusal":"I can't help with that."},"finish_reason":"stop"}]}"#;
        let deltas = decode_body(whole.as_bytes()).expect("decodes");
        assert_eq!(
            deltas[0],
            ModelDelta::Text(TextDelta::new("I can't help with that."))
        );
        assert_eq!(finish_of(&deltas), "refusal");

        let chunks = [
            r#"{"choices":[{"delta":{"role":"assistant","content":null,"refusal":"I can't "}}]}"#,
            r#"{"choices":[{"delta":{"refusal":"help with that."}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        ];
        let folded = both(whole, &chunks).await;
        assert_eq!(folded.text, "I can't help with that.");
        assert_eq!(
            folded.finish.map(|(reason, _)| reason).as_deref(),
            Some("refusal")
        );
    }

    #[tokio::test]
    async fn a_null_refusal_on_every_chunk_changes_nothing() {
        let whole =
            r#"{"choices":[{"message":{"content":"hi","refusal":null},"finish_reason":"stop"}]}"#;
        let chunks = [
            r#"{"choices":[{"delta":{"content":"hi","refusal":null}}]}"#,
            r#"{"choices":[{"delta":{"refusal":null},"finish_reason":"stop"}]}"#,
        ];
        let folded = both(whole, &chunks).await;
        assert_eq!(folded.text, "hi");
        assert_eq!(
            folded.finish.map(|(reason, _)| reason).as_deref(),
            Some("stop")
        );
    }

    /// SGLang and older LiteLLM write one for every field that has nothing in it.
    #[tokio::test]
    async fn a_null_where_a_list_or_a_number_belongs_is_nothing() {
        let whole = r#"{"choices":[{"message":{"content":"hi","tool_calls":null},"finish_reason":"stop"}],"usage":{"prompt_tokens":3,"completion_tokens":null}}"#;
        let chunks = [
            r#"{"choices":[{"delta":{"content":"hi","tool_calls":null}}]}"#,
            r#"{"choices":[{"delta":null,"finish_reason":"stop"}]}"#,
            r#"{"choices":null,"usage":{"prompt_tokens":3,"completion_tokens":null}}"#,
        ];
        let folded = both(whole, &chunks).await;
        assert_eq!(folded.text, "hi");
        let (reason, usage) = folded.finish.expect("an ending");
        assert_eq!((reason.as_str(), usage.input_tokens), ("stop", 3));
    }

    #[tokio::test]
    async fn an_empty_id_or_name_later_in_a_call_takes_nothing_back() {
        let chunks = [
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"bash","arguments":""}}]}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"","function":{"name":"","arguments":"{}"}}]}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
        ];
        let deltas = streamed(&chunks).await;
        let said = deltas.iter().filter_map(|delta| match delta {
            ModelDelta::ToolCall { id, name, .. } => Some((id.clone(), name.clone())),
            _ => None,
        });
        assert_eq!(
            said.collect::<Vec<_>>(),
            [
                (Some(CallId::new("c1")), Some("bash".to_owned())),
                (None, None)
            ]
        );
    }

    #[tokio::test]
    async fn an_empty_refusal_is_not_a_refusal() {
        let whole =
            r#"{"choices":[{"message":{"content":"hi","refusal":""},"finish_reason":"stop"}]}"#;
        let chunks = [
            r#"{"choices":[{"delta":{"content":"hi","refusal":""}}]}"#,
            r#"{"choices":[{"delta":{"refusal":""},"finish_reason":"stop"}]}"#,
        ];
        let folded = both(whole, &chunks).await;
        assert_eq!(folded.text, "hi");
        assert_eq!(
            folded.finish.map(|(reason, _)| reason).as_deref(),
            Some("stop")
        );
    }

    #[tokio::test]
    async fn a_refusal_beside_a_tool_call_does_not_end_the_reply_as_a_refusal() {
        let whole = r#"{"choices":[{"message":{"refusal":"no","tool_calls":[{"id":"c1","type":"function","function":{"name":"bash","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}"#;
        let chunks = [
            r#"{"choices":[{"delta":{"refusal":"no"}}]}"#,
            r#"{"choices":[{"delta":{"tool_calls":[{"index":0,"id":"c1","function":{"name":"bash","arguments":"{}"}}]}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"tool_calls"}]}"#,
        ];
        let folded = both(whole, &chunks).await;
        assert_eq!(folded.calls, 1);
        assert_eq!(
            folded.finish.map(|(reason, _)| reason).as_deref(),
            Some("tool_calls")
        );
    }

    #[test]
    fn a_whole_refusal_with_no_ending_named_is_still_a_refusal() {
        let deltas =
            decode_body(br#"{"choices":[{"message":{"refusal":"no"}}]}"#).expect("decodes");
        assert_eq!(finish_of(&deltas), "refusal");
    }

    fn served_by(
        model: Option<&str>,
        fingerprint: Option<&str>,
        tier: Option<&str>,
    ) -> servo_agent_plugin_sdk::ServedBy {
        servo_agent_plugin_sdk::ServedBy::new(
            model.map(str::to_owned),
            fingerprint.map(str::to_owned),
            tier.map(str::to_owned),
        )
    }

    fn served_deltas(deltas: &[ModelDelta]) -> Vec<&servo_agent_plugin_sdk::ServedBy> {
        deltas
            .iter()
            .filter_map(|delta| match delta {
                ModelDelta::Served(served) => Some(served),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn the_served_by_record_comes_once_right_before_the_finish() {
        let whole = r#"{"model":"gpt-5-2025-08-07","system_fingerprint":"fp_1","service_tier":"default","choices":[{"message":{"content":"hi"},"finish_reason":"stop"}]}"#;
        let deltas = decode_body(whole.as_bytes()).expect("decodes");
        let at = deltas.len() - 2;
        assert_eq!(
            deltas[at],
            ModelDelta::Served(served_by(
                Some("gpt-5-2025-08-07"),
                Some("fp_1"),
                Some("default")
            ))
        );
        assert_eq!(served_deltas(&deltas).len(), 1);

        let streamed = streamed(&[
            r#"{"model":"gpt-5-2025-08-07","system_fingerprint":"fp_1","service_tier":"default","choices":[{"delta":{"content":"hi"}}]}"#,
            r#"{"model":"gpt-5-2025-08-07","system_fingerprint":"fp_1","service_tier":"default","choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        ])
        .await;
        assert_eq!(served_deltas(&streamed).len(), 1, "{streamed:?}");
        assert!(
            matches!(streamed[streamed.len() - 2], ModelDelta::Served(_)),
            "{streamed:?}"
        );
        assert_eq!(fold(&streamed), fold(&deltas));
    }

    #[tokio::test]
    async fn a_partial_served_record_carries_only_what_was_said() {
        let whole =
            r#"{"model":"m","choices":[{"message":{"content":"hi"},"finish_reason":"stop"}]}"#;
        let chunks = [
            r#"{"model":"m","choices":[{"delta":{"content":"hi"}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        ];
        let folded = both(whole, &chunks).await;
        assert_eq!(folded.served, Some(served_by(Some("m"), None, None)));
    }

    #[tokio::test]
    async fn a_reply_that_names_nothing_has_no_served_record() {
        let whole = r#"{"choices":[{"message":{"content":"hi"},"finish_reason":"stop"}]}"#;
        let chunks = [
            r#"{"model":null,"system_fingerprint":"","choices":[{"delta":{"content":"hi"}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        ];
        let folded = both(whole, &chunks).await;
        assert_eq!(folded.served, None);
        assert!(served_deltas(&decode_body(whole.as_bytes()).unwrap()).is_empty());
    }

    /// A gateway can say the model on the first chunk, the fingerprint on a
    /// later one, and the tier only on the usage chunk after the ending.
    #[tokio::test]
    async fn served_fields_gathered_from_different_chunks_are_one_record() {
        let whole = r#"{"model":"m-2","system_fingerprint":"fp_2","service_tier":"flex","choices":[{"message":{"content":"hi"},"finish_reason":"stop"}]}"#;
        let chunks = [
            r#"{"model":"m-1","choices":[{"delta":{"content":"hi"}}]}"#,
            r#"{"model":"m-2","system_fingerprint":"fp_2","choices":[{"delta":{},"finish_reason":"stop"}]}"#,
            r#"{"model":"","choices":[],"service_tier":"flex","usage":{"prompt_tokens":1,"completion_tokens":1}}"#,
        ];
        let streamed = streamed(&chunks).await;
        assert_eq!(
            served_deltas(&streamed),
            vec![&served_by(Some("m-2"), Some("fp_2"), Some("flex"))],
            "the latest non-empty value of each field wins: {streamed:?}"
        );
        let whole = fold(&decode_body(whole.as_bytes()).unwrap());
        assert_eq!(whole.served, fold(&streamed).served);
    }

    #[tokio::test]
    async fn a_usage_only_trailing_chunk_can_carry_the_model() {
        let chunks = [
            r#"{"choices":[{"delta":{"content":"hi"}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
            r#"{"model":"late","choices":[],"usage":{"prompt_tokens":3,"completion_tokens":1}}"#,
        ];
        let streamed = streamed(&chunks).await;
        let folded = fold(&streamed);
        assert_eq!(folded.served, Some(served_by(Some("late"), None, None)));
        assert_eq!(folded.finish.map(|(_, usage)| usage.input_tokens), Some(3));
        assert!(matches!(
            streamed[streamed.len() - 2],
            ModelDelta::Served(_)
        ));
    }

    fn text_entry(text: &str, signature: Value) -> Value {
        json!({"type": "reasoning.text", "text": text, "signature": signature, "format": "unknown", "index": 0})
    }

    fn thought_of(deltas: &[ModelDelta]) -> String {
        deltas
            .iter()
            .filter_map(|delta| match delta {
                ModelDelta::Reasoning(ReasoningDelta { text, .. }) => Some(text.as_str()),
                _ => None,
            })
            .collect()
    }

    #[tokio::test]
    async fn the_reasoning_spelling_is_read_when_reasoning_content_is_absent() {
        let whole = r#"{"choices":[{"message":{"reasoning":"counting","content":"three"},"finish_reason":"stop"}]}"#;
        let chunks = [
            r#"{"choices":[{"delta":{"reasoning":"coun"}}]}"#,
            r#"{"choices":[{"delta":{"reasoning":"ting","content":"three"}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        ];
        let folded = both(whole, &chunks).await;
        assert_eq!(folded.reasoning, "counting");
        assert_eq!(folded.text, "three");
        assert_eq!(folded.details, None);
    }

    #[tokio::test]
    async fn reasoning_content_wins_where_a_reply_carries_both_spellings() {
        let whole = r#"{"choices":[{"message":{"reasoning_content":"the first","reasoning":"the second"},"finish_reason":"stop"}]}"#;
        let chunks = [
            r#"{"choices":[{"delta":{"reasoning_content":"the first","reasoning":"the second"}}]}"#,
            r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
        ];
        let folded = both(whole, &chunks).await;
        assert_eq!(folded.reasoning, "the first");
    }

    /// An empty `reasoning_content` beside a real `reasoning` is the endpoint
    /// that fills in one spelling and leaves the other blank.
    #[test]
    fn an_empty_reasoning_content_does_not_hide_the_reasoning_beside_it() {
        let whole = br#"{"choices":[{"message":{"reasoning_content":"","reasoning":"kept"}}]}"#;
        assert_eq!(thought_of(&decode_body(whole).expect("decodes")), "kept");
    }

    /// The field each piece of thought says it arrived in.
    fn fields_of(deltas: &[ModelDelta]) -> Vec<Option<servo_agent_plugin_sdk::ReasoningField>> {
        deltas
            .iter()
            .filter_map(|delta| match delta {
                ModelDelta::Reasoning(ReasoningDelta { text, field, .. }) if !text.is_empty() => {
                    Some(*field)
                }
                _ => None,
            })
            .collect()
    }

    /// Which field a thought arrived in decides whether it goes back, so it
    /// travels with the text, streamed or whole.
    #[tokio::test]
    async fn a_thought_says_when_it_arrived_as_reasoning() {
        use servo_agent_plugin_sdk::ReasoningField;
        for (spelling, field) in [
            ("reasoning", Some(ReasoningField::Reasoning)),
            ("reasoning_content", None),
        ] {
            let whole = json!({"choices": [{
                "message": {spelling: "counting", "content": "three"},
                "finish_reason": "stop"}]})
            .to_string();
            let chunk = |delta: Value| json!({"choices": [{"delta": delta}]}).to_string();
            let chunks = [
                chunk(json!({spelling: "coun"})),
                chunk(json!({spelling: "ting", "content": "three"})),
                json!({"choices": [{"delta": {}, "finish_reason": "stop"}]}).to_string(),
            ];
            let chunks: Vec<&str> = chunks.iter().map(String::as_str).collect();

            let decoded = decode_body(whole.as_bytes()).expect("decodes");
            assert_eq!(fields_of(&decoded), [field], "{spelling}, whole");
            assert_eq!(
                fields_of(&streamed(&chunks).await),
                [field, field],
                "{spelling}, streamed"
            );
        }

        let both = br#"{"choices":[{"message":{"reasoning_content":"a","reasoning":"b"}}]}"#;
        assert_eq!(fields_of(&decode_body(both).expect("decodes")), [None]);
    }

    #[tokio::test]
    async fn details_streamed_in_pieces_equal_the_details_of_a_whole_reply() {
        let sealed = json!({"type": "reasoning.encrypted", "data": "AAAA", "id": "rs_1", "format": "openai-responses-v1", "index": 1});
        let summary = json!({"type": "reasoning.summary", "summary": "weighed it", "index": 2});
        let whole = json!({"choices": [{"message": {
            "reasoning": "step one, step two",
            "reasoning_details": [
                text_entry("step one, step two", json!("sig-1")),
                sealed, summary,
            ],
            "content": "ok"}, "finish_reason": "stop"}]})
        .to_string();
        let chunk = |delta: Value| json!({"choices": [{"delta": delta}]}).to_string();
        let chunks = [
            chunk(
                json!({"reasoning": "step one, ", "reasoning_details": [text_entry("step one, ", Value::Null)]}),
            ),
            chunk(
                json!({"reasoning": "step two", "reasoning_details": [text_entry("step two", json!("sig-1"))]}),
            ),
            chunk(json!({"reasoning_details": [
                {"type": "reasoning.encrypted", "data": "AAAA", "id": "rs_1", "format": "openai-responses-v1", "index": 1},
                {"type": "reasoning.summary", "summary": "weighed", "index": 2},
            ]})),
            chunk(
                json!({"reasoning_details": [{"type": "reasoning.summary", "summary": " it", "index": 2}], "content": "ok"}),
            ),
            json!({"choices": [{"delta": {}, "finish_reason": "stop"}]}).to_string(),
        ];
        let chunks: Vec<&str> = chunks.iter().map(String::as_str).collect();
        let folded = both(&whole, &chunks).await;
        let details = folded.details.expect("the details are kept");
        assert_eq!(details.len(), 3, "{details:?}");
        assert_eq!(details[0], text_entry("step one, step two", json!("sig-1")));
        assert_eq!(folded.reasoning, "step one, step two");
    }

    /// A whole body is the endpoint's finished array: two entries in it are
    /// two thoughts, however alike, and merging them would echo back a shape
    /// the endpoint never wrote.
    #[test]
    fn a_whole_bodys_reasoning_entries_are_kept_as_sent() {
        let entries = vec![
            text_entry("a", Value::Null),
            text_entry("b", json!("sig")),
            json!({"type": "reasoning.text", "id": "r2", "text": "c"}),
        ];
        let whole =
            json!({"choices": [{"message": {"reasoning_details": entries.clone()}}]}).to_string();
        let deltas = decode_body(whole.as_bytes()).expect("decodes");
        assert_eq!(fold(&deltas).details, Some(entries));
    }

    #[tokio::test]
    async fn details_with_no_text_are_kept_and_draw_no_thought() {
        let sealed = json!({"type": "reasoning.encrypted", "data": "AAAA", "id": "rs_1", "format": "f", "index": 0});
        let whole = json!({"choices": [{"message": {"content": "ok", "reasoning_details": [sealed.clone()]}, "finish_reason": "stop"}]}).to_string();
        let chunks = [
            json!({"choices": [{"delta": {"reasoning_details": [sealed.clone()]}}]}).to_string(),
            json!({"choices": [{"delta": {"content": "ok"}, "finish_reason": "stop"}]}).to_string(),
        ];
        let chunks: Vec<&str> = chunks.iter().map(String::as_str).collect();
        let folded = both(&whole, &chunks).await;
        assert_eq!(folded.reasoning, "");
        assert_eq!(folded.details, Some(vec![sealed]));
    }

    #[tokio::test]
    async fn empty_null_and_malformed_details_are_not_a_delta() {
        for details in ["null", "[]", r#""text""#, r#"{"type":"reasoning.text"}"#] {
            let whole = format!(
                r#"{{"choices":[{{"message":{{"content":"hi","reasoning_details":{details}}},"finish_reason":"stop"}}]}}"#
            );
            let chunk = format!(
                r#"{{"choices":[{{"delta":{{"content":"hi","reasoning_details":{details}}}}}]}}"#
            );
            let folded = both(
                &whole,
                &[
                    &chunk,
                    r#"{"choices":[{"delta":{},"finish_reason":"stop"}]}"#,
                ],
            )
            .await;
            assert_eq!(folded.details, None, "{details}");
            assert_eq!(folded.text, "hi");
        }
    }

    /// Every knob whose answer servo would discard, with a value that asks for it.
    fn refused_knobs() -> Vec<(&'static str, Value)> {
        vec![
            ("n", json!(2)),
            ("logprobs", json!(true)),
            ("top_logprobs", json!(5)),
            ("modalities", json!(["text", "audio"])),
            ("audio", json!({"voice": "alloy", "format": "wav"})),
            ("web_search_options", json!({})),
        ]
    }

    fn invalid_text<T>(result: Result<T>) -> String {
        match result {
            Err(Error::Invalid(text)) => text,
            Err(other) => panic!("an invalid-request error, not {other}"),
            Ok(_) => panic!("expected the knob to be refused"),
        }
    }

    #[test]
    fn a_knob_whose_answer_is_discarded_is_refused_when_the_provider_is_built() {
        for (key, value) in refused_knobs() {
            let extra = Map::from_iter([(key.to_owned(), value)]);
            let text = invalid_text(ChatCompletions::with_key(
                &endpoint(extra),
                "test-model",
                "sk-test",
            ));
            assert!(text.contains(key), "{key}: {text}");
            assert!(text.contains("remove"), "the hint says what to do: {text}");
        }
    }

    #[test]
    fn a_knob_set_by_the_request_or_a_hook_is_refused_at_encode_time() {
        for (key, value) in refused_knobs() {
            let mut request = request();
            request.params.insert(key.to_owned(), value.clone());
            let text = invalid_text(subject(Map::new()).encode(&request));
            assert!(text.contains(key), "{key}: {text}");

            // Set after the build, which refuses it, to reach the check over
            // the merged body.
            let mut provider = subject(Map::new());
            provider.0.extra_body = Map::from_iter([(key.to_owned(), value)]);
            let text = invalid_text(provider.encode(&self::request()));
            assert!(text.contains(key), "{key}: {text}");
        }
    }

    #[test]
    fn the_hint_says_why_the_answer_would_be_lost() {
        let text = invalid_text(ChatCompletions::with_key(
            &endpoint(Map::from_iter([("n".to_owned(), json!(3))])),
            "test-model",
            "sk-test",
        ));
        assert!(text.contains("one answer"), "{text}");
        let text = invalid_text(ChatCompletions::with_key(
            &endpoint(Map::from_iter([("logprobs".to_owned(), json!(true))])),
            "test-model",
            "sk-test",
        ));
        assert!(text.contains("discard"), "{text}");
    }

    #[test]
    fn one_answer_and_no_log_probabilities_are_accepted() {
        for extra in [
            Map::from_iter([("n".to_owned(), json!(1))]),
            Map::from_iter([("logprobs".to_owned(), json!(false))]),
            Map::from_iter([
                ("n".to_owned(), json!(1)),
                ("logprobs".to_owned(), json!(false)),
                ("top_logprobs".to_owned(), Value::Null),
                ("temperature".to_owned(), json!(0.2)),
            ]),
        ] {
            ChatCompletions::with_key(&endpoint(extra), "test-model", "sk-test")
                .expect("a harmless knob builds")
                .encode(&request())
                .expect("and encodes");
        }
    }

    /// A refusal that the endpoint cut short, or that its filter produced, is
    /// still that ending: the refusal name is for the plain `stop`.
    #[tokio::test]
    async fn a_length_or_content_filter_ending_is_kept_as_the_endpoint_said() {
        for ending in ["length", "content_filter"] {
            let whole = format!(
                r#"{{"choices":[{{"message":{{"refusal":"no"}},"finish_reason":"{ending}"}}]}}"#
            );
            let delta = r#"{"choices":[{"delta":{"refusal":"no"}}]}"#;
            let last = format!(r#"{{"choices":[{{"delta":{{}},"finish_reason":"{ending}"}}]}}"#);
            let folded = both(&whole, &[delta, &last]).await;
            assert_eq!(
                folded.finish.map(|(reason, _)| reason).as_deref(),
                Some(ending)
            );
        }
    }
}

/// Version 4 is frozen: a log written under it is re-encoded by it on replay,
/// so what it says for each content kind must not drift.
mod replayed_version_four {
    use super::*;
    use servo_agent_plugin_sdk::{Dialect, ReasoningEcho, SystemRole};

    fn at_four(req: &ModelRequest) -> std::result::Result<Value, String> {
        match encode_body_at(4, "test-model", &Map::new(), req) {
            Ok(wire) => Ok(serde_json::from_slice(&wire.body).expect("json")),
            Err(EncodeError::Encode(error)) => Err(error.to_string()),
            Err(EncodeError::UnsupportedVersion(version)) => {
                panic!("version {version} is supported")
            }
        }
    }

    fn saying(message: Message, dialect: Dialect) -> Value {
        let mut req = request();
        req.messages = vec![message];
        req.dialect = dialect;
        at_four(&req).expect("encodes")["messages"][1].clone()
    }

    fn thought() -> Message {
        Message::Assistant {
            blocks: vec![
                servo_agent_plugin_sdk::AssistantBlock::reasoning("hmm", None),
                servo_agent_plugin_sdk::AssistantBlock::text("three"),
            ],
            name: Some("reviewer".to_owned()),
            reasoning_details: Some(vec![json!({"type": "reasoning.text"})]),
            reasoning_field: None,
        }
    }

    #[test]
    fn each_reasoning_echo_shape_is_replayed_under_its_own_key() {
        for (echo, key, value) in [
            (
                ReasoningEcho::ReasoningContent,
                "reasoning_content",
                json!("hmm"),
            ),
            (ReasoningEcho::Reasoning, "reasoning", json!("hmm")),
            (
                ReasoningEcho::ReasoningDetails,
                "reasoning_details",
                json!([{"type": "reasoning.text"}]),
            ),
        ] {
            let wire = saying(thought(), Dialect::default().with_reasoning_echo(echo));
            assert_eq!(wire[key], value, "{echo:?}: {wire}");
            assert_eq!(wire["content"], "three");
            assert_eq!(wire["name"], "reviewer");
        }
        let silent = saying(
            thought(),
            Dialect::default().with_reasoning_echo(ReasoningEcho::None),
        );
        for key in ["reasoning_content", "reasoning", "reasoning_details"] {
            assert!(silent.get(key).is_none(), "{silent}");
        }
    }

    #[test]
    fn a_developer_message_keeps_its_role_and_a_null_response_format_is_dropped() {
        let mut req = request();
        req.messages = vec![Message::Developer {
            content: "be terse".to_owned(),
        }];
        req.dialect = Dialect::default().with_system_role(SystemRole::Developer);
        req.params.insert("response_format".to_owned(), Value::Null);
        req.params.insert("stream".to_owned(), json!(false));

        let body = at_four(&req).expect("encodes");

        assert_eq!(body["messages"][0]["role"], "developer");
        assert_eq!(body["messages"][1]["role"], "developer");
        assert!(body.get("response_format").is_none(), "{body}");
        assert!(body.get("stream_options").is_none(), "{body}");
        assert!(body.get("reasoning_effort").is_none(), "{body}");
    }

    #[test]
    fn attachments_go_over_by_kind_and_unsendable_ones_are_refused() {
        let audio = |media_type: &str| ContentPart::Audio {
            media_type: media_type.to_owned(),
            blob: BlobRef::new("sha256:a"),
            name: "memo".to_owned(),
        };
        let document = |media_type: &str| ContentPart::Document {
            media_type: media_type.to_owned(),
            blob: BlobRef::new("sha256:a"),
            name: "doc".to_owned(),
        };
        let encode = |part: ContentPart| {
            at_four(&attached_request(vec![part], &[("sha256:a", b"bytes")]))
                .map(|body| body["messages"][1]["content"][0].clone())
        };

        assert_eq!(
            encode(audio("audio/mp3")).expect("mp3")["input_audio"]["format"],
            "mp3"
        );
        assert_eq!(
            encode(audio("audio/x-wav")).expect("wav")["input_audio"]["format"],
            "wav"
        );
        assert_eq!(
            encode(document("application/pdf")).expect("pdf")["file"]["filename"],
            "doc"
        );
        let refused = encode(audio("audio/ogg")).expect_err("ogg");
        assert!(refused.contains("audio/ogg"), "{refused}");
        let refused = encode(document("text/html")).expect_err("html");
        assert!(refused.contains("text/html documents"), "{refused}");
        let missing = at_four(&attached_request(vec![audio("audio/wav")], &[]))
            .expect_err("no bytes supplied");
        assert!(missing.contains("sha256:a"), "{missing}");
    }
}

#[tokio::test]
async fn a_reply_body_that_stalls_past_the_request_timeout_is_a_retryable_timeout() {
    let head = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: 500\r\n\r\n";
    let (base_url, server) = hanging_response(head.to_owned(), Some(b"{".to_vec())).await;
    let mut provider = served(&base_url);
    provider.0.timeouts = short_timeouts();
    let mut req = request();
    req.params.insert("stream".to_owned(), json!(false));
    let wire = provider.encode(&req).expect("encodes");

    let error = match provider.send(wire, CancellationToken::new()).await {
        Err(error) => error,
        Ok(mut stream) => loop {
            match futures::StreamExt::next(&mut stream).await {
                Some(Err(error)) => break error,
                Some(Ok(_)) => continue,
                None => panic!("the stalled body ended without an error"),
            }
        },
    };

    assert!(matches!(error, Error::Timeout(_)), "{error:?}");
    assert!(error.is_retryable());
    server.abort();
}

#[test]
fn an_error_of_any_kind_is_cleared_of_the_endpoint_key_before_it_leaves() {
    let secrets = test_secrets();
    let leak = || "rejected sk-test".to_owned();
    for error in [
        Error::Connect(leak()),
        Error::Timeout(leak()),
        Error::Stream(leak()),
        Error::Decode(leak()),
        Error::Process(leak()),
        Error::Invalid(leak()),
        Error::Reentrant(leak()),
        Error::Locked(leak()),
        Error::Other(leak()),
        Error::Secret {
            problem: leak(),
            hint: leak(),
        },
        Error::Plugin {
            plugin: "p".to_owned(),
            point: Some(leak()),
            message: leak(),
        },
    ] {
        let kind = std::mem::discriminant(&error);
        let cleaned = redact_error(error, &secrets);
        assert_eq!(std::mem::discriminant(&cleaned), kind, "{cleaned:?}");
        let text = format!("{cleaned:?}");
        assert!(!text.contains("sk-test"), "{text}");
    }
}

async fn refused(response: String) -> Error {
    let (base_url, _server) = serve_once(response).await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    expect_error(
        provider
            .send(wire, CancellationToken::new())
            .await
            .map(drop),
    )
}

#[tokio::test]
async fn only_the_start_of_a_long_error_body_is_read() {
    // The endpoint announces far more than it sends, so reading to the end fails.
    let sent = "x".repeat((1 << 20) + 1);
    let error = refused(format!(
        "HTTP/1.1 400 Bad Request\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{sent}",
        64 << 20
    ))
    .await;

    assert!(
        matches!(error, Error::Status { status: 400, .. }),
        "{error}"
    );
}

#[tokio::test]
async fn a_whole_reply_longer_than_servo_reads_is_refused() {
    let body = format!(
        r#"{{"choices":[{{"message":{{"content":"{}"}},"finish_reason":"stop"}}]}}"#,
        "x".repeat(16 << 20)
    );
    let (base_url, _server) = serve_once(post(&body)).await;
    let provider = served(&base_url);
    let mut unstreamed = request();
    unstreamed.params.insert("stream".to_owned(), json!(false));
    let wanted = provider.encode(&unstreamed).expect("encodes");

    let error = expect_error(
        provider
            .send(wanted, CancellationToken::new())
            .await
            .map(drop),
    );

    assert!(error.to_string().contains("longer than"), "{error}");
    assert!(!error.is_retryable(), "{error}");
}

#[tokio::test]
async fn a_stream_that_never_stops_sending_is_cut() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let base_url = format!("http://{}", listener.local_addr().expect("has an address"));
    tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accepts");
        let mut asked = [0_u8; 4_096];
        let _ = socket.read(&mut asked).await;
        let head = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\n\r\n";
        let _ = socket.write_all(head.as_bytes()).await;
        // Comments, which decode to nothing, a little past the limit.
        let comment = format!(": {}\n\n", "x".repeat(32 << 10));
        for _ in 0..=(257 << 20) / comment.len() {
            if socket.write_all(comment.as_bytes()).await.is_err() {
                return;
            }
        }
        let _ = socket.write_all(b"data: [DONE]\n\n").await;
    });
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");

    let error = expect_error(
        futures::StreamExt::next(&mut stream)
            .await
            .expect("an outcome"),
    );

    assert!(error.to_string().contains("sent more than"), "{error}");
}

#[tokio::test]
async fn an_error_message_is_redacted_without_its_control_characters() {
    let body = r#"{"error":{"message":"bad key sk-\u0007te\u200est"}}"#;
    let error = refused(format!(
        "HTTP/1.1 401 Unauthorized\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    ))
    .await;

    let shown: String = error
        .to_string()
        .chars()
        .filter(|c| !c.is_control() && *c != '\u{200e}')
        .collect();
    assert!(shown.contains("bad key"), "{shown}");
    assert!(!shown.contains("sk-test"), "{shown}");
}

/// What a request for a stream gives when the endpoint answers it with `body`.
async fn answered_with(body: &str) -> (Vec<ModelDelta>, Option<Error>) {
    let (base_url, _server) = serve_once(format!(
        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    ))
    .await;
    let provider = served(&base_url);
    let wire = provider.encode(&request()).expect("encodes");
    let mut stream = provider
        .send(wire, CancellationToken::new())
        .await
        .expect("sends");
    let mut deltas = Vec::new();
    while let Some(item) = futures::StreamExt::next(&mut stream).await {
        match item {
            Ok(delta) => deltas.push(delta),
            Err(error) => return (deltas, Some(error)),
        }
    }
    (deltas, None)
}

#[tokio::test]
async fn a_whole_reply_in_place_of_a_stream_is_read() {
    let body =
        "\n{\"choices\":[{\"message\":{\"content\":\"hi\"},\n\n\"finish_reason\":\"stop\"}]}";
    let (deltas, error) = answered_with(body).await;
    assert!(error.is_none(), "{error:?}");
    assert_eq!(deltas[0], ModelDelta::Text(TextDelta::new("hi")));
    assert!(
        matches!(&deltas[1], ModelDelta::Finish { .. }),
        "{deltas:?}"
    );
}

#[tokio::test]
async fn an_answer_that_is_no_stream_is_shown_and_not_asked_for_again() {
    for (body, said) in [
        (
            r#"{"error":{"message":"model not available","code":"model_not_found"}}"#,
            "model not available",
        ),
        (r#"{"detail": "no such route"}"#, "no such route"),
        ("<html>\n\n<p>Sign in to the proxy</p></html>", "<html>"),
        ("upstream: unavailable", "upstream: unavailable"),
    ] {
        let (deltas, error) = answered_with(body).await;
        let error = error.expect("no reply");
        assert!(deltas.is_empty(), "{deltas:?}");
        assert!(error.to_string().contains(said), "{error}");
        assert!(!error.is_retryable(), "{error}");
    }
}

/// The same cut is the same failure wherever in an event it falls.
#[tokio::test]
async fn a_stream_that_ends_inside_an_event_is_a_broken_stream() {
    for body in [
        "",
        ": waiting\n\n",
        "da",
        "data: {\"choices\":[{\"del",
        "data: {\"choices\":[]}\n\ndata: [DO",
    ] {
        let (_, error) = answered_with(body).await;
        let error = error.expect("no reply");
        assert!(error.is_retryable(), "{body}: {error}");
        assert!(
            error.to_string().contains("without a completion signal"),
            "{body}: {error}"
        );
    }
}
