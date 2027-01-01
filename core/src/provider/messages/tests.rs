use std::collections::BTreeMap;

use futures::StreamExt as _;
use serde_json::json;
use servo_agent_plugin_sdk::{
    FinishReason, Media, Message, ProviderEndpoint, ProviderFactory as _, TextDelta,
};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use super::*;
use crate::config::Endpoint;
use crate::config::KeySource;
use crate::provider::MessagesFactory;
use crate::provider::api::HttpProvider;
use servo_agent_plugin_sdk::{ModelDelta, ModelRequest, Provider as _, Result, WireRequest};
use tokio_util::sync::CancellationToken;

fn endpoint(base_url: &str, extra_body: Value) -> Endpoint {
    Endpoint {
        api: MESSAGES_API.to_owned(),
        base_url: base_url.to_owned(),
        key: KeySource::Env("SERVO_TEST_KEY".to_owned()),
        extra_body: extra_body.as_object().expect("an object").clone(),
        headers: BTreeMap::from([("anthropic-beta".to_owned(), "some-beta".to_owned())]),
    }
}

fn subject(base_url: &str) -> HttpProvider {
    provider(&endpoint(base_url, json!({})), "claude-opus-5-6", "sk-test").expect("builds")
}

fn request(params: Value) -> ModelRequest {
    ModelRequest::new(
        "You are servo.".to_owned(),
        vec![Message::user("hi")],
        Vec::new(),
        params.as_object().expect("an object").clone(),
        None,
        false,
        Media::default(),
    )
}

/// Answer one request with `status` and `body`, and hand back what was asked.
async fn serve_once(
    status: &str,
    media_type: &str,
    body: String,
) -> (String, tokio::task::JoinHandle<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let address = listener.local_addr().expect("has an address");
    let response = format!(
        "HTTP/1.1 {status}\r\ncontent-type: {media_type}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    let handle = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.expect("accepts");
        let mut request = Vec::new();
        // The body is JSON and is sent whole, so it has arrived once it closes.
        while !request.ends_with(b"}") {
            let mut chunk = [0_u8; 4_096];
            let read = socket.read(&mut chunk).await.expect("reads");
            assert_ne!(read, 0, "the request broke off");
            request.extend_from_slice(&chunk[..read]);
        }
        socket.write_all(response.as_bytes()).await.expect("writes");
        String::from_utf8_lossy(&request).into_owned()
    });
    (format!("http://{address}/v1"), handle)
}

async fn send(provider: &HttpProvider) -> Result<Vec<Result<ModelDelta>>> {
    let wire = provider.encode(&request(json!({}))).expect("encodes");
    let stream = provider.send(wire, CancellationToken::new()).await?;
    Ok(stream.collect().await)
}

#[tokio::test]
async fn a_request_carries_the_apis_headers_and_its_reply_becomes_deltas() {
    let events = [
        json!({"type": "message_start", "message": {"model": "m", "usage": {"input_tokens": 3}}}),
        json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": "hey"}}),
        json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": 1}}),
        json!({"type": "message_stop"}),
    ];
    let body = events
        .iter()
        .map(|event| {
            format!(
                "event: {}\ndata: {event}\n\n",
                event["type"].as_str().unwrap()
            )
        })
        .collect();
    let (base_url, server) = serve_once("200 OK", "text/event-stream", body).await;
    let deltas: Vec<_> = send(&subject(&base_url))
        .await
        .expect("sends")
        .into_iter()
        .collect::<Result<_>>()
        .expect("no error");
    assert_eq!(
        deltas[1],
        ModelDelta::Text(TextDelta::new("hey").with_block(Some(0)))
    );
    assert!(
        matches!(deltas.last(), Some(ModelDelta::Finish { finish_reason, .. })
        if finish_reason.as_str() == FinishReason::STOP)
    );
    let asked = server.await.expect("served").to_lowercase();
    assert!(asked.starts_with("post /v1/messages http/1.1"), "{asked}");
    for header in [
        "x-api-key: sk-test",
        "anthropic-version: 2026-10-21",
        "anthropic-beta: some-beta",
        "content-type: application/json",
        "accept: text/event-stream",
    ] {
        assert!(asked.contains(header), "{header} in {asked}");
    }
    assert!(!asked.contains("authorization:"), "{asked}");
}

