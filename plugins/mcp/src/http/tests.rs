use std::net::{IpAddr, Ipv4Addr};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;
use axum::Router;
use axum::body::Body;
use axum::routing::any;
use futures::stream;
use http::{HeaderMap, StatusCode};
use rmcp::transport::auth::AuthorizationManager;

/// A loopback server that keeps the headers and paths it was sent.
struct Fixture {
    url: Arc<str>,
    seen: Arc<Mutex<Vec<(String, HeaderMap)>>>,
}

type Respond = Arc<dyn Fn(&str) -> http::Response<Body> + Send + Sync>;

fn reply(status: StatusCode, headers: &[(&str, &str)], body: &'static str) -> http::Response<Body> {
    let mut response = http::Response::new(Body::from(body));
    *response.status_mut() = status;
    for (name, value) in headers {
        response.headers_mut().insert(
            HeaderName::from_bytes(name.as_bytes()).unwrap(),
            HeaderValue::from_str(value).unwrap(),
        );
    }
    response
}

impl Fixture {
    /// Answer each request with `respond(path)`.
    async fn serving(
        respond: impl Fn(&str) -> http::Response<Body> + Send + Sync + 'static,
    ) -> Self {
        let respond: Respond = Arc::new(respond);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let recorded = seen.clone();
        let app = Router::new().fallback(any(move |uri: http::Uri, request: HeaderMap| {
            let (recorded, respond) = (recorded.clone(), respond.clone());
            async move {
                recorded
                    .lock()
                    .unwrap()
                    .push((uri.path().to_owned(), request));
                respond(uri.path())
            }
        }));
        let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
            .await
            .unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap()).into();
        tokio::spawn(async move { axum::serve(listener, app).await });
        Self { url, seen }
    }

    /// Answer every request alike.
    async fn answering(
        status: StatusCode,
        headers: &'static [(&'static str, &'static str)],
        body: &'static str,
    ) -> Self {
        Self::serving(move |_| reply(status, headers, body)).await
    }

    fn paths(&self) -> Vec<String> {
        self.seen
            .lock()
            .unwrap()
            .iter()
            .map(|(path, _)| path.clone())
            .collect()
    }

    fn only_request(&self) -> HeaderMap {
        let seen = self.seen.lock().unwrap();
        assert_eq!(seen.len(), 1, "expected exactly one request");
        seen[0].1.clone()
    }
}

fn message(json: &str) -> ClientJsonRpcMessage {
    serde_json::from_str(json).unwrap()
}

const PING: &str = r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#;
const INITIALIZED: &str = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
const PONG: &str = r#"{"jsonrpc":"2.0","id":1,"result":{}}"#;
const JSON: &[(&str, &str)] = &[("content-type", "application/json")];

fn headers(pairs: &[(&'static str, &'static str)]) -> HashMap<HeaderName, HeaderValue> {
    pairs
        .iter()
        .map(|(name, value)| {
            (
                HeaderName::from_static(name),
                HeaderValue::from_static(value),
            )
        })
        .collect()
}

async fn post(fixture: &Fixture, json: &str) -> Result<StreamableHttpPostResponse, Failure> {
    HttpClient::new()
        .unwrap()
        .post_message(
            fixture.url.clone(),
            message(json),
            None,
            None,
            HashMap::new(),
        )
        .await
}

#[tokio::test]
async fn http_a_json_reply_comes_back_with_the_session_the_server_assigned() {
    let fixture = Fixture::answering(
        StatusCode::OK,
        &[
            ("content-type", "application/json"),
            ("mcp-session-id", "abc"),
        ],
        PONG,
    )
    .await;
    let reply = post(&fixture, PING).await.unwrap();
    let StreamableHttpPostResponse::Json(ServerJsonRpcMessage::Response(_), Some(session)) = reply
    else {
        panic!("expected a JSON response with a session, got {reply:?}");
    };
    assert_eq!(session, "abc");
}

#[tokio::test]
async fn http_a_post_carries_the_session_the_token_and_the_configured_headers() {
    let fixture = Fixture::answering(StatusCode::OK, JSON, PONG).await;
    HttpClient::new()
        .unwrap()
        .post_message(
            fixture.url.clone(),
            message(PING),
            Some("abc".into()),
            Some("tok".into()),
            headers(&[("x-api-key", "k1")]),
        )
        .await
        .unwrap();
    let seen = fixture.only_request();
    assert_eq!(seen["accept"], "text/event-stream, application/json");
    assert_eq!(seen["content-type"], "application/json");
    assert_eq!(seen["mcp-session-id"], "abc");
    assert_eq!(seen["authorization"], "Bearer tok");
    assert_eq!(seen["x-api-key"], "k1");
}

