use std::net::Ipv4Addr;
use std::sync::Mutex;
use std::sync::atomic::AtomicBool;
use std::sync::atomic::Ordering;

use axum::Router;
use axum::extract::{Request, State};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use http::{HeaderMap, Method, StatusCode};
use rmcp::ServerHandler;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{CallToolRequestParams, ProtocolVersion, ServerCapabilities, ServerConfig};
use rmcp::schemars::{self, JsonSchema};
use rmcp::transport::auth::{
    CredentialStore, InMemoryCredentialStore, OAuthTokenResponse, StoredCredentials,
};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use rmcp::{tool, tool_handler, tool_router};
use serde::Deserialize;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::sse::fixture::{Behavior, Legacy};
use crate::testing::{knows_only, used_to_the_full};

#[derive(Deserialize, JsonSchema)]
struct EchoArgs {
    text: String,
}

#[derive(Deserialize, JsonSchema)]
struct BlobArgs {
    bytes: usize,
}

/// An MCP server with an `echo` tool and a `blob` tool that returns text of a given size.
#[derive(Clone)]
struct Echo;

#[tool_router]
impl Echo {
    #[tool(description = "Echo the text back.")]
    fn echo(&self, Parameters(EchoArgs { text }): Parameters<EchoArgs>) -> String {
        format!("echo: {text}")
    }

    #[tool(description = "Text of the given size.")]
    fn blob(&self, Parameters(BlobArgs { bytes }): Parameters<BlobArgs>) -> String {
        "x".repeat(bytes)
    }
}

#[tool_handler]
impl ServerHandler for Echo {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
    }
}

/// What the HTTP fixture saw, and how it should misbehave.
#[derive(Default)]
struct Observed {
    requests: Mutex<Vec<(Method, HeaderMap)>>,
    /// Answer the next request that carries a session with 404, as a server that
    /// restarted or expired the session would.
    expire_session: AtomicBool,
    /// Answer every request with 401 and a challenge.
    demand_authorization: bool,
    /// Answer every request from now on with this status and challenge.
    refuse: Mutex<Option<(StatusCode, &'static str)>>,
    /// Answer `server/discover` with "method not found", as a server older than it does.
    reject_discover: bool,
}

impl Observed {
    fn count(&self, want: impl Fn(&Method, &HeaderMap) -> bool) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(method, headers)| want(method, headers))
            .count()
    }
}

async fn observe(State(observed): State<Arc<Observed>>, request: Request, next: Next) -> Response {
    observed
        .requests
        .lock()
        .unwrap()
        .push((request.method().clone(), request.headers().clone()));
    if observed.demand_authorization {
        let mut response = StatusCode::UNAUTHORIZED.into_response();
        response
            .headers_mut()
            .insert("www-authenticate", "Bearer realm=\"mcp\"".parse().unwrap());
        return response;
    }
    if let Some((status, challenge)) = *observed.refuse.lock().unwrap() {
        return (status, [("www-authenticate", challenge)]).into_response();
    }
    let has_session = request.headers().contains_key("mcp-session-id");
    if has_session
        && request.method() == Method::POST
        && observed.expire_session.swap(false, Ordering::SeqCst)
    {
        return StatusCode::NOT_FOUND.into_response();
    }
    if !observed.reject_discover || request.method() != Method::POST {
        return next.run(request).await;
    }
    let (parts, body) = request.into_parts();
    let bytes = axum::body::to_bytes(body, usize::MAX).await.unwrap();
    let message: serde_json::Value = serde_json::from_slice(&bytes).unwrap_or_default();
    if message["method"] == "server/discover" {
        let reply = json!({"jsonrpc": "2.0", "id": message["id"], "error": {"code": -32601, "message": "Method not found"}});
        return axum::Json(reply).into_response();
    }
    next.run(Request::from_parts(parts, axum::body::Body::from(bytes)))
        .await
}

struct Server {
    url: Url,
    observed: Arc<Observed>,
    stop: CancellationToken,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

async fn serve_mcp(observed: Observed) -> Server {
    serve_handler(observed, Echo).await
}

async fn serve_handler<H: ServerHandler + Clone>(observed: Observed, handler: H) -> Server {
    let stop = CancellationToken::new();
    let service: StreamableHttpService<H, LocalSessionManager> = StreamableHttpService::new(
        move || Ok(handler.clone()),
        Default::default(),
        StreamableHttpServerConfig::default().with_cancellation_token(stop.child_token()),
    );
    let observed = Arc::new(observed);
    let app = Router::new()
        .route_service("/mcp", service)
        .layer(middleware::from_fn_with_state(observed.clone(), observe));
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let url = Url::parse(&format!("http://{}/mcp", listener.local_addr().unwrap())).unwrap();
    let shutdown = stop.clone();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app)
            .with_graceful_shutdown(async move { shutdown.cancelled_owned().await })
            .await;
    });
    Server {
        url,
        observed,
        stop,
    }
}

