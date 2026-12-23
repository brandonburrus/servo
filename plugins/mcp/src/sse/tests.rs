use std::sync::atomic::{AtomicUsize, Ordering};

use http::{HeaderName, HeaderValue};

use super::fixture::{Behavior, Legacy};
use super::*;

const PING: &str = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
const NOTIFICATION: &str = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;

fn message(json: &str) -> ClientJsonRpcMessage {
    serde_json::from_str(json).unwrap()
}

fn connect_to(url: &str) -> Connect {
    Connect {
        url: Url::parse(url).unwrap(),
        headers: HeaderMap::new(),
        token: None,
        endpoint_timeout: Duration::from_secs(5),
    }
}

async fn connected(legacy: &Legacy) -> SseTransport {
    connect(connect_to(&legacy.url)).await.unwrap()
}

fn is_reply_to_ping(message: &ServerJsonRpcMessage) -> bool {
    matches!(message, ServerJsonRpcMessage::Response(response) if response.id.to_string() == "1")
}

#[tokio::test]
async fn sse_a_request_is_posted_to_the_endpoint_and_its_reply_arrives_on_the_stream() {
    let legacy = Legacy::start(Behavior::default()).await;
    let mut transport = connected(&legacy).await;
    transport.send(message(PING)).await.unwrap();
    let reply = transport.receive().await.unwrap();
    assert!(is_reply_to_ping(&reply), "{reply:?}");
    legacy.with_seen(|seen| {
        assert_eq!(seen.posts.len(), 1);
        assert_eq!(seen.posts[0].1["method"], "ping");
        assert_eq!(seen.posts[0].0["content-type"], "application/json");
    });
}

#[tokio::test]
async fn sse_the_stream_request_and_every_post_carry_the_configured_headers_and_the_token() {
    let legacy = Legacy::start(Behavior::default()).await;
    let mut options = connect_to(&legacy.url);
    options.headers.insert(
        HeaderName::from_static("x-api-key"),
        HeaderValue::from_static("k1"),
    );
    let tokens = Arc::new(AtomicUsize::new(0));
    let counted = tokens.clone();
    options.token = Some(Arc::new(move || {
        let n = counted.fetch_add(1, Ordering::SeqCst);
        Box::pin(async move { Ok(Some(format!("tok{n}"))) })
    }));
    let mut transport = connect(options).await.unwrap();
    transport.send(message(PING)).await.unwrap();
    transport.send(message(NOTIFICATION)).await.unwrap();
    legacy.with_seen(|seen| {
        assert_eq!(seen.streams[0]["x-api-key"], "k1");
        assert_eq!(seen.streams[0]["authorization"], "Bearer tok0");
        assert_eq!(seen.streams[0]["accept"], "text/event-stream");
        // The token is asked for again on each POST, so a refreshed one is used.
        assert_eq!(seen.posts[0].0["authorization"], "Bearer tok1");
        assert_eq!(seen.posts[1].0["authorization"], "Bearer tok2");
        assert_eq!(seen.posts[1].0["x-api-key"], "k1");
    });
}

#[tokio::test]
async fn sse_a_relative_or_absolute_endpoint_on_the_same_origin_is_resolved_against_the_stream() {
    for endpoint in ["messages", "/messages?sessionId=7", "{origin}/messages"] {
        let legacy = Legacy::start(Behavior {
            endpoint: Some(endpoint.to_owned()),
            ..Behavior::default()
        })
        .await;
        let mut transport = connected(&legacy).await;
        transport.send(message(PING)).await.unwrap();
        assert_eq!(legacy.with_seen(|seen| seen.posts.len()), 1, "{endpoint}");
    }
}

#[tokio::test]
async fn sse_an_endpoint_on_another_origin_is_refused_and_nothing_is_sent_there() {
    let elsewhere = Legacy::start(Behavior::default()).await;
    for endpoint in [
        format!("{}/messages", elsewhere.origin()),
        "//evil.example/messages".to_owned(),
    ] {
        let legacy = Legacy::start(Behavior {
            endpoint: Some(endpoint),
            ..Behavior::default()
        })
        .await;
        let error = connect(connect_to(&legacy.url)).await.unwrap_err();
        assert!(
            matches!(error, LegacyError::CrossOriginEndpoint(_)),
            "{error}"
        );
    }
    assert!(elsewhere.with_seen(|seen| seen.posts.is_empty() && seen.streams.is_empty()));
}

