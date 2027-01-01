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
use crate::provider::GenerateContentFactory;
use crate::provider::api::HttpProvider;
use servo_agent_plugin_sdk::{ModelDelta, ModelRequest, Provider as _, Result};
use tokio_util::sync::CancellationToken;

fn endpoint(base_url: &str, extra_body: Value) -> Endpoint {
    Endpoint {
        api: GENERATE_CONTENT_API.to_owned(),
        base_url: base_url.to_owned(),
        key: KeySource::Env("SERVO_TEST_KEY".to_owned()),
        extra_body: extra_body.as_object().expect("an object").clone(),
        headers: BTreeMap::from([("x-team".to_owned(), "blue".to_owned())]),
    }
}

fn subject(base_url: &str) -> HttpProvider {
    provider(&endpoint(base_url, json!({})), "gemini-helium", "key-test").expect("builds")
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
            assert_ne!(socket.read_buf(&mut request).await.expect("reads"), 0);
        }
        socket.write_all(response.as_bytes()).await.expect("writes");
        String::from_utf8_lossy(&request).into_owned()
    });
    (format!("http://{address}/v1beta"), handle)
}

async fn send(provider: &HttpProvider, params: Value) -> Result<Vec<ModelDelta>> {
    let wire = provider.encode(&request(params)).expect("encodes");
    let stream = provider.send(wire, CancellationToken::new()).await?;
    stream.collect::<Vec<_>>().await.into_iter().collect()
}

fn reply() -> Value {
    json!({"candidates": [{"content": {"parts": [{"text": "hey"}]}, "finishReason": "STOP"}]})
}

fn assert_said_hey(deltas: &[ModelDelta]) {
    assert_eq!(
        deltas[0],
        ModelDelta::Text(TextDelta::new("hey").with_block(Some(0)))
    );
    assert!(
        matches!(deltas.last(), Some(ModelDelta::Finish { finish_reason, .. })
        if finish_reason.as_str() == FinishReason::STOP)
    );
}

#[tokio::test]
async fn a_request_names_the_model_in_its_url_and_the_key_in_its_header() {
    let body = format!("data: {}\r\n\r\n", reply());
    let (base_url, server) = serve_once("200 OK", "text/event-stream", body).await;
    assert_said_hey(&send(&subject(&base_url), json!({})).await.expect("a reply"));
    let asked = server.await.expect("served");
    assert!(
        asked.starts_with(
            "POST /v1beta/models/gemini-helium:streamGenerateContent?alt=sse HTTP/1.1"
        ),
        "{asked}"
    );
    let asked = asked.to_lowercase();
    for header in [
        "x-goog-api-key: key-test",
        "x-team: blue",
        "content-type: application/json",
        "accept: text/event-stream",
    ] {
        assert!(asked.contains(header), "{header} in {asked}");
    }
    assert!(!asked.contains("authorization:"), "{asked}");
    assert_eq!(asked.matches("key-test").count(), 1, "{asked}");
}

#[tokio::test]
async fn a_request_that_does_not_stream_uses_the_other_method() {
    let (base_url, server) = serve_once("200 OK", "application/json", reply().to_string()).await;
    let deltas = send(&subject(&base_url), json!({"stream": false})).await;
    assert_said_hey(&deltas.expect("a reply"));
    let asked = server.await.expect("served");
    assert!(
        asked.starts_with("POST /v1beta/models/gemini-helium:generateContent HTTP/1.1"),
        "{asked}"
    );
}

#[test]
fn the_url_keeps_a_gateways_model_id_and_query() {
    let url = |base_url: &str, model: &str| (API.url)(base_url, model, true).map(|(url, _)| url);
    let method = "streamGenerateContent";
    for (base_url, model, wanted) in [
        (
            "https://h/v1/",
            "google/gemini-helium",
            format!("https://h/v1/models/google/gemini-helium:{method}?alt=sse"),
        ),
        (
            "https://h/v1?team=a",
            "gemini",
            format!("https://h/v1/models/gemini:{method}?team=a&alt=sse"),
        ),
        (
            "https://h",
            "a b?c#d",
            format!("https://h/models/a%20b%3Fc%23d:{method}?alt=sse"),
        ),
    ] {
        assert_eq!(url(base_url, model).expect("a url"), wanted);
    }
    for hidden in ["\t../tunedModels/x", ".\n./x"] {
        let error = url("https://h/v1", hidden)
            .expect_err("refused")
            .to_string();
        assert!(error.contains("model id"), "{error}");
    }
    assert_eq!(
        url("https://h/v1", "../x").expect("a url"),
        format!("https://h/v1/models/x:{method}?alt=sse")
    );
    for base_url in ["not a url", "mailto:user:hunter2@host"] {
        let error = url(base_url, "gemini").expect_err("refused").to_string();
        assert!(error.contains("base_url"), "{error}");
    }
}

/// Google answers with a 400, and Servo's advice about a key goes by 401.
#[tokio::test]
async fn an_unknown_key_is_reported_as_one() {
    let body = json!({"error": {
        "code": 400, "message": "API key not valid: key-test", "status": "INVALID_ARGUMENT",
        "details": [{"@type": "type.googleapis.com/google.rpc.ErrorInfo", "reason": "API_KEY_INVALID"}]
    }});
    let (base_url, _server) =
        serve_once("400 Bad Request", "application/json", body.to_string()).await;
    let error = send(&subject(&base_url), json!({}))
        .await
        .expect_err("refused");
    assert_eq!(error.status(), Some(401));
    let said = error.to_string();
    assert!(said.contains("API key not valid"), "{said}");
    assert!(said.contains(":streamGenerateContent: "), "{said}");
    assert!(!said.contains("key-test"), "{said}");
}