fn request<'a>(
    url: &'a Url,
    secrets: &'a SecretsHandle,
    headers: &[(&str, &str)],
) -> RemoteRequest<'a> {
    RemoteRequest {
        call_timeout: crate::config::DEFAULT_CALL_TIMEOUT,
        server: "fixture",
        url,
        headers: headers
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect(),
        oauth: None,
        secrets,
        project_root: None,
        lock_dir: None,
        stale: Arc::<Stale>::default(),
        elicitation: Arc::new(ElicitationBridge::default()),
    }
}

async fn echoed(client: &Client, text: &str) -> String {
    let arguments = json!({ "text": text }).as_object().unwrap().clone();
    let result = client
        .call_tool(CallToolRequestParams::new("echo").with_arguments(arguments))
        .await
        .unwrap();
    serde_json::to_value(&result).unwrap()["content"][0]["text"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn tool_names(client: &Client) -> Vec<String> {
    client
        .list_all_tools()
        .await
        .unwrap()
        .into_iter()
        .map(|tool| tool.name.to_string())
        .collect()
}

/// A manager that holds `token` as its stored credential, as a login would have left it.
async fn manager_holding(url: &Url, token: Option<&str>) -> AuthorizationManager {
    let mut manager = AuthorizationManager::new_with_oauth_http_client(
        url.as_str(),
        oauth_http_client(url).unwrap(),
    )
    .await
    .unwrap();
    let store = InMemoryCredentialStore::new();
    if let Some(token) = token {
        let response: OAuthTokenResponse =
            serde_json::from_value(json!({"access_token": token, "token_type": "bearer"})).unwrap();
        store
            .save(StoredCredentials::new(
                "client".to_owned(),
                Some(response),
                Vec::new(),
                None,
            ))
            .await
            .unwrap();
    }
    manager.set_credential_store(store);
    manager
}

fn failure(result: Result<Client, StartError>) -> StartError {
    match result {
        Ok(_) => panic!("expected the start to fail"),
        Err(error) => error,
    }
}

#[tokio::test]
async fn remote_http_connects_lists_the_tools_and_calls_one() {
    let server = serve_mcp(Observed::default()).await;
    let secrets = SecretsHandle::new();
    let client = start_http(request(&server.url, &secrets, &[]))
        .await
        .unwrap();
    assert_eq!(tool_names(&client).await, ["blob", "echo"]);
    assert_eq!(echoed(&client, "hi").await, "echo: hi");
}

#[tokio::test]
async fn remote_http_a_server_of_any_protocol_version_is_used_to_the_full() {
    // Streamable HTTP came with the second version.
    for version in &ProtocolVersion::KNOWN_VERSIONS[1..] {
        let server = serve_handler(Observed::default(), Arc::new(knows_only(version))).await;
        let secrets = SecretsHandle::new();
        let request = request(&server.url, &secrets, &[]);
        let stale = Arc::clone(&request.stale);
        let client =
            (start_http(request).await).unwrap_or_else(|error| panic!("{version}: {error:?}"));
        used_to_the_full(&client, &stale, version).await;
    }
}

#[tokio::test]
async fn remote_http_a_configured_header_reaches_the_server_on_every_request() {
    let server = serve_mcp(Observed::default()).await;
    let secrets = SecretsHandle::new();
    let client = start_http(request(&server.url, &secrets, &[("X-Api-Key", "k1")]))
        .await
        .unwrap();
    echoed(&client, "hi").await;
    let all = server.observed.count(|_, _| true);
    let with_key = server
        .observed
        .count(|_, headers| headers.get("x-api-key").is_some_and(|value| value == "k1"));
    assert!(all >= 2, "expected the handshake and a call, saw {all}");
    assert_eq!(with_key, all);
}

#[tokio::test]
async fn remote_http_a_server_that_answers_401_with_a_challenge_needs_authorization() {
    let server = serve_mcp(Observed {
        demand_authorization: true,
        ..Observed::default()
    })
    .await;
    let secrets = SecretsHandle::new();
    let error = failure(start_http(request(&server.url, &secrets, &[])).await);
    assert!(matches!(error, StartError::AuthRequired), "{error:?}");
}

#[tokio::test]
async fn remote_http_a_header_the_http_types_refuse_fails_the_start_for_good_without_its_value() {
    let server = serve_mcp(Observed::default()).await;
    let secrets = SecretsHandle::new();
    let bad_name = failure(
        start_http(request(
            &server.url,
            &secrets,
            &[("bad name", "s3cret-value")],
        ))
        .await,
    );
    let bad_value = failure(
        start_http(request(
            &server.url,
            &secrets,
            &[("X-Api-Key", "s3cret\nvalue")],
        ))
        .await,
    );
    let StartError::Permanent(name) = bad_name else {
        panic!("expected a permanent failure");
    };
    let StartError::Permanent(value) = bad_value else {
        panic!("expected a permanent failure");
    };
    assert!(
        name.contains("bad name") && !name.contains("s3cret"),
        "{name}"
    );
    assert!(
        value.contains("X-Api-Key") && !value.contains("s3cret"),
        "{value}"
    );
    assert_eq!(server.observed.count(|_, _| true), 0, "nothing was sent");
}

#[tokio::test]
async fn remote_http_a_session_the_server_dropped_is_started_again_and_the_call_succeeds() {
    let server = serve_mcp(Observed {
        reject_discover: true,
        ..Observed::default()
    })
    .await;
    let secrets = SecretsHandle::new();
    let client = start_http(request(&server.url, &secrets, &[]))
        .await
        .unwrap();
    let sessionless_posts = |observed: &Observed| {
        observed.count(|method, headers| {
            method == Method::POST && !headers.contains_key("mcp-session-id")
        })
    };
    let handshakes_before = sessionless_posts(&server.observed);
    server.observed.expire_session.store(true, Ordering::SeqCst);
    assert_eq!(echoed(&client, "after").await, "echo: after");
    assert!(
        sessionless_posts(&server.observed) > handshakes_before,
        "no new handshake"
    );
}

#[tokio::test]
async fn remote_http_a_tool_result_over_the_size_limit_fails_the_call_without_hanging() {
    let server = serve_mcp(Observed::default()).await;
    let secrets = SecretsHandle::new();
    let client = start_http(request(&server.url, &secrets, &[]))
        .await
        .unwrap();
    let arguments = json!({ "bytes": 17 * 1024 * 1024 })
        .as_object()
        .unwrap()
        .clone();
    let call = client.call_tool(CallToolRequestParams::new("blob").with_arguments(arguments));
    let result = tokio::time::timeout(Duration::from_secs(30), call)
        .await
        .expect("the call hung");
    assert!(result.is_err());
}

#[tokio::test]
async fn remote_http_a_server_that_is_not_listening_is_a_failure_worth_retrying() {
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let url = Url::parse(&format!("http://{}/mcp", listener.local_addr().unwrap())).unwrap();
    drop(listener);
    let secrets = SecretsHandle::new();
    let error = failure(start_http(request(&url, &secrets, &[])).await);
    assert!(
        matches!(error, StartError::Failed(_) | StartError::Ended(_)),
        "{error:?}"
    );
}

#[tokio::test]
async fn remote_sse_connects_falls_back_to_initialize_and_calls_a_tool() {
    let legacy = Legacy::start(Behavior::default()).await;
    let url = Url::parse(&legacy.url).unwrap();
    let secrets = SecretsHandle::new();
    let client = start_sse(request(&url, &secrets, &[("X-Api-Key", "k1")]))
        .await
        .unwrap();
    assert_eq!(tool_names(&client).await, ["echo"]);
    assert_eq!(echoed(&client, "hi").await, "echo: hi");
    legacy.with_seen(|seen| {
        let methods: Vec<_> = seen
            .posts
            .iter()
            .filter_map(|(_, body)| body["method"].as_str())
            .collect();
        assert_eq!(
            &methods[..3],
            ["server/discover", "initialize", "notifications/initialized"]
        );
        assert!(
            seen.posts
                .iter()
                .all(|(headers, _)| headers["x-api-key"] == "k1")
        );
    });
}

#[tokio::test]
async fn remote_sse_a_401_on_the_stream_or_on_a_post_needs_authorization() {
    for behavior in [
        Behavior {
            stream_status: StatusCode::UNAUTHORIZED,
            ..Behavior::default()
        },
        Behavior {
            post_status: StatusCode::UNAUTHORIZED,
            ..Behavior::default()
        },
    ] {
        let legacy = Legacy::start(behavior).await;
        let url = Url::parse(&legacy.url).unwrap();
        let secrets = SecretsHandle::new();
        let error = failure(start_sse(request(&url, &secrets, &[])).await);
        assert!(matches!(error, StartError::AuthRequired), "{error:?}");
    }
}

#[tokio::test]
async fn remote_sse_an_endpoint_on_another_origin_fails_the_start_for_good_and_sends_nothing_there()
{
    let elsewhere = Legacy::start(Behavior::default()).await;
    let legacy = Legacy::start(Behavior {
        endpoint: Some(format!("{}/messages", elsewhere.origin())),
        ..Behavior::default()
    })
    .await;
    let url = Url::parse(&legacy.url).unwrap();
    let secrets = SecretsHandle::new();
    let error = failure(start_sse(request(&url, &secrets, &[("X-Api-Key", "k1")])).await);
    assert!(
        matches!(error, StartError::Permanent(ref why) if why.contains("another origin")),
        "{error:?}"
    );
    assert!(elsewhere.with_seen(|seen| seen.posts.is_empty()));
}

#[tokio::test]
async fn remote_sse_a_stream_with_no_endpoint_event_fails_the_start_for_good() {
    let legacy = Legacy::start(Behavior {
        endpoint: None,
        ..Behavior::default()
    })
    .await;
    let url = Url::parse(&legacy.url).unwrap();
    let secrets = SecretsHandle::new();
    let error = failure(
        connect_sse(
            request(&url, &secrets, &[]),
            None,
            Duration::from_millis(100),
        )
        .await,
    );
    assert!(
        matches!(error, StartError::Permanent(ref why) if why.contains("endpoint")),
        "{error:?}"
    );
}

#[tokio::test]
async fn remote_sse_the_stream_ending_closes_the_client() {
    let legacy = Legacy::start(Behavior::default()).await;
    let url = Url::parse(&legacy.url).unwrap();
    let secrets = SecretsHandle::new();
    let client = start_sse(request(&url, &secrets, &[])).await.unwrap();
    assert!(!client.is_transport_closed());
    legacy.end_stream();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !client.is_transport_closed() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("the client stayed open after its stream ended");
}

#[tokio::test]
async fn remote_sse_a_server_that_is_not_listening_is_a_failure_worth_retrying() {
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let url = Url::parse(&format!("http://{}/sse", listener.local_addr().unwrap())).unwrap();
    drop(listener);
    let secrets = SecretsHandle::new();
    let error = failure(start_sse(request(&url, &secrets, &[])).await);
    assert!(
        matches!(error, StartError::Failed(_) | StartError::Ended(_)),
        "{error:?}"
    );
}

#[tokio::test]
async fn remote_http_a_stored_token_is_sent_with_every_request() {
    let server = serve_mcp(Observed::default()).await;
    let secrets = SecretsHandle::new();
    let manager = manager_holding(&server.url, Some("tok1")).await;
    let client = connect_http(request(&server.url, &secrets, &[]), Some(manager))
        .await
        .unwrap();
    echoed(&client, "hi").await;
    let all = server.observed.count(|_, _| true);
    let with_token = server.observed.count(|_, headers| {
        headers
            .get("authorization")
            .is_some_and(|value| value == "Bearer tok1")
    });
    assert!(all >= 2, "expected the handshake and a call, saw {all}");
    assert_eq!(with_token, all);
}

#[tokio::test]
async fn remote_http_a_manager_with_no_credentials_sends_requests_bare() {
    let server = serve_mcp(Observed::default()).await;
    let secrets = SecretsHandle::new();
    let manager = manager_holding(&server.url, None).await;
    let client = connect_http(request(&server.url, &secrets, &[]), Some(manager))
        .await
        .unwrap();
    echoed(&client, "hi").await;
    assert_eq!(
        server
            .observed
            .count(|_, headers| headers.contains_key("authorization")),
        0
    );
}

#[tokio::test]
async fn remote_sse_a_stored_token_is_sent_on_the_stream_and_with_every_post() {
    let legacy = Legacy::start(Behavior::default()).await;
    let url = Url::parse(&legacy.url).unwrap();
    let secrets = SecretsHandle::new();
    let manager = manager_holding(&url, Some("tok1")).await;
    let client = connect_sse(
        request(&url, &secrets, &[]),
        Some(manager),
        ENDPOINT_TIMEOUT,
    )
    .await
    .unwrap();
    echoed(&client, "hi").await;
    legacy.with_seen(|seen| {
        assert_eq!(seen.streams[0]["authorization"], "Bearer tok1");
        assert!(seen.posts.len() >= 3);
        assert!(
            seen.posts
                .iter()
                .all(|(headers, _)| headers["authorization"] == "Bearer tok1")
        );
    });
}

#[tokio::test]
async fn remote_sse_a_manager_with_no_credentials_sends_requests_bare() {
    let legacy = Legacy::start(Behavior::default()).await;
    let url = Url::parse(&legacy.url).unwrap();
    let secrets = SecretsHandle::new();
    let manager = manager_holding(&url, None).await;
    connect_sse(
        request(&url, &secrets, &[]),
        Some(manager),
        ENDPOINT_TIMEOUT,
    )
    .await
    .unwrap();
    legacy.with_seen(|seen| {
        assert!(!seen.streams[0].contains_key("authorization"));
        assert!(
            seen.posts
                .iter()
                .all(|(headers, _)| !headers.contains_key("authorization"))
        );
    });
}

#[tokio::test]
async fn remote_sse_a_manager_whose_refresh_fails_fails_the_start_with_the_reason() {
    let legacy = Legacy::start(Behavior::default()).await;
    let url = Url::parse(&legacy.url).unwrap();
    let secrets = SecretsHandle::new();
    let mut manager = manager_holding(&url, Some("tok1")).await;
    manager.set_credential_store(FailingStore);
    let error = failure(
        connect_sse(
            request(&url, &secrets, &[]),
            Some(manager),
            ENDPOINT_TIMEOUT,
        )
        .await,
    );
    assert!(
        matches!(error, StartError::Failed(ref why) if why.contains("store is locked")),
        "{error:?}"
    );
}

#[derive(Debug)]
struct FailingStore;

#[async_trait::async_trait]
impl CredentialStore for FailingStore {
    async fn load(&self) -> Result<Option<StoredCredentials>, rmcp::transport::auth::AuthError> {
        Err(rmcp::transport::auth::AuthError::CredentialStoreError(
            "store is locked".to_owned(),
        ))
    }

    async fn save(&self, _: StoredCredentials) -> Result<(), rmcp::transport::auth::AuthError> {
        Ok(())
    }

    async fn clear(&self) -> Result<(), rmcp::transport::auth::AuthError> {
        Ok(())
    }
}

#[test]
fn remote_headers_become_http_header_pairs_marked_sensitive() {
    let pairs = custom_headers(&[("X-Api-Key".to_owned(), "k1".to_owned())]).unwrap();
    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs[0].0, "x-api-key");
    assert_eq!(pairs[0].1, "k1");
    assert!(pairs[0].1.is_sensitive());
}

#[test]
fn remote_no_headers_is_no_pairs() {
    assert!(custom_headers(&[]).unwrap().is_empty());
}

#[test]
fn remote_a_login_error_from_the_oauth_setup_needs_authorization_and_any_other_is_a_failure() {
    assert!(matches!(
        setup_failed(McpError::needs_login("linear")),
        StartError::AuthRequired
    ));
    // It says itself what to do, as it does for a header, and does not go away by waiting.
    let missing = McpError::missing_secret("linear", "linear-secret");
    let StartError::Known(known) = setup_failed(missing.clone()) else {
        panic!("expected the error as it is");
    };
    assert_eq!(known, missing);
    let StartError::Failed(why) = setup_failed(McpError::connect("linear", "no answer")) else {
        panic!("expected a retryable failure");
    };
    assert!(why.contains("no answer"), "{why}");
}

#[tokio::test]
async fn remote_http_a_login_that_stops_being_enough_says_what_to_do() {
    let fixture = serve_mcp(Observed::default()).await;
    let url = fixture.url.as_str();
    let entry = json!({"type": "http", "url": url, "insecure": true});
    let mut configured = crate::testing::entry(
        "fixture",
        servo_agent_plugin_sdk::ConfigScope::User,
        "/config.json",
    );
    configured.def = crate::config::parse_server("fixture", &entry, "/config.json").unwrap();
    let transports = Arc::new(crate::connection::Transports);
    let server = crate::connection::Server::new(configured, SecretsHandle::new(), transports);
    server.tools().await.unwrap();
    let call = || server.call("echo", serde_json::Map::new());

    let challenge = "Bearer error=\"insufficient_scope\", scope=\"files:read files:write\"";
    *fixture.observed.refuse.lock().unwrap() = Some((StatusCode::FORBIDDEN, challenge));
    let error = call().await.unwrap_err();
    assert_eq!(
        error.problem(),
        "mcp server fixture needs a login with more access: files:read files:write"
    );
    assert!(error.hint().contains("oauth.scopes"), "{}", error.hint());

    *fixture.observed.refuse.lock().unwrap() = Some((StatusCode::UNAUTHORIZED, "Bearer"));
    let error = call().await.unwrap_err();
    assert_eq!(error.kind(), Kind::NeedsLogin, "{}", error.problem());
}