#[tokio::test]
async fn a_rejected_signature_is_an_error_the_loop_can_recognize() {
    let body = json!({"type": "error", "error": {
        "type": "invalid_request_error",
        "message": "messages.1.content.0: Invalid `signature` in `thinking` block. key sk-test"
    }});
    let (base_url, _server) =
        serve_once("400 Bad Request", "application/json", body.to_string()).await;
    let error = send(&subject(&base_url)).await.expect_err("refused");
    assert!(error.is_thinking_rejected(), "{error:?}");
    assert!(!error.is_retryable());
    assert!(!error.to_string().contains("sk-test"), "{error}");
}

#[tokio::test]
async fn an_overloaded_api_is_tried_again() {
    let body = json!({"type": "error", "error": {"type": "overloaded_error", "message": "busy"}});
    let (base_url, _server) =
        serve_once("529 Overloaded", "application/json", body.to_string()).await;
    let error = send(&subject(&base_url)).await.expect_err("refused");
    assert_eq!(error.status(), Some(529));
    assert!(error.is_retryable());
}

#[test]
fn a_parameter_the_api_does_not_have_is_refused_wherever_it_is_set() {
    for key in ["seed", "temperature", "top_k", "top_p"] {
        let error = subject("http://127.0.0.1:1")
            .encode(&request(json!({key: 1})))
            .expect_err("refused");
        assert!(error.to_string().contains(key), "{error}");
        let error =
            provider(&endpoint("http://h", json!({key: 1})), "m", "k").expect_err("refused");
        assert!(error.to_string().contains(key), "{error}");
        subject("http://127.0.0.1:1")
            .encode(&request(json!({key: null})))
            .expect("null is unset");
    }
}

#[test]
fn a_setting_the_api_cannot_honor_is_refused() {
    for (params, says) in [
        (
            json!({"response_format": {"type": "json_object"}}),
            "json_schema",
        ),
        (json!({"tool_choice": "maybe"}), "tool_choice"),
        (json!({"max_completion_tokens": 0}), "max_completion_tokens"),
    ] {
        let error = subject("http://127.0.0.1:1")
            .encode(&request(params))
            .expect_err("refused");
        assert!(error.to_string().contains(says), "{error}");
    }
}

/// Encode a request with a tool for `model`, asked for with `params` and `extra_body`.
fn encode_with_tool(model: &str, params: Value, extra_body: Value) -> Result<WireRequest> {
    let mut request = request(params);
    request.tools = servo_agent_plugin_sdk::ToolDefinition::bash();
    provider(&endpoint("http://h", extra_body), model, "k")
        .expect("builds")
        .encode(&request)
}

#[test]
fn a_forced_tool_call_is_refused_for_a_model_that_rejects_it() {
    for model in [
        "claude-opus-5-5",
        "claude-opus-5-6",
        "claude-sonnet-5-5-20261001",
        "claude-sonnet-5-6",
        "claude-fable-5-1",
        "claude-fable-5-2",
        "claude-mythos-5-1",
        "claude-mythos-5-2",
        "claude-opus-6",
        "anthropic/claude-opus-5.6",
        "anthropic.claude-sonnet-5-6-v1:0",
        "Claude-Opus-5-6",
    ] {
        for forced in [
            json!("required"),
            json!({"type": "function", "function": {"name": "bash"}}),
            json!({"type": "any"}),
            json!({"type": "tool", "name": "bash"}),
        ] {
            let params = json!({"tool_choice": forced});
            let error = encode_with_tool(model, params.clone(), json!({})).expect_err("refused");
            let said = error.to_string();
            assert!(!error.is_retryable());
            for part in [model, "tool_choice", "\"auto\""] {
                assert!(said.contains(part), "{part}: {said}");
            }
            encode_with_tool(model, json!({}), params).expect_err("refused in extra_body");
        }
    }
}

