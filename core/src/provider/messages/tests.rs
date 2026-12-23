use std::collections::BTreeMap;

use futures::StreamExt as _;
use serde_json::json;
use servo_agent_sdk::{
    FinishReason, Media, Message, ProviderEndpoint, ProviderFactory as _, TextDelta,
};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use super::*;
use crate::config::KeySource;
use crate::provider::MessagesFactory;

fn endpoint(base_url: &str, extra_body: Value) -> Endpoint {
    Endpoint {
        api: MESSAGES_API.to_owned(),
        base_url: base_url.to_owned(),
        key: KeySource::Env("SERVO_TEST_KEY".to_owned()),
        extra_body: extra_body.as_object().expect("an object").clone(),
        headers: BTreeMap::from([("anthropic-beta".to_owned(), "some-beta".to_owned())]),
    }
}

fn subject(base_url: &str) -> Messages {
    Messages::with_key(&endpoint(base_url, json!({})), "claude-opus-5-6", "sk-test")
        .expect("builds")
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

async fn send(provider: &Messages) -> Result<Vec<Result<ModelDelta>>> {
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
        deltas[0],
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
        let error = Messages::with_key(&endpoint("http://h", json!({key: 1})), "m", "k")
            .expect_err("refused");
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

#[test]
fn printing_the_provider_shows_no_credential() {
    let mut endpoint = endpoint(
        "https://user:hunter2@host/v1",
        json!({"metadata": "private"}),
    );
    endpoint
        .headers
        .insert("x-team".to_owned(), "team-token".to_owned());
    let provider = Messages::with_key(&endpoint, "m", "sk-test").expect("builds");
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