#[tokio::test]
async fn http_an_event_stream_reply_yields_its_events() {
    let fixture = Fixture::answering(
        StatusCode::OK,
        &[("content-type", "text/event-stream")],
        "id: 1\ndata: {\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{}}\n\n",
    )
    .await;
    let StreamableHttpPostResponse::Sse(mut events, _) = post(&fixture, PING).await.unwrap() else {
        panic!("expected an event stream");
    };
    let event = events.next().await.unwrap().unwrap();
    assert_eq!(
        event.data.as_deref(),
        Some(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#)
    );
}

#[tokio::test]
async fn http_a_notification_is_accepted_with_202_an_empty_200_or_an_unreadable_body() {
    for (status, body) in [
        (StatusCode::ACCEPTED, ""),
        (StatusCode::OK, ""),
        (StatusCode::OK, "not json"),
    ] {
        let fixture = Fixture::answering(status, JSON, body).await;
        let reply = post(&fixture, INITIALIZED).await.unwrap();
        assert!(
            matches!(reply, StreamableHttpPostResponse::Accepted),
            "{status} {body:?}: {reply:?}"
        );
    }
}

#[tokio::test]
async fn http_a_request_whose_json_reply_is_unreadable_is_an_error() {
    let fixture = Fixture::answering(StatusCode::OK, JSON, "not json").await;
    let error = post(&fixture, PING).await.unwrap_err();
    assert!(
        matches!(error, StreamableHttpError::UnexpectedServerResponse(_)),
        "{error}"
    );
}

#[tokio::test]
async fn http_a_401_with_a_challenge_is_an_authorization_required_error_carrying_it() {
    let fixture = Fixture::answering(
        StatusCode::UNAUTHORIZED,
        &[(
            "www-authenticate",
            r#"Bearer resource_metadata="https://x/.well-known""#,
        )],
        "",
    )
    .await;
    let StreamableHttpError::AuthRequired(required) = post(&fixture, PING).await.unwrap_err()
    else {
        panic!("expected AuthRequired");
    };
    assert!(
        required
            .www_authenticate_header
            .contains("resource_metadata")
    );
}

#[tokio::test]
async fn http_a_401_without_a_challenge_asks_for_authorization_too() {
    let fixture = Fixture::answering(
        StatusCode::UNAUTHORIZED,
        &[("content-type", "text/plain")],
        "nope",
    )
    .await;
    let StreamableHttpError::AuthRequired(required) = post(&fixture, PING).await.unwrap_err()
    else {
        panic!("expected AuthRequired");
    };
    assert_eq!(required.www_authenticate_header, "");
}

#[tokio::test]
async fn http_a_403_with_a_challenge_is_an_insufficient_scope_error_naming_the_scope() {
    let fixture = Fixture::answering(
        StatusCode::FORBIDDEN,
        &[(
            "www-authenticate",
            r#"Bearer error="insufficient_scope", scope="files:write""#,
        )],
        "",
    )
    .await;
    let StreamableHttpError::InsufficientScope(scope) = post(&fixture, PING).await.unwrap_err()
    else {
        panic!("expected InsufficientScope");
    };
    assert_eq!(scope.get_required_scope(), Some("files:write"));
}

#[tokio::test]
async fn http_a_404_means_the_session_expired_only_when_a_session_was_sent() {
    let fixture = Fixture::answering(
        StatusCode::NOT_FOUND,
        &[("content-type", "text/plain")],
        "gone",
    )
    .await;
    let client = HttpClient::new().unwrap();
    let with_session = client
        .post_message(
            fixture.url.clone(),
            message(PING),
            Some("abc".into()),
            None,
            HashMap::new(),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(with_session, StreamableHttpError::SessionExpired),
        "{with_session}"
    );
    let without_session = post(&fixture, PING).await.unwrap_err();
    assert!(
        !matches!(without_session, StreamableHttpError::SessionExpired),
        "{without_session}"
    );
}

#[tokio::test]
async fn http_a_json_reply_over_the_limit_is_refused() {
    let fixture = Fixture::answering(StatusCode::OK, JSON, PONG).await;
    let mut limits = StreamableHttpResponseLimits::default();
    limits.max_json_response_size = 8;
    let error = HttpClient::new()
        .unwrap()
        .post_message_with_response_limits(
            fixture.url.clone(),
            message(PING),
            None,
            None,
            HashMap::new(),
            limits,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(
            error,
            StreamableHttpError::ResponseBodyTooLarge { max_size: 8 }
        ),
        "{error}"
    );
}

#[tokio::test]
async fn http_an_event_over_the_limit_ends_the_reply_stream_with_an_error() {
    let fixture = Fixture::answering(
        StatusCode::OK,
        &[("content-type", "text/event-stream")],
        "data: 0123456789012345678901234567890123456789\n\n",
    )
    .await;
    let client = HttpClient::new().unwrap();
    let reply = client
        .post_message_with_max_sse_event_size(
            fixture.url.clone(),
            message(PING),
            None,
            None,
            HashMap::new(),
            16,
        )
        .await
        .unwrap();
    let StreamableHttpPostResponse::Sse(mut events, _) = reply else {
        panic!("expected an event stream");
    };
    assert!(events.next().await.unwrap().is_err());
    assert!(events.next().await.is_none());
}

#[tokio::test]
async fn http_a_header_the_transport_owns_is_refused_but_the_protocol_version_may_be_set() {
    let fixture = Fixture::answering(StatusCode::OK, JSON, PONG).await;
    let client = HttpClient::new().unwrap();
    let refused = client
        .post_message(
            fixture.url.clone(),
            message(PING),
            None,
            None,
            headers(&[("accept", "text/html")]),
        )
        .await
        .unwrap_err();
    assert!(
        matches!(refused, StreamableHttpError::ReservedHeaderConflict(ref name) if name == "accept"),
        "{refused}"
    );
    client
        .post_message(
            fixture.url.clone(),
            message(PING),
            None,
            None,
            headers(&[("mcp-protocol-version", "2025-11-25")]),
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn http_a_server_error_keeps_its_status_and_a_rate_limit_keeps_its_retry_after() {
    let broken = Fixture::answering(
        StatusCode::INTERNAL_SERVER_ERROR,
        &[("content-type", "text/html")],
        "<html>",
    )
    .await;
    let StreamableHttpError::HttpStatus(status) = post(&broken, PING).await.unwrap_err() else {
        panic!("expected HttpStatus");
    };
    assert_eq!(status.status, 500);
    let limited =
        Fixture::answering(StatusCode::TOO_MANY_REQUESTS, &[("retry-after", "7")], "").await;
    let StreamableHttpError::HttpStatus(status) = post(&limited, PING).await.unwrap_err() else {
        panic!("expected HttpStatus");
    };
    assert_eq!(
        (status.status, status.retry_after.as_deref()),
        (429, Some("7"))
    );
}

#[tokio::test]
async fn http_a_json_rpc_error_in_a_failing_reply_is_passed_on_as_the_reply() {
    let body = r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32601,"message":"no"}}"#;
    let fixture = Fixture::answering(StatusCode::BAD_REQUEST, JSON, body).await;
    let reply = post(&fixture, PING).await.unwrap();
    assert!(
        matches!(
            reply,
            StreamableHttpPostResponse::Json(ServerJsonRpcMessage::Error(_), _)
        ),
        "{reply:?}"
    );
}

#[tokio::test]
async fn http_a_server_error_whose_json_body_is_over_the_limit_still_reports_its_status() {
    let fixture = Fixture::answering(
        StatusCode::BAD_GATEWAY,
        JSON,
        r#"{"detail":"a long explanation"}"#,
    )
    .await;
    let mut limits = StreamableHttpResponseLimits::default();
    limits.max_json_response_size = 4;
    let error = HttpClient::new()
        .unwrap()
        .post_message_with_response_limits(
            fixture.url.clone(),
            message(PING),
            None,
            None,
            HashMap::new(),
            limits,
        )
        .await
        .unwrap_err();
    assert!(
        matches!(error, StreamableHttpError::HttpStatus(ref status) if status.status == 502),
        "{error}"
    );
}

const EVENT: &str = "id: 5\ndata: hello\n\n";
const STREAM: &[(&str, &str)] = &[("content-type", "text/event-stream")];

async fn listen(
    fixture: &Fixture,
    session: Option<&str>,
) -> Result<BoxStream<'static, Result<Sse, SseError>>, Failure> {
    HttpClient::new()
        .unwrap()
        .get_stream(
            fixture.url.clone(),
            session.map(Into::into),
            None,
            None,
            HashMap::new(),
        )
        .await
}