#[test]
fn a_forced_tool_call_is_sent_to_a_model_that_takes_it() {
    for model in [
        "claude-opus-5",
        "claude-opus-5-20260401",
        "claude-opus-4-8",
        "claude-sonnet-5",
        "claude-fable-5",
        "claude-mythos-5",
        "claude-mythos-preview",
        "claude-haiku-5-5",
        "claude-haiku-4-5-20251001",
        "claude-3-5-sonnet-20241022",
        "claude-opus-latest",
        "MiniMax-M3",
    ] {
        let wire = encode_with_tool(model, json!({"tool_choice": "required"}), json!({}))
            .expect("encodes");
        let body: Value = serde_json::from_slice(&wire.body).expect("json");
        assert_eq!(body["tool_choice"], json!({"type": "any"}), "{model}");
    }
}

#[test]
fn a_tool_choice_that_forces_nothing_is_sent_to_every_model() {
    let model = "claude-opus-5-6";
    for choice in [
        json!("auto"),
        json!("none"),
        json!({"type": "auto"}),
        json!(null),
    ] {
        let params = json!({"tool_choice": choice});
        encode_with_tool(model, params.clone(), json!({})).expect("encodes");
        encode_with_tool(model, json!({}), params).expect("encodes");
    }
    // The setting wins over the endpoint's, so nothing forced is sent.
    let forced = json!({"tool_choice": {"type": "any"}});
    encode_with_tool(model, json!({"tool_choice": "auto"}), forced).expect("encodes");
    // Without a tool the setting is not sent, so there is nothing to refuse.
    provider(&endpoint("http://h", json!({})), model, "k")
        .expect("builds")
        .encode(&request(json!({"tool_choice": "required"})))
        .expect("encodes");
}

#[test]
fn printing_the_provider_shows_no_credential() {
    let mut endpoint = endpoint(
        "https://user:hunter2@host/v1",
        json!({"metadata": "private"}),
    );
    endpoint
        .headers
        .insert("x-team".to_owned(), "team-token".to_owned());
    let provider = provider(&endpoint, "m", "sk-test").expect("builds");
    let printed = format!("{provider:?}");
    for secret in ["sk-test", "hunter2", "private", "team-token"] {
        assert!(!printed.contains(secret), "{printed}");
    }
}

#[test]
fn the_factory_builds_a_provider_that_names_its_api_and_version() {
    assert_eq!(MessagesFactory.api(), "messages");
    let provider = MessagesFactory
        .create(
            &ProviderEndpoint::new("messages".to_owned()).with_api_key(Some("k".to_owned())),
            "claude-opus-5-6",
        )
        .expect("builds");
    assert_eq!(provider.id(), "messages");
    assert_eq!(
        Some(provider.encoder_version()),
        MessagesFactory.known_encoder_version()
    );
}

/// The key is in a header that an HTTP client does not know to be secret.
#[tokio::test]
async fn a_redirect_to_another_origin_is_never_followed() {
    let other = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let elsewhere = format!("http://{}/v1/messages", other.local_addr().expect("bound"));
    for status in ["307 Temporary Redirect", "302 Found"] {
        let head = format!("{status}\r\nlocation: {elsewhere}");
        let (base_url, server) = serve_once(&head, "text/plain", String::new()).await;
        let error = send(&subject(&base_url)).await.expect_err("refused");
        assert!(error.to_string().contains(&status[..3]), "{error}");
        server.await.expect("served");
    }
    let asked = tokio::time::timeout(std::time::Duration::from_millis(50), other.accept()).await;
    assert!(asked.is_err(), "the other origin was sent a request");
}