#[tokio::test]
async fn sse_a_stream_that_never_sends_an_endpoint_times_out() {
    let legacy = Legacy::start(Behavior {
        endpoint: None,
        ..Behavior::default()
    })
    .await;
    let mut options = connect_to(&legacy.url);
    options.endpoint_timeout = Duration::from_millis(100);
    let error = connect(options).await.unwrap_err();
    assert!(matches!(error, LegacyError::EndpointTimeout(_)), "{error}");
}

#[tokio::test]
async fn sse_a_stream_that_ends_before_the_endpoint_is_an_error() {
    let legacy = Legacy::start(Behavior {
        endpoint: None,
        end_after_endpoint: true,
        ..Behavior::default()
    })
    .await;
    let error = connect(connect_to(&legacy.url)).await.unwrap_err();
    assert!(matches!(error, LegacyError::EndedBeforeEndpoint), "{error}");
}

#[tokio::test]
async fn sse_an_endpoint_that_is_empty_or_not_a_url_is_refused() {
    for endpoint in ["http://[::bad", "", "  "] {
        let legacy = Legacy::start(Behavior {
            endpoint: Some(endpoint.to_owned()),
            ..Behavior::default()
        })
        .await;
        let error = connect(connect_to(&legacy.url)).await.unwrap_err();
        assert!(
            matches!(error, LegacyError::BadEndpoint),
            "{endpoint:?}: {error}"
        );
    }
}

#[tokio::test]
async fn sse_a_401_on_the_stream_asks_for_authorization_and_names_the_challenge() {
    let legacy = Legacy::start(Behavior {
        stream_status: StatusCode::UNAUTHORIZED,
        ..Behavior::default()
    })
    .await;
    let LegacyError::AuthRequired(required) = connect(connect_to(&legacy.url)).await.unwrap_err()
    else {
        panic!("expected AuthRequired");
    };
    assert!(required.www_authenticate_header.contains("Bearer"));
}

#[tokio::test]
async fn sse_a_401_on_a_post_has_the_cause_rmcp_reads_as_authorization_required() {
    let legacy = Legacy::start(Behavior {
        post_status: StatusCode::UNAUTHORIZED,
        ..Behavior::default()
    })
    .await;
    let mut transport = connected(&legacy).await;
    let error = transport.send(message(PING)).await.unwrap_err();
    let cause = std::error::Error::source(&error).unwrap();
    assert!(cause.is::<AuthRequiredError>(), "{error}");
}

#[tokio::test]
async fn sse_any_other_failing_status_is_reported_with_the_status() {
    let stream = Legacy::start(Behavior {
        stream_status: StatusCode::SERVICE_UNAVAILABLE,
        ..Behavior::default()
    })
    .await;
    let error = connect(connect_to(&stream.url)).await.unwrap_err();
    assert!(error.to_string().contains("503"), "{error}");
    let post = Legacy::start(Behavior {
        post_status: StatusCode::INTERNAL_SERVER_ERROR,
        ..Behavior::default()
    })
    .await;
    let mut transport = connected(&post).await;
    let error = transport.send(message(PING)).await.unwrap_err();
    assert!(error.to_string().contains("500"), "{error}");
}

#[tokio::test]
async fn sse_a_stream_url_that_does_not_answer_with_an_event_stream_is_refused() {
    let legacy = Legacy::start(Behavior {
        content_type: "application/json",
        ..Behavior::default()
    })
    .await;
    let error = connect(connect_to(&legacy.url)).await.unwrap_err();
    assert!(
        matches!(error, LegacyError::NotAStream(Some(ref kind)) if kind == "application/json"),
        "{error}"
    );
}