#[tokio::test]
async fn http_a_listener_stream_resumes_after_the_last_event_with_the_session_and_token() {
    let fixture = Fixture::answering(StatusCode::OK, STREAM, EVENT).await;
    let mut events = HttpClient::new()
        .unwrap()
        .get_stream(
            fixture.url.clone(),
            Some("abc".into()),
            Some("4".into()),
            Some("tok".into()),
            headers(&[("x-api-key", "k1")]),
        )
        .await
        .unwrap();
    let event = events.next().await.unwrap().unwrap();
    assert_eq!(
        (event.id.as_deref(), event.data.as_deref()),
        (Some("5"), Some("hello"))
    );
    let seen = fixture.only_request();
    assert_eq!(seen["accept"], "text/event-stream, application/json");
    assert_eq!(seen["mcp-session-id"], "abc");
    assert_eq!(seen["last-event-id"], "4");
    assert_eq!(seen["authorization"], "Bearer tok");
    assert_eq!(seen["x-api-key"], "k1");
}

#[tokio::test]
async fn http_a_server_with_no_listener_stream_says_so_with_405() {
    let fixture = Fixture::answering(StatusCode::METHOD_NOT_ALLOWED, &[], "").await;
    let error = listen(&fixture, None).await.err().unwrap();
    assert!(
        matches!(error, StreamableHttpError::ServerDoesNotSupportSse),
        "{error}"
    );
}

#[tokio::test]
async fn http_a_404_on_the_listener_stream_means_the_session_expired_only_when_one_was_sent() {
    let fixture = Fixture::answering(
        StatusCode::NOT_FOUND,
        &[("content-type", "text/plain")],
        "gone",
    )
    .await;
    let with_session = listen(&fixture, Some("abc")).await.err().unwrap();
    assert!(
        matches!(with_session, StreamableHttpError::SessionExpired),
        "{with_session}"
    );
    let without_session = listen(&fixture, None).await.err().unwrap();
    assert!(
        !matches!(without_session, StreamableHttpError::SessionExpired),
        "{without_session}"
    );
}

#[tokio::test]
async fn http_a_401_with_a_challenge_on_the_listener_stream_asks_for_authorization() {
    let fixture = Fixture::answering(
        StatusCode::UNAUTHORIZED,
        &[("www-authenticate", "Bearer")],
        "",
    )
    .await;
    let error = listen(&fixture, None).await.err().unwrap();
    assert!(
        matches!(error, StreamableHttpError::AuthRequired(_)),
        "{error}"
    );
}

#[tokio::test]
async fn http_a_listener_reply_that_is_not_a_stream_is_refused_even_without_a_content_type() {
    let page = Fixture::answering(StatusCode::OK, &[("content-type", "text/html")], "<html>").await;
    let error = listen(&page, None).await.err().unwrap();
    assert!(
        matches!(error, StreamableHttpError::UnexpectedContentType(Some(ref kind)) if kind == "text/html"),
        "{error}"
    );
    let bare = Fixture::answering(StatusCode::OK, &[], "x").await;
    let error = listen(&bare, None).await.err().unwrap();
    assert!(
        matches!(error, StreamableHttpError::UnexpectedContentType(None)),
        "{error}"
    );
}

