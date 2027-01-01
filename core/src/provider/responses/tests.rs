use std::collections::BTreeMap;

use futures::StreamExt as _;
use serde_json::json;
use servo_agent_plugin_sdk::{
    FinishReason, Media, Message, ProviderEndpoint, ProviderFactory as _,
};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpListener;

use super::*;
use crate::config::Endpoint;
use crate::config::KeySource;
use crate::provider::ResponsesFactory;
use crate::provider::api::HttpProvider;
use crate::provider::http;
use servo_agent_plugin_sdk::{ModelDelta, ModelRequest, Provider as _, Result};
use tokio_util::sync::CancellationToken;

fn endpoint(base_url: &str, extra_body: Value) -> Endpoint {
    Endpoint {
        api: RESPONSES_API.to_owned(),
        base_url: base_url.to_owned(),
        key: KeySource::Env("SERVO_TEST_KEY".to_owned()),
        extra_body: extra_body.as_object().expect("an object").clone(),
        headers: BTreeMap::from([("openai-project".to_owned(), "proj".to_owned())]),
    }
}

fn subject(base_url: &str) -> HttpProvider {
    provider(&endpoint(base_url, json!({})), "gpt-test", "sk-test").expect("builds")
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
        // The client may hang up once it has read enough.
        let _ = socket.write_all(response.as_bytes()).await;
        String::from_utf8_lossy(&request).into_owned()
    });
    (format!("http://{address}/v1"), handle)
}

async fn send(provider: &HttpProvider) -> Result<Vec<Result<ModelDelta>>> {
    let wire = provider.encode(&request(json!({}))).expect("encodes");
    let stream = provider.send(wire, CancellationToken::new()).await?;
    Ok(stream.collect().await)
}

fn sse(events: &[Value]) -> String {
    events
        .iter()
        .map(|event| {
            let name = event["type"].as_str().expect("a type");
            format!("event: {name}\ndata: {event}\n\n")
        })
        .collect()
}

#[tokio::test]
async fn a_request_carries_the_apis_headers_and_its_reply_becomes_deltas() {
    let body = sse(&[
        json!({"type": "response.output_text.delta", "output_index": 0, "delta": "hey"}),
        json!({"type": "response.completed", "response": {"status": "completed"}}),
    ]);
    let (base_url, server) = serve_once("200 OK", "text/event-stream", body).await;
    let deltas = send(&subject(&base_url)).await.expect("sends");
    assert_eq!(deltas.len(), 2, "{deltas:?}");
    assert!(matches!(&deltas[0], Ok(ModelDelta::Text(text)) if text.text == "hey"));
    assert!(
        matches!(&deltas[1], Ok(ModelDelta::Finish { finish_reason, .. })
        if finish_reason.as_str() == FinishReason::STOP)
    );
    let asked = server.await.expect("served").to_lowercase();
    assert!(asked.starts_with("post /v1/responses http/1.1"), "{asked}");
    for header in [
        "authorization: bearer sk-test",
        "openai-project: proj",
        "content-type: application/json",
        "accept: text/event-stream",
    ] {
        assert!(asked.contains(header), "{header} in {asked}");
    }
}

/// The last event repeats the whole reply, so it is longer than any before it.
#[tokio::test]
async fn an_ending_that_repeats_a_long_reply_is_read() {
    let encrypted = "x".repeat(2 * http::MAX_EVENT_BYTES);
    let body = sse(&[json!({"type": "response.completed", "response": {
        "status": "completed",
        "output": [{"type": "reasoning", "summary": [], "encrypted_content": encrypted}],
    }})]);
    let (base_url, _server) = serve_once("200 OK", "text/event-stream", body).await;
    let deltas = send(&subject(&base_url)).await.expect("sends");
    assert!(
        matches!(&deltas[..], [Ok(ModelDelta::Finish { .. })]),
        "{deltas:?}"
    );
}

#[tokio::test]
async fn rejected_thinking_is_an_error_the_loop_can_recognize() {
    let body = json!({"error": {
        "type": "invalid_request_error", "code": "invalid_encrypted_content", "param": null,
        "message": "The encrypted content could not be verified. key sk-test",
    }});
    let (base_url, _server) =
        serve_once("400 Bad Request", "application/json", body.to_string()).await;
    let error = send(&subject(&base_url)).await.expect_err("refused");
    assert!(error.is_thinking_rejected(), "{error:?}");
    assert!(!error.is_retryable());
    assert!(!error.to_string().contains("sk-test"), "{error}");
}

#[tokio::test]
async fn a_spent_account_is_not_asked_again_and_a_busy_one_is() {
    for (code, retried) in [("credit_balance_exhausted", false), ("slow_down", true)] {
        let body = json!({"error": {"type": "t", "code": code, "message": "no"}});
        let (base_url, _server) = serve_once(
            "429 Too Many Requests",
            "application/json",
            body.to_string(),
        )
        .await;
        let error = send(&subject(&base_url)).await.expect_err("refused");
        assert_eq!(error.is_retryable(), retried, "{code}");
    }
}

