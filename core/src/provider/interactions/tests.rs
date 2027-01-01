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
use crate::provider::InteractionsFactory;
use crate::provider::api::HttpProvider;
use servo_agent_plugin_sdk::{ModelDelta, ModelRequest, Provider as _, Result};
use tokio_util::sync::CancellationToken;

fn endpoint(base_url: &str, extra_body: Value) -> Endpoint {
    Endpoint {
        api: INTERACTIONS_API.to_owned(),
        base_url: base_url.to_owned(),
        key: KeySource::Env("SERVO_TEST_KEY".to_owned()),
        extra_body: extra_body.as_object().expect("an object").clone(),
        headers: BTreeMap::from([("api-revision".to_owned(), "some-date".to_owned())]),
    }
}

fn subject(base_url: &str) -> HttpProvider {
    provider(&endpoint(base_url, json!({})), "gemini-test", "key-test").expect("builds")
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
            let read = socket.read_buf(&mut request).await.expect("reads");
            assert_ne!(read, 0, "the request broke off");
        }
        socket.write_all(response.as_bytes()).await.expect("writes");
        String::from_utf8_lossy(&request).into_owned()
    });
    (format!("http://{address}/v1"), handle)
}

async fn send(provider: &HttpProvider, params: Value) -> Result<Vec<Result<ModelDelta>>> {
    let wire = provider.encode(&request(params)).expect("encodes");
    let stream = provider.send(wire, CancellationToken::new()).await?;
    Ok(stream.collect().await)
}

fn reason(deltas: &[ModelDelta]) -> &str {
    match deltas.last() {
        Some(ModelDelta::Finish { finish_reason, .. }) => finish_reason.as_str(),
        other => panic!("not an ending: {other:?}"),
    }
}

#[tokio::test]
async fn a_request_carries_the_apis_headers_and_its_reply_becomes_deltas() {
    let body = [
        json!({"event_type": "step.start", "index": 0, "step": {"type": "model_output"}}),
        json!({"event_type": "step.delta", "index": 0, "delta": {"type": "text", "text": "hey"}}),
        json!({"event_type": "interaction.completed", "interaction": {"status": "completed"}}),
    ]
    .iter()
    .map(|event| format!("event: {}\ndata: {event}\n\n", event["event_type"]))
    .chain(["event: done\ndata: [DONE]\n\n".to_owned()])
    .collect();
    let (base_url, server) = serve_once("200 OK", "text/event-stream", body).await;
    let deltas: Vec<_> = send(&subject(&base_url), json!({}))
        .await
        .expect("sends")
        .into_iter()
        .collect::<Result<_>>()
        .expect("no error");
    assert_eq!(
        deltas[0],
        ModelDelta::Text(TextDelta::new("hey").with_block(Some(0)))
    );
    assert_eq!(reason(&deltas), FinishReason::STOP);
    let asked = server.await.expect("served").to_lowercase();
    assert!(
        asked.starts_with("post /v1/interactions http/1.1"),
        "{asked}"
    );
    for header in [
        "x-goog-api-key: key-test",
        "api-revision: some-date",
        "content-type: application/json",
        "accept: text/event-stream",
    ] {
        assert!(asked.contains(header), "{header} in {asked}");
    }
    assert!(!asked.contains("authorization:"), "{asked}");
    assert_eq!(asked.matches("key-test").count(), 1, "{asked}");
}

#[tokio::test]
async fn a_whole_reply_is_read_when_the_request_does_not_stream() {
    let body = json!({"status": "completed", "steps": [
        {"type": "model_output", "content": [{"type": "text", "text": "hey"}]}
    ]});
    let (base_url, _server) = serve_once("200 OK", "application/json", body.to_string()).await;
    let deltas = send(&subject(&base_url), json!({"stream": false}))
        .await
        .expect("sends");
    assert_eq!(deltas.len(), 2, "{deltas:?}");
}

#[tokio::test]
async fn a_bad_key_is_reported_without_it_and_a_busy_api_is_tried_again() {
    for (status, code, retried) in [
        ("401 Unauthorized", "authentication", false),
        ("402 Payment Required", "payment_required", false),
        ("429 Too Many Requests", "rate_limit_exceeded", true),
        ("429 Too Many Requests", "quota_exceeded", false),
        ("503 Service Unavailable", "service_unavailable", true),
    ] {
        let body = json!({"error": {"code": code, "message": "no: key-test"}});
        let (base_url, _server) = serve_once(status, "application/json", body.to_string()).await;
        let error = send(&subject(&base_url), json!({}))
            .await
            .expect_err("refused");
        assert_eq!(error.status(), status[..3].parse().ok());
        assert_eq!(error.is_retryable(), retried, "{code}");
        let quota = ["quota_exceeded", "payment_required"].contains(&code);
        assert_eq!(error.is_quota(), quota, "{code}");
        assert!(!error.to_string().contains("key-test"), "{error}");
    }
}