#[tokio::test(start_paused = true)]
async fn http_an_sse_stream_silent_for_the_idle_timeout_ends_with_an_error() {
    let response = reqwest::Response::from(http::Response::new(reqwest::Body::wrap_stream(
        stream::pending::<Result<Vec<u8>, std::io::Error>>(),
    )));
    let started = tokio::time::Instant::now();
    let mut events = event_stream(response, 64, Duration::from_secs(60));
    let error = events.next().await.unwrap().unwrap_err();
    assert_eq!(started.elapsed(), Duration::from_secs(60));
    assert!(
        error
            .to_string()
            .contains("no data from the server for 60s"),
        "{error}"
    );
    assert!(events.next().await.is_none());
}

#[test]
fn a_stream_may_be_quiet_for_as_long_as_the_servers_call_may_run() {
    let long = HttpClient::new()
        .unwrap()
        .outliving(Duration::from_secs(600));
    assert_eq!(long.idle_timeout, Duration::from_secs(600));
    let short = HttpClient::new().unwrap().outliving(Duration::from_secs(5));
    assert_eq!(short.idle_timeout, SSE_IDLE_TIMEOUT);
}

#[tokio::test(start_paused = true)]
async fn http_an_sse_stream_that_keeps_sending_data_is_not_closed_by_the_idle_timeout() {
    let chunks = stream::unfold(0u8, |sent| async move {
        if sent == 3 {
            return None;
        }
        tokio::time::sleep(Duration::from_secs(20)).await;
        Some((Ok::<_, std::io::Error>(b"data: x\n\n".to_vec()), sent + 1))
    });
    let response = reqwest::Response::from(http::Response::new(reqwest::Body::wrap_stream(chunks)));
    let started = tokio::time::Instant::now();
    let mut events = event_stream(response, 64, Duration::from_secs(60));
    for _ in 0..3 {
        let event = events.next().await.unwrap().unwrap();
        assert_eq!(event.data.as_deref(), Some("x"));
    }
    assert_eq!(started.elapsed(), Duration::from_secs(60));
    assert!(events.next().await.is_none());
}

#[tokio::test]
async fn http_get_stream_ends_a_stalled_body_at_the_clients_idle_timeout() {
    let fixture = Fixture::serving(|_| {
        let mut response = http::Response::new(Body::from_stream(stream::pending::<
            Result<Vec<u8>, std::io::Error>,
        >()));
        response
            .headers_mut()
            .insert(CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
        response
    })
    .await;
    let client = HttpClient::with_idle_timeout(Duration::from_millis(100)).unwrap();
    let mut events = client
        .get_stream(fixture.url.clone(), None, None, None, HashMap::new())
        .await
        .unwrap();
    let started = tokio::time::Instant::now();
    let error = events.next().await.unwrap().unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(5));
    assert!(
        error
            .to_string()
            .contains("no data from the server for 100ms"),
        "{error}"
    );
    assert!(events.next().await.is_none());
}

#[tokio::test]
async fn http_a_listener_event_over_the_limit_ends_the_stream_with_an_error() {
    let fixture = Fixture::answering(
        StatusCode::OK,
        STREAM,
        "data: 0123456789012345678901234567890123456789\n\n",
    )
    .await;
    let mut events = HttpClient::new()
        .unwrap()
        .get_stream_with_max_sse_event_size(
            fixture.url.clone(),
            None,
            None,
            None,
            HashMap::new(),
            16,
        )
        .await
        .unwrap();
    assert!(events.next().await.unwrap().is_err());
    assert!(events.next().await.is_none());
}

#[tokio::test]
async fn http_closing_a_session_names_it_and_carries_the_token_and_headers() {
    let fixture = Fixture::answering(StatusCode::OK, &[], "").await;
    HttpClient::new()
        .unwrap()
        .delete_session(
            fixture.url.clone(),
            "abc".into(),
            Some("tok".into()),
            headers(&[("x-api-key", "k1")]),
        )
        .await
        .unwrap();
    let seen = fixture.only_request();
    assert_eq!(seen["mcp-session-id"], "abc");
    assert_eq!(seen["authorization"], "Bearer tok");
    assert_eq!(seen["x-api-key"], "k1");
}

#[tokio::test]
async fn http_a_server_that_keeps_no_sessions_may_refuse_to_close_one_with_405() {
    let fixture = Fixture::answering(StatusCode::METHOD_NOT_ALLOWED, &[], "").await;
    let closed = HttpClient::new()
        .unwrap()
        .delete_session(fixture.url.clone(), "abc".into(), None, HashMap::new())
        .await;
    assert!(closed.is_ok());
}

#[tokio::test]
async fn http_closing_a_session_the_server_fails_on_is_an_error() {
    let fixture = Fixture::answering(StatusCode::INTERNAL_SERVER_ERROR, &[], "").await;
    let closed = HttpClient::new()
        .unwrap()
        .delete_session(fixture.url.clone(), "abc".into(), None, HashMap::new())
        .await;
    assert!(closed.is_err());
}

fn redirecting(
    status: StatusCode,
    to: &str,
) -> impl Fn(&str) -> http::Response<Body> + Send + Sync + use<> {
    let to = to.to_owned();
    move |path| {
        if path == "/mcp" {
            reply(status, &[("location", to.as_str())], "")
        } else {
            reply(StatusCode::OK, JSON, PONG)
        }
    }
}

#[tokio::test]
async fn http_a_same_origin_307_is_followed() {
    let fixture = Fixture::serving(redirecting(StatusCode::TEMPORARY_REDIRECT, "/moved")).await;
    let reply = post(&fixture, PING).await.unwrap();
    assert!(
        matches!(reply, StreamableHttpPostResponse::Json(..)),
        "{reply:?}"
    );
    assert_eq!(fixture.paths(), ["/mcp", "/moved"]);
}