#[tokio::test]
async fn a_redirect_on_the_same_origin_is_followed_with_the_key_and_the_body() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("binds");
    let origin = format!("http://{}", listener.local_addr().expect("bound"));
    let server = tokio::spawn(async move {
        let mut asked = Vec::new();
        for response in [
            "HTTP/1.1 308 Permanent Redirect\r\nlocation: /moved\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
            "HTTP/1.1 401 Unauthorized\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
        ] {
            let (mut socket, _) = listener.accept().await.expect("accepts");
            let mut request = Vec::new();
            while !request.ends_with(b"}") {
                assert_ne!(socket.read_buf(&mut request).await.expect("reads"), 0);
            }
            socket.write_all(response.as_bytes()).await.expect("writes");
            asked.push(String::from_utf8_lossy(&request).into_owned());
        }
        asked
    });
    let error = send(&subject(&format!("{origin}/v1"))).await.err();
    assert!(error.expect("refused").to_string().contains("401"));
    let asked = server.await.expect("served");
    assert!(asked[1].starts_with("POST /moved "), "{}", asked[1]);
    assert!(asked[1].contains("x-api-key: sk-test"), "{}", asked[1]);
}

/// The kind the log gets for an error of `kind`, as a response and inside a stream.
async fn logged_kinds(status: &str, error: Value) -> [String; 2] {
    let body = json!({"type": "error", "error": error}).to_string();
    let (base_url, _server) = serve_once(status, "application/json", body.clone()).await;
    let refused = send(&subject(&base_url)).await.expect_err("refused");
    let events = format!("event: error\ndata: {body}\n\n");
    let (base_url, _server) = serve_once("200 OK", "text/event-stream", events).await;
    let mut deltas = send(&subject(&base_url)).await.expect("a stream");
    let broken = deltas.pop().expect("an item").expect_err("an error");
    [refused, broken].map(|error| crate::retry::error_kind(&error).as_str().to_owned())
}

#[tokio::test]
async fn an_error_is_logged_as_the_kind_its_type_says_it_is() {
    for (status, sent, kind) in [
        ("429 Too Many Requests", "rate_limit_error", "rate_limit"),
        ("529 Overloaded", "overloaded_error", "overloaded"),
        // The type decides where a gateway answers with a status of its own.
        ("503 Service Unavailable", "overloaded_error", "overloaded"),
        ("401 Unauthorized", "authentication_error", "invalid_key"),
        ("402 Payment Required", "billing_error", "quota"),
        (
            "413 Payload Too Large",
            "request_too_large",
            "context_length",
        ),
        ("500 Internal Server Error", "api_error", "server"),
        ("504 Gateway Timeout", "timeout_error", "server"),
        (
            "400 Bad Request",
            "invalid_request_error",
            "invalid_request",
        ),
        ("403 Forbidden", "permission_error", "invalid_request"),
        ("404 Not Found", "not_found_error", "no_model"),
    ] {
        let kinds = logged_kinds(status, json!({"type": sent, "message": "no"})).await;
        assert_eq!(kinds, [kind, kind], "{status} {sent}");
    }
    let spent = json!({
        "type": "rate_limit_error", "message": "no",
        "details": {"error_code": "enforced_spend_limit_reached"}
    });
    let kinds = logged_kinds("429 Too Many Requests", spent).await;
    assert_eq!(kinds, ["quota", "quota"]);
}

/// A proxy in front of the API answers with a page, which has only its status.
#[tokio::test]
async fn an_error_page_is_logged_by_its_status() {
    for (status, kind) in [
        ("401 Unauthorized", "invalid_key"),
        ("429 Too Many Requests", "rate_limit"),
        ("502 Bad Gateway", "server"),
        ("404 Not Found", "invalid_request"),
        ("304 Not Modified", "http_status"),
    ] {
        let (base_url, _server) = serve_once(status, "text/html", "<html>".to_owned()).await;
        let error = send(&subject(&base_url)).await.expect_err("refused");
        assert_eq!(crate::retry::error_kind(&error).as_str(), kind, "{status}");
    }
}

fn provider(endpoint: &Endpoint, model: &str, key: &str) -> Result<HttpProvider> {
    HttpProvider::new(
        &API,
        &endpoint.base_url,
        &endpoint.extra_body,
        &endpoint.headers,
        model,
        key,
    )
}