#[tokio::test]
async fn an_answer_blocked_with_a_status_is_a_refusal() {
    let message = "Blocked, key-test.";
    let body = json!({"error": {"code": "safety", "message": message}});
    let (base_url, _server) =
        serve_once("400 Bad Request", "application/json", body.to_string()).await;
    let deltas: Vec<_> = send(&subject(&base_url), json!({}))
        .await
        .expect("an answer")
        .into_iter()
        .collect::<Result<_>>()
        .expect("no error");
    let ModelDelta::Text(said) = &deltas[0] else {
        panic!("{deltas:?}")
    };
    assert!(said.text.starts_with("Blocked, "), "{said:?}");
    assert!(!said.text.contains("key-test"), "{said:?}");
    assert_eq!(reason(&deltas), FinishReason::REFUSAL);
}

#[test]
fn a_parameter_servo_cannot_send_is_refused_wherever_it_is_set() {
    let refusals = |params: Value| {
        let sent = subject("http://127.0.0.1:1").encode(&request(params.clone()));
        let built = provider(&endpoint("http://h", params), "m", "k");
        [sent.map(drop), built.map(drop)]
    };
    for (key, value) in [
        ("store", json!(true)),
        ("background", json!(true)),
        ("previous_interaction_id", json!("v1_abc")),
        ("continuation_token", json!("abc")),
        ("temperature", json!(1)),
        ("top_k", json!(0)),
        ("top_p", json!(0.5)),
    ] {
        for refusal in refusals(json!({ key: value })) {
            let error = refusal.expect_err("refused").to_string();
            assert!(error.contains(&format!("remove {key}")), "{error}");
        }
        for unset in [json!({ key: null }), json!({ key: false })] {
            assert!(refusals(unset).iter().all(Result::is_ok), "{key}");
        }
    }
    for refusal in refusals(json!({"generation_config": {"temperature": 0.2}})) {
        assert!(refusal.is_err());
    }
}

#[test]
fn a_setting_the_api_cannot_honor_is_refused() {
    for (params, says) in [
        (json!({"parallel_tool_calls": false}), "parallel_tool_calls"),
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
    let mut endpoint = endpoint("https://user:hunter2@host/v1", json!({"labels": "private"}));
    endpoint
        .headers
        .insert("x-team".to_owned(), "team-token".to_owned());
    let provider = provider(&endpoint, "m", "key-test").expect("builds");
    let printed = format!("{provider:?}");
    for secret in ["key-test", "hunter2", "private", "team-token"] {
        assert!(!printed.contains(secret), "{printed}");
    }
}

#[test]
fn the_factory_builds_a_provider_that_names_its_api_and_version() {
    assert_eq!(InteractionsFactory.api(), "interactions");
    let provider = InteractionsFactory
        .create(
            &ProviderEndpoint::new("interactions".to_owned()).with_api_key(Some("k".to_owned())),
            "gemini-test",
        )
        .expect("builds");
    assert_eq!(provider.id(), "interactions");
    assert_eq!(
        Some(provider.encoder_version()),
        InteractionsFactory.known_encoder_version()
    );
}

#[tokio::test]
async fn an_error_is_logged_as_the_kind_its_code_says_it_is() {
    for (status, sent, kind) in [
        ("429 Too Many Requests", "rate_limit_exceeded", "rate_limit"),
        ("429 Too Many Requests", "too_many_requests", "rate_limit"),
        ("429 Too Many Requests", "quota_exceeded", "quota"),
        ("402 Payment Required", "payment_required", "quota"),
        (
            "503 Service Unavailable",
            "service_unavailable",
            "overloaded",
        ),
        // The code decides, whatever status it comes with.
        ("400 Bad Request", "authentication", "invalid_key"),
        ("500 Internal Server Error", "api_error", "server"),
        ("504 Gateway Timeout", "deadline_exceeded", "server"),
        ("400 Bad Request", "invalid_request", "invalid_request"),
        ("404 Not Found", "model_not_found", "no_model"),
    ] {
        let error = json!({"code": sent, "message": "no"});
        let body = json!({ "error": error }).to_string();
        let (base_url, _server) = serve_once(status, "application/json", body).await;
        let refused = send(&subject(&base_url), json!({}))
            .await
            .expect_err("refused");
        let event = json!({"event_type": "error", "error": error});
        let (base_url, _server) =
            serve_once("200 OK", "text/event-stream", format!("data: {event}\n\n")).await;
        let mut deltas = send(&subject(&base_url), json!({}))
            .await
            .expect("a stream");
        let broken = deltas.pop().expect("an item").expect_err("an error");
        for error in [refused, broken] {
            assert_eq!(crate::retry::error_kind(&error).as_str(), kind, "{sent}");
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