#[tokio::test]
async fn http_a_redirect_to_another_origin_is_not_followed_so_headers_stay_home() {
    let elsewhere = Fixture::answering(StatusCode::OK, JSON, PONG).await;
    let fixture =
        Fixture::serving(redirecting(StatusCode::TEMPORARY_REDIRECT, &elsewhere.url)).await;
    let error = post(&fixture, PING).await.unwrap_err();
    assert!(error.to_string().contains("307"), "{error}");
    assert!(elsewhere.paths().is_empty());
}

#[tokio::test]
async fn http_a_302_is_not_followed_because_it_would_turn_the_post_into_a_get() {
    let fixture = Fixture::serving(redirecting(StatusCode::FOUND, "/moved")).await;
    let error = post(&fixture, PING).await.unwrap_err();
    assert!(error.to_string().contains("302"), "{error}");
    assert_eq!(fixture.paths(), ["/mcp"]);
}

#[tokio::test]
async fn http_a_redirect_loop_ends_in_an_error_after_a_bounded_number_of_hops() {
    let fixture =
        Fixture::serving(|_| reply(StatusCode::TEMPORARY_REDIRECT, &[("location", "/mcp")], ""))
            .await;
    assert!(post(&fixture, PING).await.is_err());
    assert!(
        fixture.paths().len() <= 12,
        "{} requests",
        fixture.paths().len()
    );
}