#[tokio::test]
async fn each_kind_of_failure_keeps_its_status() {
    for (status, retryable, quota) in [
        ("400 Bad Request", false, false),
        ("402 Payment Required", false, true),
        ("429 Too Many Requests", true, false),
        ("503 Service Unavailable", true, false),
    ] {
        let body = json!({"error": {"message": "words", "status": "KIND"}}).to_string();
        let (base_url, _server) = serve_once(status, "application/json", body).await;
        let error = send(&subject(&base_url), json!({}))
            .await
            .expect_err("refused");
        assert_eq!(
            error.status().map(|s| s.to_string()).as_deref(),
            status.get(..3)
        );
        assert_eq!(error.is_retryable(), retryable, "{status}");
        assert_eq!(error.is_quota(), quota, "{status}");
    }
}

#[test]
fn stored_data_and_discarded_answers_are_refused_wherever_they_are_set() {
    for (body, says) in [
        (
            json!({"cachedContent": "cachedContents/1"}),
            "cachedContent",
        ),
        (json!({"continuationToken": "t"}), "continuationToken"),
        (json!({"cached_content": "c"}), "cached_content"),
        (json!({"continuation_token": "t"}), "continuation_token"),
        (
            json!({"generation_config": {"candidate_count": 2}}),
            "candidateCount",
        ),
        (
            json!({"generationConfig": {"candidateCount": 2}}),
            "candidateCount",
        ),
    ] {
        let error = provider(&endpoint("http://h", body.clone()), "m", "k").expect_err("refused");
        assert!(error.to_string().contains(says), "{error}");
        let error = subject("http://h")
            .encode(&request(body))
            .expect_err("refused");
        assert!(error.to_string().contains(says), "{error}");
    }
    let harmless = json!({"cachedContent": null, "generationConfig": {"candidateCount": 1}});
    provider(&endpoint("http://h", harmless), "m", "k").expect("builds");
}

#[test]
fn a_setting_the_api_cannot_honor_is_refused() {
    for (params, says) in [
        (json!({"parallel_tool_calls": false}), "parallel_tool_calls"),
        (json!({"tool_choice": "maybe"}), "tool_choice"),
        (json!({"max_completion_tokens": 0}), "max_completion_tokens"),
    ] {
        let error = subject("http://h")
            .encode(&request(params))
            .expect_err("refused");
        assert!(error.to_string().contains(says), "{error}");
    }
    subject("http://h")
        .encode(&request(json!({"parallel_tool_calls": true, "seed": 3})))
        .expect("encodes");
}

#[test]
fn printing_the_provider_shows_no_credential() {
    let endpoint = endpoint("https://user:hunter2@host/v1", json!({"labels": "private"}));
    let provider = provider(&endpoint, "m", "key-test").expect("builds");
    let printed = format!("{provider:?}");
    for secret in ["key-test", "hunter2", "private", "blue"] {
        assert!(!printed.contains(secret), "{printed}");
    }
}

#[test]
fn the_factory_builds_a_provider_that_names_its_api_and_version() {
    assert_eq!(GenerateContentFactory.api(), "generate_content");
    let endpoint =
        ProviderEndpoint::new("generate_content".to_owned()).with_api_key(Some("k".to_owned()));
    let provider = GenerateContentFactory
        .create(&endpoint, "gemini-helium")
        .expect("builds");
    assert_eq!(provider.id(), "generate_content");
    assert_eq!(
        Some(provider.encoder_version()),
        GenerateContentFactory.known_encoder_version()
    );
}

#[tokio::test]
async fn an_error_is_logged_as_the_kind_its_status_word_says_it_is() {
    for (status, word, reason, kind) in [
        (
            "429 Too Many Requests",
            "RESOURCE_EXHAUSTED",
            None,
            "rate_limit",
        ),
        ("402 Payment Required", "RESOURCE_EXHAUSTED", None, "quota"),
        ("503 Service Unavailable", "UNAVAILABLE", None, "overloaded"),
        (
            "400 Bad Request",
            "INVALID_ARGUMENT",
            Some("API_KEY_INVALID"),
            "invalid_key",
        ),
        ("403 Forbidden", "PERMISSION_DENIED", None, "invalid_key"),
        ("500 Internal Server Error", "INTERNAL", None, "server"),
        ("504 Gateway Timeout", "DEADLINE_EXCEEDED", None, "server"),
        (
            "400 Bad Request",
            "INVALID_ARGUMENT",
            None,
            "invalid_request",
        ),
    ] {
        let code: u16 = status[..3].parse().expect("a status");
        let details = json!([{ "reason": reason }]);
        let body = json!({"error": {
            "code": code, "message": "no", "status": word, "details": details
        }})
        .to_string();
        let (base_url, _server) = serve_once(status, "application/json", body.clone()).await;
        let refused = send(&subject(&base_url), json!({}))
            .await
            .expect_err("refused");
        let events = format!("data: {body}\n\n");
        let (base_url, _server) = serve_once("200 OK", "text/event-stream", events).await;
        let broken = send(&subject(&base_url), json!({}))
            .await
            .expect_err("an error in the stream");
        for error in [refused, broken] {
            assert_eq!(
                crate::retry::error_kind(&error).as_str(),
                kind,
                "{status} {word}"
            );
        }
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