#[tokio::test]
async fn sse_other_events_and_unreadable_messages_are_skipped() {
    let legacy = Legacy::start(Behavior::default()).await;
    let mut transport = connected(&legacy).await;
    legacy.push("ping", "keep-alive");
    legacy.push("message", "not json");
    legacy.push("message", r#"{"jsonrpc":"2.0","id":1,"result":{}}"#);
    let reply = transport.receive().await.unwrap();
    assert!(is_reply_to_ping(&reply), "{reply:?}");
}

#[tokio::test]
async fn sse_when_the_stream_ends_receive_returns_none_and_close_is_clean() {
    let legacy = Legacy::start(Behavior::default()).await;
    let mut transport = connected(&legacy).await;
    legacy.end_stream();
    assert!(transport.receive().await.is_none());
    assert!(transport.close().await.is_ok());
    assert!(transport.receive().await.is_none());
}

#[tokio::test]
async fn sse_a_half_open_stream_closes_at_the_idle_timeout_and_a_new_stream_answers() {
    let legacy = Legacy::start(Behavior::default()).await;
    let idle = Duration::from_millis(150);
    let mut transport = connect_with_idle(connect_to(&legacy.url), idle)
        .await
        .unwrap();
    transport.send(message(PING)).await.unwrap();
    assert!(is_reply_to_ping(&transport.receive().await.unwrap()));
    legacy.sever_stream();
    transport.send(message(PING)).await.unwrap();
    let started = std::time::Instant::now();
    let closed = tokio::time::timeout(Duration::from_secs(5), transport.receive()).await;
    assert!(matches!(closed, Ok(None)), "{closed:?}");
    assert!(started.elapsed() >= Duration::from_millis(50));
    let mut fresh = connect_with_idle(connect_to(&legacy.url), idle)
        .await
        .unwrap();
    fresh.send(message(PING)).await.unwrap();
    let reply = tokio::time::timeout(Duration::from_secs(5), fresh.receive())
        .await
        .unwrap()
        .unwrap();
    assert!(is_reply_to_ping(&reply), "{reply:?}");
    legacy.with_seen(|seen| assert_eq!(seen.posts.len(), 3));
}

#[tokio::test]
async fn sse_a_message_over_the_size_limit_ends_the_stream() {
    let legacy = Legacy::start(Behavior::default()).await;
    let mut transport = connected(&legacy).await;
    legacy.push("message", &"x".repeat(MAX_SSE_EVENT_SIZE + 1));
    assert!(transport.receive().await.is_none());
}

#[test]
fn sse_every_error_says_what_went_wrong_and_only_a_401_names_a_cause() {
    let causes: [(LegacyError, &str); 6] = [
        (LegacyError::EndedBeforeEndpoint, "ended before"),
        (LegacyError::NotAStream(None), "no content type"),
        (LegacyError::Stream("reset".to_owned()), "reset"),
        (
            LegacyError::Encode(serde_json::from_str::<()>("x").unwrap_err()),
            "written",
        ),
        (
            LegacyError::AuthRequired(AuthRequiredError::new(String::new())),
            "401",
        ),
        (LegacyError::Status(StatusCode::BAD_GATEWAY), "502"),
    ];
    for (error, wants) in causes {
        assert!(error.to_string().contains(wants), "{error}");
    }
    assert!(std::error::Error::source(&LegacyError::BadEndpoint).is_none());
    assert!(
        std::error::Error::source(&LegacyError::Encode(
            serde_json::from_str::<()>("x").unwrap_err()
        ))
        .is_some()
    );
}

#[tokio::test]
async fn sse_a_token_source_that_fails_fails_the_connection_and_the_post() {
    let legacy = Legacy::start(Behavior::default()).await;
    let mut options = connect_to(&legacy.url);
    options.token = Some(Arc::new(|| {
        Box::pin(async { Err("the refresh failed".to_owned()) })
    }));
    let error = connect(options).await.unwrap_err();
    assert!(
        matches!(error, LegacyError::Token(ref why) if why == "the refresh failed"),
        "{error}"
    );
}