struct FakeLookup(HashMap<&'static str, Vec<IpAddr>>);

impl Resolve for FakeLookup {
    fn resolve(&self, name: Name) -> Resolving {
        let addresses = self.0.get(name.as_str()).cloned().unwrap_or_default();
        Box::pin(async move {
            let sockets = addresses
                .into_iter()
                .map(|ip| SocketAddr::new(ip, 0))
                .collect::<Vec<_>>();
            Ok(Box::new(sockets.into_iter()) as Addrs)
        })
    }
}

fn ip(text: &str) -> IpAddr {
    text.parse().unwrap()
}

fn lookup(entries: &[(&'static str, &[&str])]) -> Arc<dyn Resolve> {
    Arc::new(FakeLookup(
        entries
            .iter()
            .map(|(host, ips)| (*host, ips.iter().map(|text| ip(text)).collect()))
            .collect(),
    ))
}

fn oauth_for(base: &str) -> OAuthHttp {
    OAuthHttp::new(&Url::parse(base).unwrap(), lookup(&[]), Vec::new()).unwrap()
}

fn get(url: &str) -> http::Request<Vec<u8>> {
    http::Request::builder()
        .method("GET")
        .uri(url)
        .body(Vec::new())
        .unwrap()
}

const FOLLOW: OAuthHttpRedirectPolicy = OAuthHttpRedirectPolicy::Follow;

#[tokio::test]
async fn http_oauth_a_follow_request_goes_through_a_redirect_to_the_final_answer() {
    let fixture = Fixture::serving(redirecting(StatusCode::FOUND, "/moved")).await;
    let response = oauth_for(&fixture.url)
        .send(get(&fixture.url), FOLLOW, None)
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(response.body().as_slice(), PONG.as_bytes());
    assert_eq!(fixture.paths(), ["/mcp", "/moved"]);
}

#[tokio::test]
async fn http_oauth_a_stop_request_returns_the_redirect_itself_with_its_headers() {
    let fixture = Fixture::serving(redirecting(StatusCode::FOUND, "/moved")).await;
    let response = oauth_for(&fixture.url)
        .send(get(&fixture.url), OAuthHttpRedirectPolicy::Stop, None)
        .await
        .unwrap();
    assert_eq!(response.status(), 302);
    assert_eq!(response.headers()["location"], "/moved");
    assert_eq!(fixture.paths(), ["/mcp"]);
}

#[tokio::test]
async fn http_oauth_an_error_status_is_returned_raw_for_the_flow_to_interpret() {
    let fixture = Fixture::answering(
        StatusCode::BAD_REQUEST,
        JSON,
        r#"{"error":"invalid_grant"}"#,
    )
    .await;
    let response = oauth_for(&fixture.url)
        .send(get(&fixture.url), FOLLOW, None)
        .await
        .unwrap();
    assert_eq!(response.status(), 400);
    assert_eq!(response.body().as_slice(), br#"{"error":"invalid_grant"}"#);
}

#[tokio::test]
async fn http_oauth_a_response_over_a_mebibyte_is_refused_and_one_of_exactly_a_mebibyte_is_not() {
    let big =
        Fixture::serving(|_| http::Response::new(Body::from(vec![b'x'; 1024 * 1024 + 1]))).await;
    let error = oauth_for(&big.url)
        .send(get(&big.url), FOLLOW, None)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("1048576"), "{error}");
    let exact =
        Fixture::serving(|_| http::Response::new(Body::from(vec![b'x'; 1024 * 1024]))).await;
    let response = oauth_for(&exact.url)
        .send(get(&exact.url), FOLLOW, None)
        .await
        .unwrap();
    assert_eq!(response.body().len(), 1024 * 1024);
}

#[tokio::test]
async fn http_oauth_a_server_that_never_answers_fails_at_the_requests_timeout() {
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let url = format!("http://{}/token", listener.local_addr().unwrap());
    tokio::spawn(async move {
        let mut held = Vec::new();
        while let Ok((socket, _)) = listener.accept().await {
            held.push(socket);
        }
    });
    let started = std::time::Instant::now();
    let error = oauth_for(&url)
        .send(get(&url), FOLLOW, Some(Duration::from_millis(150)))
        .await
        .unwrap_err();
    assert!(started.elapsed() < Duration::from_secs(5), "{error}");
}

#[tokio::test]
async fn http_oauth_private_and_metadata_addresses_are_refused_for_a_public_server() {
    let oauth = oauth_for("https://mcp.example.com/mcp");
    for url in [
        "http://10.0.0.5/token",
        "http://192.168.1.1/token",
        "http://169.254.169.254/latest",
        "http://127.0.0.1:9/token",
    ] {
        let error = oauth.send(get(url), FOLLOW, None).await.unwrap_err();
        assert!(error.to_string().contains("not allowed"), "{url}: {error}");
    }
}

#[tokio::test]
async fn http_oauth_the_metadata_address_is_refused_even_for_a_server_on_loopback() {
    let oauth = oauth_for("http://127.0.0.1:8080/mcp");
    let error = oauth
        .send(get("http://169.254.169.254/latest"), FOLLOW, None)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("not allowed"), "{error}");
}

#[tokio::test]
async fn http_oauth_a_redirect_to_a_refused_address_is_not_followed() {
    let fixture = Fixture::serving(redirecting(
        StatusCode::FOUND,
        "http://169.254.169.254/latest",
    ))
    .await;
    let error = oauth_for(&fixture.url)
        .send(get(&fixture.url), FOLLOW, None)
        .await
        .unwrap_err();
    assert!(
        chain(error.as_ref()).contains("not allowed"),
        "{}",
        chain(error.as_ref())
    );
}

/// An error and everything it was caused by, as one line.
fn chain(error: &(dyn std::error::Error + 'static)) -> String {
    let mut parts = vec![error.to_string()];
    let mut source = error.source();
    while let Some(cause) = source {
        parts.push(cause.to_string());
        source = cause.source();
    }
    parts.join(": ")
}

async fn resolved(resolver: &FilteringResolver, host: &str) -> Result<Vec<SocketAddr>, String> {
    match resolver.resolve(host.parse().unwrap()).await {
        Ok(addrs) => Ok(addrs.collect()),
        Err(error) => Err(error.to_string()),
    }
}

fn resolver(
    base: &str,
    entries: &[(&'static str, &[&str])],
    proxies: &[&str],
) -> FilteringResolver {
    FilteringResolver {
        policy: OAuthAddressPolicy::new(&Url::parse(base).unwrap()),
        lookup: lookup(entries),
        unfiltered_hosts: proxies.iter().map(|host| (*host).to_owned()).collect(),
    }
}

#[tokio::test]
async fn http_oauth_a_name_keeps_only_its_public_addresses() {
    let resolver = resolver(
        "https://mcp.example.com/mcp",
        &[("idp.test", &["10.0.0.9", "93.184.216.34"])],
        &[],
    );
    let addresses = resolved(&resolver, "idp.test").await.unwrap();
    assert_eq!(addresses, [SocketAddr::new(ip("93.184.216.34"), 0)]);
}

#[tokio::test]
async fn http_oauth_a_name_that_resolves_only_to_refused_addresses_fails_naming_it() {
    let resolver = resolver(
        "https://mcp.example.com/mcp",
        &[("internal.test", &["10.0.0.9", "169.254.169.254"])],
        &[],
    );
    let error = resolved(&resolver, "internal.test").await.unwrap_err();
    assert!(error.contains("internal.test"), "{error}");
}

#[tokio::test]
async fn http_oauth_a_server_on_a_private_address_may_name_hosts_that_resolve_to_private_addresses()
{
    let resolver = resolver(
        "http://10.0.0.5:8080/mcp",
        &[("idp.corp", &["10.0.0.9"])],
        &[],
    );
    assert_eq!(
        resolved(&resolver, "idp.corp").await.unwrap(),
        [SocketAddr::new(ip("10.0.0.9"), 0)]
    );
}

#[tokio::test]
async fn http_oauth_a_proxys_own_name_is_not_filtered() {
    let resolver = resolver(
        "https://mcp.example.com/mcp",
        &[("proxy.corp", &["10.0.0.9"])],
        &["proxy.corp"],
    );
    assert_eq!(
        resolved(&resolver, "proxy.corp").await.unwrap(),
        [SocketAddr::new(ip("10.0.0.9"), 0)]
    );
}

#[test]
fn http_oauth_proxy_hosts_are_read_from_urls_and_bare_host_ports() {
    let hosts = proxy_hosts([
        "http://Proxy.Corp.:8080".to_owned(),
        "other.corp:3128".to_owned(),
        String::new(),
    ]);
    assert_eq!(hosts, ["proxy.corp", "other.corp"]);
}

#[tokio::test]
async fn http_oauth_the_authorization_manager_makes_its_requests_through_this_client() {
    let fixture = Fixture::answering(StatusCode::NOT_FOUND, &[], "").await;
    let url = Url::parse(&fixture.url).unwrap();
    let manager = AuthorizationManager::new_with_oauth_http_client(
        url.as_str(),
        oauth_http_client(&url).unwrap(),
    )
    .await
    .unwrap();
    // Nothing here is a metadata document, so discovery finds none; what matters is that
    // its requests reached the server by way of this client.
    let _ = manager.resolve_metadata().await;
    assert!(
        fixture
            .paths()
            .iter()
            .any(|path| path.starts_with("/.well-known/")),
        "{:?}",
        fixture.paths()
    );
}

#[tokio::test]
async fn http_a_discovery_rejected_with_a_json_rpc_error_keeps_the_servers_error() {
    const DISCOVER: &str = r#"{"jsonrpc":"2.0","id":7,"method":"server/discover","params":{}}"#;
    let body =
        r#"{"jsonrpc":"2.0","id":"server-error","error":{"code":-32601,"message":"no discover"}}"#;
    let fixture = Fixture::answering(
        StatusCode::BAD_REQUEST,
        &[("content-type", "text/plain")],
        body,
    )
    .await;
    let reply = post(&fixture, DISCOVER).await.unwrap();
    let StreamableHttpPostResponse::Json(ServerJsonRpcMessage::Error(error), None) = reply else {
        panic!("expected the server's error, got {reply:?}");
    };
    assert_eq!(error.id.map(|id| id.to_string()).as_deref(), Some("7"));
    assert_eq!(error.error.code.0, -32601);
}

#[tokio::test]
async fn http_a_failing_reply_to_anything_but_a_discovery_is_left_as_the_failure_it_is() {
    let fixture = Fixture::answering(
        StatusCode::BAD_REQUEST,
        &[("content-type", "text/plain")],
        "bad",
    )
    .await;
    let error = post(&fixture, INITIALIZED).await.unwrap_err();
    assert!(error.to_string().contains("400"), "{error}");
}

#[tokio::test]
async fn http_a_server_error_with_an_unreadable_json_body_still_reports_its_status() {
    let fixture = Fixture::answering(StatusCode::BAD_GATEWAY, JSON, "<html>upstream down").await;
    let error = post(&fixture, PING).await.unwrap_err();
    assert!(
        matches!(error, StreamableHttpError::HttpStatus(ref status) if status.status == 502),
        "{error}"
    );
}

#[tokio::test]
async fn http_a_reply_that_is_neither_json_nor_a_stream_is_refused_for_a_request() {
    let fixture =
        Fixture::answering(StatusCode::OK, &[("content-type", "text/html")], "<html>").await;
    let error = post(&fixture, PING).await.unwrap_err();
    assert!(
        matches!(error, StreamableHttpError::UnexpectedContentType(Some(ref kind)) if kind == "text/html"),
        "{error}"
    );
}

#[tokio::test]
async fn http_a_listener_stream_the_server_fails_to_open_reports_the_status() {
    let fixture = Fixture::answering(StatusCode::SERVICE_UNAVAILABLE, &[], "").await;
    let error = listen(&fixture, None).await.err().unwrap();
    assert!(
        matches!(error, StreamableHttpError::HttpStatus(ref status) if status.status == 503),
        "{error}"
    );
}

#[tokio::test]
async fn http_oauth_a_redirect_loop_ends_in_an_error_after_a_bounded_number_of_hops() {
    let fixture = Fixture::serving(|_| reply(StatusCode::FOUND, &[("location", "/mcp")], "")).await;
    let error = oauth_for(&fixture.url)
        .send(get(&fixture.url), FOLLOW, None)
        .await
        .unwrap_err();
    assert!(
        chain(error.as_ref()).contains("redirects"),
        "{}",
        chain(error.as_ref())
    );
    assert!(
        fixture.paths().len() <= 12,
        "{} requests",
        fixture.paths().len()
    );
}

#[tokio::test]
async fn http_oauth_the_system_lookup_resolves_localhost_to_loopback() {
    let name: Name = "localhost".parse().unwrap();
    let addresses: Vec<SocketAddr> = SystemLookup.resolve(name).await.unwrap().collect();
    assert!(!addresses.is_empty());
    assert!(
        addresses.iter().all(|address| address.ip().is_loopback()),
        "{addresses:?}"
    );
}

#[tokio::test]
async fn http_a_discovery_a_legacy_server_rejects_with_plain_text_becomes_a_correlated_error() {
    const DISCOVER: &str = r#"{"jsonrpc":"2.0","id":7,"method":"server/discover","params":{}}"#;
    let fixture = Fixture::answering(
        StatusCode::UNPROCESSABLE_ENTITY,
        &[("content-type", "text/plain")],
        "expect initialize",
    )
    .await;
    let reply = post(&fixture, DISCOVER).await.unwrap();
    let StreamableHttpPostResponse::Json(ServerJsonRpcMessage::Error(error), None) = reply else {
        panic!("expected a synthesized error, got {reply:?}");
    };
    assert_eq!(error.id.map(|id| id.to_string()).as_deref(), Some("7"));
}

fn chunks(parts: &[&'static str]) -> impl Stream<Item = Result<&'static [u8], HttpError>> {
    stream::iter(
        parts
            .iter()
            .map(|part| Ok::<_, HttpError>(part.as_bytes()))
            .collect::<Vec<_>>(),
    )
}

fn too_large(error: Failure) -> Option<usize> {
    match error {
        StreamableHttpError::ResponseBodyTooLarge { max_size } => Some(max_size),
        _ => None,
    }
}

fn feed(limiter: &mut EventSizeLimiter, chunks: &[&str]) -> Result<(), EventTooLarge> {
    chunks
        .iter()
        .try_for_each(|chunk| limiter.observe(chunk.as_bytes()))
}

#[test]
fn http_an_event_inside_the_limit_passes_and_the_next_one_starts_fresh() {
    let mut limiter = EventSizeLimiter::new(12);
    assert!(feed(&mut limiter, &["data: hello\n\n", "data: world\n\n"]).is_ok());
}

#[test]
fn http_an_event_past_the_limit_is_refused_even_before_its_line_ends() {
    let mut limiter = EventSizeLimiter::new(8);
    assert!(feed(&mut limiter, &["data: ab", "cdef"]).is_err());
}

#[test]
fn http_the_newline_joining_data_lines_counts_toward_the_limit() {
    // Two 7-byte lines are 14 bytes; the newline after each makes 16.
    let lines = ["data: a\n", "data: b\n"];
    assert!(feed(&mut EventSizeLimiter::new(16), &lines).is_ok());
    assert!(feed(&mut EventSizeLimiter::new(15), &lines).is_err());
}

#[test]
fn http_comment_lines_do_not_count_toward_the_limit() {
    // Each comment fits alone; together they are three times the limit.
    let mut limiter = EventSizeLimiter::new(12);
    let comment = ": 1234567890\n";
    assert!(feed(&mut limiter, &[comment, comment, comment, "data: hi\n\n"]).is_ok());
}

#[test]
fn http_a_line_ending_split_across_chunks_is_one_line_ending() {
    // Read as two endings, the second would be a blank line that closes the event, and
    // the next line would then start a fresh one instead of adding to this one.
    let mut limiter = EventSizeLimiter::new(8);
    assert!(feed(&mut limiter, &["data: 1\r", "\ndata: 2\r\n"]).is_err());
}

#[tokio::test]
async fn http_a_body_at_the_limit_is_read_whole_across_chunks() {
    let body = read_bounded_body(chunks(&["abcd", "", "efgh"]), Some(8), 8)
        .await
        .unwrap();
    assert_eq!(body, b"abcdefgh");
}

#[tokio::test]
async fn http_a_body_past_the_limit_is_refused_however_it_is_chunked() {
    let error = read_bounded_body(chunks(&["abcd", "efgh"]), None, 7)
        .await
        .unwrap_err();
    assert_eq!(too_large(error), Some(7));
}

#[tokio::test]
async fn http_a_declared_length_past_the_limit_is_refused_without_reading() {
    let polled = Arc::new(AtomicUsize::new(0));
    let counted = polled.clone();
    let body = stream::iter(["abcd"]).map(move |part| {
        counted.fetch_add(1, Ordering::SeqCst);
        Ok::<_, HttpError>(part.as_bytes())
    });
    let error = read_bounded_body(body, Some(100), 8).await.unwrap_err();
    assert_eq!(too_large(error), Some(8));
    assert_eq!(polled.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn http_a_small_declared_length_does_not_excuse_a_larger_body() {
    let error = read_bounded_body(chunks(&["abcd", "efgh"]), Some(1), 7)
        .await
        .unwrap_err();
    assert_eq!(too_large(error), Some(7));
}

#[tokio::test]
async fn http_a_zero_limit_accepts_only_an_empty_body() {
    assert!(
        read_bounded_body(chunks(&[]), Some(0), 0)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(read_bounded_body(chunks(&["x"]), None, 0).await.is_err());
}

#[tokio::test]
async fn http_a_read_failure_is_reported_as_the_client_error() {
    let failing = stream::iter([Err::<&[u8], _>(HttpError(Box::new(std::io::Error::other(
        "reset",
    ))))]);
    let error = read_bounded_body(failing, None, 8).await.unwrap_err();
    assert!(matches!(error, StreamableHttpError::Client(_)), "{error}");
}

#[tokio::test]
async fn http_a_diagnostic_stops_at_its_limit_inside_a_chunk() {
    let body = read_truncated_body(chunks(&["abcdef", "ghij"]), 4)
        .await
        .unwrap();
    assert_eq!(body, b"abcd");
}

#[tokio::test]
async fn http_a_short_diagnostic_is_kept_whole() {
    let body = read_truncated_body(chunks(&["ab", "c"]), 64).await.unwrap();
    assert_eq!(body, b"abc");
}

#[tokio::test]
async fn http_a_zero_diagnostic_limit_reads_nothing() {
    let polled = Arc::new(AtomicUsize::new(0));
    let counted = polled.clone();
    let body = stream::iter(["abcd"]).map(move |part| {
        counted.fetch_add(1, Ordering::SeqCst);
        Ok::<_, HttpError>(part.as_bytes())
    });
    assert!(read_truncated_body(body, 0).await.unwrap().is_empty());
    assert_eq!(polled.load(Ordering::SeqCst), 0);
}

#[test]
fn http_media_type_ignores_case_and_parameters() {
    assert!(media_type_is(
        b"Application/JSON; charset=utf-8",
        "application/json"
    ));
}

#[test]
fn http_media_type_refuses_a_longer_type_with_the_same_prefix() {
    assert!(!media_type_is(b"application/jsonx", "application/json"));
    assert!(!media_type_is(
        b"application/json, text/event-stream",
        "application/json"
    ));
}

#[test]
fn http_media_type_ignores_blanks_around_the_type() {
    assert!(media_type_is(
        b" \ttext/event-stream \t; charset=utf-8",
        "text/event-stream"
    ));
}

#[test]
fn http_scope_is_read_from_a_quoted_or_a_bare_parameter() {
    assert_eq!(
        scope_of_challenge(r#"Bearer error="insufficient_scope", scope="files:read files:write""#),
        Some("files:read files:write".to_owned())
    );
    assert_eq!(
        scope_of_challenge("Bearer scope=read:data, error=insufficient_scope"),
        Some("read:data".to_owned())
    );
}

#[test]
fn http_scope_is_absent_when_the_challenge_names_none() {
    assert_eq!(scope_of_challenge("Bearer realm=\"mcp\""), None);
    assert_eq!(scope_of_challenge(""), None);
}

#[test]
fn http_scope_is_absent_when_the_value_is_empty_or_the_quote_never_closes() {
    assert_eq!(scope_of_challenge("Bearer scope=, error=x"), None);
    assert_eq!(scope_of_challenge(r#"Bearer scope="files:read"#), None);
}