#[tokio::test]
async fn each_kind_of_refusal_is_told_apart_by_its_status() {
    for (status, kind, code, retried) in [
        (
            "401 Unauthorized",
            "invalid_request_error",
            "invalid_api_key",
            false,
        ),
        (
            "400 Bad Request",
            "invalid_request_error",
            "context_length_exceeded",
            false,
        ),
        (
            "500 Internal Server Error",
            "server_error",
            "server_error",
            true,
        ),
        (
            "503 Service Unavailable",
            "service_unavailable_error",
            "server_is_overloaded",
            true,
        ),
    ] {
        let body = json!({"error": {"type": kind, "code": code, "message": "no"}});
        let (base_url, _server) = serve_once(status, "application/json", body.to_string()).await;
        let error = send(&subject(&base_url)).await.expect_err("refused");
        assert_eq!(
            error.status().map(|it| it.to_string()).as_deref(),
            status.get(..3)
        );
        assert_eq!(error.is_retryable(), retried, "{code}");
        assert_eq!(
            error.is_context_length(),
            code == "context_length_exceeded",
            "{code}"
        );
    }
}

#[tokio::test]
async fn an_endpoint_that_does_not_answer_is_tried_again() {
    // A fixed port nothing serves. One that was bound and freed can go to another
    // test before the request is sent.
    let address = "127.0.0.1:1";
    let error = send(&subject(&format!("http://{address}/v1")))
        .await
        .expect_err("nobody listens");
    assert!(
        matches!(error, servo_agent_plugin_sdk::Error::Connect(_)),
        "{error:?}"
    );
    assert!(error.is_retryable());
}

#[test]
fn what_would_store_the_conversation_or_be_discarded_is_refused_wherever_it_is_set() {
    for (key, value) in [
        ("store", json!(true)),
        ("previous_response_id", json!("resp_1")),
        ("conversation", json!({"id": "conv_1"})),
        ("background", json!(true)),
        ("seed", json!(1)),
        ("n", json!(2)),
        ("context_management", json!([{"type": "compaction"}])),
        ("logprobs", json!(true)),
        ("top_logprobs", json!(3)),
    ] {
        let subject = subject("http://127.0.0.1:1");
        let error = subject
            .encode(&request(json!({key: value})))
            .expect_err("refused");
        assert!(error.to_string().contains(key), "{error}");
        let error =
            provider(&endpoint("http://h", json!({key: value})), "m", "k").expect_err("refused");
        assert!(error.to_string().contains(key), "{error}");
        subject
            .encode(&request(json!({key: null})))
            .expect("null is the setting unset");
    }
    subject("http://127.0.0.1:1")
        .encode(&request(
            json!({"store": false, "background": false, "logprobs": false}),
        ))
        .expect("asks for nothing");
}

#[test]
fn a_setting_with_a_value_the_api_would_refuse_is_refused_here() {
    for (params, says) in [
        (json!({"tool_choice": "maybe"}), "tool_choice"),
        (json!({"max_completion_tokens": 0}), "max_completion_tokens"),
        (json!({"response_format": {"type": "yaml"}}), "yaml"),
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
    let provider = provider(&endpoint, "m", "sk-test").expect("builds");
    let printed = format!("{provider:?}");
    for secret in ["sk-test", "hunter2", "private", "team-token"] {
        assert!(!printed.contains(secret), "{printed}");
    }
}

#[test]
fn the_factory_builds_a_provider_that_names_its_api_and_version() {
    assert_eq!(ResponsesFactory.api(), "responses");
    let provider = ResponsesFactory
        .create(
            &ProviderEndpoint::new("responses".to_owned()).with_api_key(Some("k".to_owned())),
            "gpt-test",
        )
        .expect("builds");
    assert_eq!(provider.id(), "responses");
    assert_eq!(
        Some(provider.encoder_version()),
        ResponsesFactory.known_encoder_version()
    );
}

#[tokio::test]
async fn an_error_is_logged_as_the_kind_its_code_says_it_is() {
    for (status, sent, kind) in [
        ("429 Too Many Requests", "rate_limit_exceeded", "rate_limit"),
        // The code decides, whatever status it comes with.
        ("503 Service Unavailable", "slow_down", "rate_limit"),
        (
            "503 Service Unavailable",
            "server_is_overloaded",
            "overloaded",
        ),
        ("500 Internal Server Error", "server_error", "server"),
        ("400 Bad Request", "invalid_prompt", "invalid_request"),
        (
            "400 Bad Request",
            "context_length_exceeded",
            "context_length",
        ),
        ("429 Too Many Requests", "credit_balance_exhausted", "quota"),
        ("429 Too Many Requests", "billing_not_active", "quota"),
    ] {
        let error = json!({"code": sent, "message": "no"});
        let body = json!({ "error": error }).to_string();
        let (base_url, _server) = serve_once(status, "application/json", body).await;
        let refused = send(&subject(&base_url)).await.expect_err("refused");
        let failed =
            json!({"type": "response.failed", "response": {"status": "failed", "error": error}});
        let (base_url, _server) = serve_once("200 OK", "text/event-stream", sse(&[failed])).await;
        let mut deltas = send(&subject(&base_url)).await.expect("a stream");
        let broken = deltas.pop().expect("an item").expect_err("an error");
        for error in [refused, broken] {
            assert_eq!(crate::retry::error_kind(&error).as_str(), kind, "{sent}");
        }
    }
}

#[tokio::test]
async fn a_key_the_api_does_not_know_is_logged_as_one() {
    let error =
        json!({"type": "invalid_request_error", "code": "invalid_api_key", "message": "no"});
    let body = json!({ "error": error }).to_string();
    let (base_url, _server) = serve_once("401 Unauthorized", "application/json", body).await;
    let error = send(&subject(&base_url)).await.expect_err("refused");
    assert_eq!(crate::retry::error_kind(&error).as_str(), "invalid_key");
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
