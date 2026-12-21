//! HTTP for remote servers: the Streamable HTTP client and the OAuth HTTP client.
//!
//! Adapted from rmcp 3.16.0 (Apache-2.0), src/transport/common/reqwest/streamable_http_client.rs
//! and src/transport/common/client_side_http.rs; reqwest 0.13 replaced by 0.12.
//!
//! What changed from rmcp's code, and why:
//!
//! - rmcp implements its client traits for its own `reqwest` 0.13, which needs a TLS
//!   feature that links aws-lc. These implementations run on the workspace `reqwest` 0.12
//!   (rustls, compiled-in roots, ring).
//! - 0.12 is built without its `json` and `charset` features here, so the request body is
//!   serialized by hand and an error body is decoded as lossy UTF-8.
//! - The error type is a local newtype: rmcp's `From<reqwest::Error>` is for its own
//!   `reqwest`, and the orphan rule stops this crate from adding one for 0.12.
//! - The SSE event size limit is a stream adapter over the response rather than a
//!   `pin-project` struct, which keeps `bytes` out of this crate's dependencies.
//! - The OAuth client applies rmcp's public `OAuthAddressPolicy` through a DNS resolver of
//!   this crate's own; rmcp's resolver is private.

use std::collections::HashMap;
use std::fmt;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use futures::stream::BoxStream;
use futures::{Stream, StreamExt, TryStreamExt};
use http::header::{ACCEPT, CONTENT_TYPE, RETRY_AFTER, WWW_AUTHENTICATE};
use http::{HeaderName, HeaderValue, StatusCode};
use reqwest::dns::{Addrs, Name, Resolve, Resolving};
use rmcp::model::{ClientJsonRpcMessage, ClientRequest, ErrorData, ServerJsonRpcMessage};
use rmcp::transport::auth::{
    OAuthAddressPolicy, OAuthHttpClient, OAuthHttpClientError, OAuthHttpClientFuture,
    OAuthHttpRedirectPolicy, OAuthHttpRequest,
};
use rmcp::transport::streamable_http_client::{
    AuthRequiredError, HttpStatusError, InsufficientScopeError, SseError, StreamableHttpClient,
    StreamableHttpError, StreamableHttpPostResponse, StreamableHttpResponseLimits,
};
use sse_stream::{Sse, SseStream};
use url::Url;

/// Why an HTTP call failed, without the URL: it may carry a credential in its query.
#[derive(Debug)]
pub(crate) struct HttpError(Box<dyn std::error::Error + Send + Sync>);

impl From<reqwest::Error> for HttpError {
    fn from(error: reqwest::Error) -> Self {
        Self(Box::new(error.without_url()))
    }
}

impl fmt::Display for HttpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for HttpError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.0.source()
    }
}

/// What the Streamable HTTP client's calls fail with.
type Failure = StreamableHttpError<HttpError>;

/// The Streamable HTTP client, on the workspace `reqwest`.
#[derive(Clone, Debug)]
pub(crate) struct HttpClient {
    client: reqwest::Client,
    idle_timeout: Duration,
}

/// How long opening a connection may take. There is no total timeout: a reply streams for
/// as long as the tool behind it runs.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);

/// How long a TCP connection may sit silent before keepalive probes check it.
const TCP_KEEPALIVE: Duration = Duration::from_secs(30);

/// How often the probes are sent.
const TCP_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(15);

/// How many unacknowledged probes end a half-open TCP connection.
const TCP_KEEPALIVE_RETRIES: u32 = 3;

/// How long an SSE response may send no bytes before its stream is ended.
///
/// A valid call can run without interim events for as long as the connection layer's call
/// timeout of 120 seconds, so the idle limit matches it; the call timeout bounds the POST
/// stream, and this bounds a listener GET or a POST whose peer vanished without closing
/// the socket.
pub(crate) const SSE_IDLE_TIMEOUT: Duration = Duration::from_secs(120);

/// The most redirects one request follows.
const MAX_REDIRECTS: usize = 10;

/// Follow only same-origin 307 and 308 redirects.
///
/// Those keep the method and body, so the JSON-RPC message arrives intact. A 301, 302, or
/// 303 would turn the POST into a GET and lose the message, and a redirect to another
/// origin would send the session id and the configured headers, which may hold an API key,
/// to a host the config never named.
fn same_origin_redirects() -> reqwest::redirect::Policy {
    reqwest::redirect::Policy::custom(|attempt| {
        let keeps_the_body = matches!(
            attempt.status(),
            StatusCode::TEMPORARY_REDIRECT | StatusCode::PERMANENT_REDIRECT
        );
        let same_origin = attempt
            .previous()
            .first()
            .is_some_and(|original| original.origin() == attempt.url().origin());
        if !keeps_the_body || !same_origin {
            attempt.stop()
        } else if attempt.previous().len() > MAX_REDIRECTS {
            attempt.error(format!("followed more than {MAX_REDIRECTS} redirects"))
        } else {
            attempt.follow()
        }
    })
}

impl HttpClient {
    pub(crate) fn new() -> Result<Self, reqwest::Error> {
        Self::with_idle_timeout(SSE_IDLE_TIMEOUT)
    }

    fn with_idle_timeout(idle_timeout: Duration) -> Result<Self, reqwest::Error> {
        Ok(Self {
            client: client_builder().redirect(same_origin_redirects()).build()?,
            idle_timeout,
        })
    }
}

/// The media type of a `Content-Type` value: the text before the first `;`, trimmed.
///
/// Media types compare without regard to case and parameters such as `charset` do not
/// change the type, so a byte-prefix check would refuse `Application/JSON`.
pub(crate) fn media_type_is(value: &[u8], expected: &str) -> bool {
    value
        .split(|byte| *byte == b';')
        .next()
        .and_then(|essence| std::str::from_utf8(essence).ok())
        .is_some_and(|essence| {
            essence
                .trim_matches([' ', '\t'])
                .eq_ignore_ascii_case(expected)
        })
}

/// The `scope=` parameter of a `WWW-Authenticate` challenge, quoted or bare.
fn scope_of_challenge(challenge: &str) -> Option<String> {
    let start = challenge.to_ascii_lowercase().find("scope=")? + "scope=".len();
    let value = &challenge[start..];
    let scope = match value.strip_prefix('"') {
        Some(quoted) => quoted.split_once('"')?.0,
        None => value
            .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
            .next()
            .unwrap_or_default(),
    };
    (!scope.is_empty()).then(|| scope.to_owned())
}

pub(crate) const EVENT_STREAM: &str = "text/event-stream";
pub(crate) const JSON: &str = "application/json";
const HEADER_SESSION_ID: &str = "Mcp-Session-Id";
const HEADER_LAST_EVENT_ID: &str = "Last-Event-Id";

/// The most one SSE event may hold. Tool results ride in events, so this is the cap on a
/// result's size; it matches rmcp's default.
pub(crate) const MAX_SSE_EVENT_SIZE: usize = 16 * 1024 * 1024;

/// How much of a `Retry-After` value is kept; a server cannot make a failure carry more.
const MAX_RETRY_AFTER_BYTES: usize = 128;

const READ_FAILED: &str = "<failed to read response body>";

/// A client that opens connections within [`CONNECT_TIMEOUT`], checks silent TCP
/// connections with keepalive probes, and has no total timeout.
pub(crate) fn client_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .tcp_keepalive(Some(TCP_KEEPALIVE))
        .tcp_keepalive_interval(Some(TCP_KEEPALIVE_INTERVAL))
        .tcp_keepalive_retries(Some(TCP_KEEPALIVE_RETRIES))
}

fn client_error(error: reqwest::Error) -> Failure {
    StreamableHttpError::Client(error.into())
}

/// Headers the transport sets itself. `MCP-Protocol-Version` is not listed: rmcp's worker
/// sets it after the handshake and a configured one is harmless.
fn refuse_owned_header(name: &HeaderName) -> Result<(), Failure> {
    if matches!(name.as_str(), "accept" | "mcp-session-id" | "last-event-id") {
        return Err(StreamableHttpError::ReservedHeaderConflict(
            name.to_string(),
        ));
    }
    Ok(())
}

fn apply_custom_headers(
    mut request: reqwest::RequestBuilder,
    headers: HashMap<HeaderName, HeaderValue>,
) -> Result<reqwest::RequestBuilder, Failure> {
    for (name, value) in headers {
        refuse_owned_header(&name)?;
        request = request.header(name, value);
    }
    Ok(request)
}

/// A 401 or 403 that carries a `WWW-Authenticate` challenge, as the error that asks for it.
fn reject_auth_challenge(response: &reqwest::Response) -> Result<(), Failure> {
    let status = response.status();
    if !matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        return Ok(());
    }
    let Some(challenge) = response.headers().get(WWW_AUTHENTICATE) else {
        return Ok(());
    };
    let challenge = challenge
        .to_str()
        .map_err(|_| {
            StreamableHttpError::UnexpectedServerResponse(
                "invalid www-authenticate header value".into(),
            )
        })?
        .to_owned();
    Err(if status == StatusCode::UNAUTHORIZED {
        StreamableHttpError::AuthRequired(AuthRequiredError::new(challenge))
    } else {
        let scope = scope_of_challenge(&challenge);
        StreamableHttpError::InsufficientScope(InsufficientScopeError::new(challenge, scope))
    })
}

/// A rate limit or server error as its status and `Retry-After`, with no body, URL, or
/// other header, which could carry something that should not be logged.
fn status_error(status: StatusCode, headers: &http::HeaderMap) -> Option<HttpStatusError> {
    if status != StatusCode::TOO_MANY_REQUESTS && !status.is_server_error() {
        return None;
    }
    let retry_after = headers
        .get(RETRY_AFTER)
        .filter(|value| value.as_bytes().len() <= MAX_RETRY_AFTER_BYTES)
        .and_then(|value| std::str::from_utf8(value.as_bytes()).ok())
        .map(str::to_owned);
    Some(HttpStatusError::new(status.as_u16(), retry_after))
}

/// A `server/discover` a server without sessions rejected, as the JSON-RPC error that lets
/// the handshake fall back to `initialize`.
///
/// Servers that do not know the method often answer with a bare HTTP 4xx and no JSON-RPC
/// body, or with an id the client cannot correlate, so the error is rebuilt around the
/// request's own id. Authentication failures and server errors keep their own paths.
fn legacy_discover_response(
    message: &ClientJsonRpcMessage,
    session_was_attached: bool,
    status: StatusCode,
    body: &str,
) -> Option<StreamableHttpPostResponse> {
    if session_was_attached
        || !status.is_client_error()
        || matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)
    {
        return None;
    }
    let ClientJsonRpcMessage::Request(request) = message else {
        return None;
    };
    if !matches!(request.request, ClientRequest::DiscoverRequest(_)) {
        return None;
    }
    let error = match serde_json::from_str::<ServerJsonRpcMessage>(body) {
        Ok(ServerJsonRpcMessage::Error(error)) => error.error,
        _ => ErrorData::invalid_request(
            format!("server/discover rejected with HTTP {status}: {body}"),
            None,
        ),
    };
    Some(StreamableHttpPostResponse::Json(
        ServerJsonRpcMessage::error(error, Some(request.id.clone())),
        None,
    ))
}

/// Why an event stream ended early.
#[derive(Debug)]
enum EventStreamError {
    TooLarge(usize),
    Idle(Duration),
    Body(reqwest::Error),
}

impl fmt::Display for EventStreamError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLarge(max) => write!(f, "SSE event exceeded the maximum size of {max} bytes"),
            Self::Idle(timeout) => write!(f, "no data from the server for {timeout:?}"),
            Self::Body(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for EventStreamError {}

/// The events of an SSE response, ending with an error when one event outgrows
/// `max_event_size` or the server sends no bytes for `idle_timeout`.
pub(crate) fn event_stream(
    response: reqwest::Response,
    max_event_size: usize,
    idle_timeout: Duration,
) -> BoxStream<'static, Result<Sse, SseError>> {
    let state = (
        response.bytes_stream(),
        EventSizeLimiter::new(max_event_size),
        false,
    );
    let chunks =
        futures::stream::unfold(state, move |(mut bytes, mut limiter, failed)| async move {
            if failed {
                return None;
            }
            let item = match tokio::time::timeout(idle_timeout, bytes.next()).await {
                Err(_) => Err(EventStreamError::Idle(idle_timeout)),
                Ok(None) => return None,
                Ok(Some(Ok(chunk))) => limiter
                    .observe(&chunk)
                    .map(|()| chunk)
                    .map_err(|EventTooLarge| EventStreamError::TooLarge(max_event_size)),
                Ok(Some(Err(error))) => Err(EventStreamError::Body(error.without_url())),
            };
            let failed = item.is_err();
            Some((item, (bytes, limiter, failed)))
        });
    SseStream::from_bytes_stream(chunks).boxed()
}

impl StreamableHttpClient for HttpClient {
    type Error = HttpError;

    async fn post_message(
        &self,
        uri: Arc<str>,
        message: ClientJsonRpcMessage,
        session_id: Option<Arc<str>>,
        auth_token: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<StreamableHttpPostResponse, Failure> {
        self.post_message_with_response_limits(
            uri,
            message,
            session_id,
            auth_token,
            custom_headers,
            StreamableHttpResponseLimits::default(),
        )
        .await
    }

    async fn post_message_with_max_sse_event_size(
        &self,
        uri: Arc<str>,
        message: ClientJsonRpcMessage,
        session_id: Option<Arc<str>>,
        auth_token: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
        max_sse_event_size: usize,
    ) -> Result<StreamableHttpPostResponse, Failure> {
        let mut limits = StreamableHttpResponseLimits::default();
        limits.max_sse_event_size = max_sse_event_size;
        self.post_message_with_response_limits(
            uri,
            message,
            session_id,
            auth_token,
            custom_headers,
            limits,
        )
        .await
    }

    async fn post_message_with_response_limits(
        &self,
        uri: Arc<str>,
        message: ClientJsonRpcMessage,
        session_id: Option<Arc<str>>,
        auth_token: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
        limits: StreamableHttpResponseLimits,
    ) -> Result<StreamableHttpPostResponse, Failure> {
        let mut request = self
            .client
            .post(uri.as_ref())
            .header(ACCEPT, [EVENT_STREAM, JSON].join(", "))
            .header(CONTENT_TYPE, JSON);
        if let Some(token) = auth_token {
            request = request.bearer_auth(token);
        }
        request = apply_custom_headers(request, custom_headers)?;
        let session_was_attached = session_id.is_some();
        if let Some(session_id) = session_id {
            request = request.header(HEADER_SESSION_ID, session_id.as_ref());
        }
        let response = request
            .body(serde_json::to_vec(&message)?)
            .send()
            .await
            .map_err(client_error)?;
        reject_auth_challenge(&response)?;
        let status = response.status();
        if matches!(status, StatusCode::ACCEPTED | StatusCode::NO_CONTENT) {
            return Ok(StreamableHttpPostResponse::Accepted);
        }
        if status == StatusCode::NOT_FOUND && session_was_attached {
            return Err(StreamableHttpError::SessionExpired);
        }
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .map(|value| String::from_utf8_lossy(value.as_bytes()).into_owned());
        let is_json = content_type
            .as_deref()
            .is_some_and(|value| media_type_is(value.as_bytes(), JSON));
        // A rate limit, or a server error that is not JSON, is reported without reading its
        // body. A JSON server error is read within the JSON limit, to keep a JSON-RPC error.
        let failure = status_error(status, response.headers());
        if let Some(error) = &failure
            && (!is_json || status == StatusCode::TOO_MANY_REQUESTS)
        {
            return Err(StreamableHttpError::HttpStatus(HttpStatusError::new(
                error.status,
                error.retry_after.clone(),
            )));
        }
        let content_length = response.content_length();
        let reply_session = response
            .headers()
            .get(HEADER_SESSION_ID)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        // Nothing in the reply to a notification or a response is needed, and some servers
        // answer with an empty 200 where the spec says 202.
        let awaits_no_response = !matches!(message, ClientJsonRpcMessage::Request(_));
        if status.is_success() && content_length == Some(0) && awaits_no_response {
            return Ok(StreamableHttpPostResponse::Accepted);
        }
        if !status.is_success() {
            let is_auth_failure =
                matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN);
            let diagnostic = if is_json && !is_auth_failure {
                match read_bounded_body(
                    response.bytes_stream(),
                    content_length,
                    limits.max_json_response_size,
                )
                .await
                {
                    Ok(raw) => {
                        let text = String::from_utf8_lossy(&raw);
                        if let Ok(error @ ServerJsonRpcMessage::Error(_)) =
                            serde_json::from_slice(&raw)
                        {
                            return Ok(legacy_discover_response(
                                &message,
                                session_was_attached,
                                status,
                                &text,
                            )
                            .unwrap_or(StreamableHttpPostResponse::Json(error, reply_session)));
                        }
                        String::from_utf8_lossy(
                            &raw[..raw.len().min(limits.max_error_response_size)],
                        )
                        .into_owned()
                    }
                    Err(error @ StreamableHttpError::ResponseBodyTooLarge { .. }) => {
                        return Err(failure.map_or(error, StreamableHttpError::from));
                    }
                    Err(StreamableHttpError::Client(_)) => READ_FAILED.to_owned(),
                    Err(error) => return Err(error),
                }
            } else {
                match read_truncated_body(response.bytes_stream(), limits.max_error_response_size)
                    .await
                {
                    Ok(prefix) => String::from_utf8_lossy(&prefix).into_owned(),
                    Err(StreamableHttpError::Client(_)) => READ_FAILED.to_owned(),
                    Err(error) => return Err(error),
                }
            };
            if let Some(reply) =
                legacy_discover_response(&message, session_was_attached, status, &diagnostic)
            {
                return Ok(reply);
            }
            if let Some(error) = failure {
                return Err(error.into());
            }
            return Err(StreamableHttpError::UnexpectedServerResponse(
                format!("HTTP {status}: {diagnostic}").into(),
            ));
        }
        match content_type.as_deref() {
            Some(value) if media_type_is(value.as_bytes(), EVENT_STREAM) => {
                Ok(StreamableHttpPostResponse::Sse(
                    event_stream(response, limits.max_sse_event_size, self.idle_timeout),
                    reply_session,
                ))
            }
            Some(value) if media_type_is(value.as_bytes(), JSON) => {
                let body = read_bounded_body(
                    response.bytes_stream(),
                    content_length,
                    limits.max_json_response_size,
                )
                .await?;
                match serde_json::from_slice::<ServerJsonRpcMessage>(&body) {
                    Ok(parsed) => Ok(StreamableHttpPostResponse::Json(parsed, reply_session)),
                    Err(_) if awaits_no_response => Ok(StreamableHttpPostResponse::Accepted),
                    Err(error) => Err(StreamableHttpError::UnexpectedServerResponse(
                        format!("could not parse the JSON reply: {error}").into(),
                    )),
                }
            }
            _ if awaits_no_response => Ok(StreamableHttpPostResponse::Accepted),
            _ => Err(StreamableHttpError::UnexpectedContentType(content_type)),
        }
    }

    async fn delete_session(
        &self,
        uri: Arc<str>,
        session_id: Arc<str>,
        auth_token: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<(), Failure> {
        let mut request = self
            .client
            .delete(uri.as_ref())
            .header(HEADER_SESSION_ID, session_id.as_ref());
        if let Some(token) = auth_token {
            request = request.bearer_auth(token);
        }
        let response = apply_custom_headers(request, custom_headers)?
            .send()
            .await
            .map_err(client_error)?;
        // A server that keeps no sessions answers 405: there is nothing to close.
        if response.status() == StatusCode::METHOD_NOT_ALLOWED {
            return Ok(());
        }
        response.error_for_status().map_err(client_error)?;
        Ok(())
    }

    async fn get_stream(
        &self,
        uri: Arc<str>,
        session_id: Option<Arc<str>>,
        last_event_id: Option<String>,
        auth_token: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
    ) -> Result<BoxStream<'static, Result<Sse, SseError>>, Failure> {
        self.get_stream_with_max_sse_event_size(
            uri,
            session_id,
            last_event_id,
            auth_token,
            custom_headers,
            MAX_SSE_EVENT_SIZE,
        )
        .await
    }

    async fn get_stream_with_max_sse_event_size(
        &self,
        uri: Arc<str>,
        session_id: Option<Arc<str>>,
        last_event_id: Option<String>,
        auth_token: Option<String>,
        custom_headers: HashMap<HeaderName, HeaderValue>,
        max_sse_event_size: usize,
    ) -> Result<BoxStream<'static, Result<Sse, SseError>>, Failure> {
        let mut request = self
            .client
            .get(uri.as_ref())
            .header(ACCEPT, [EVENT_STREAM, JSON].join(", "));
        let session_was_attached = session_id.is_some();
        if let Some(session_id) = session_id {
            request = request.header(HEADER_SESSION_ID, session_id.as_ref());
        }
        if let Some(last_event_id) = last_event_id {
            request = request.header(HEADER_LAST_EVENT_ID, last_event_id);
        }
        if let Some(token) = auth_token {
            request = request.bearer_auth(token);
        }
        let response = apply_custom_headers(request, custom_headers)?
            .send()
            .await
            .map_err(client_error)?;
        let status = response.status();
        if status == StatusCode::METHOD_NOT_ALLOWED {
            return Err(StreamableHttpError::ServerDoesNotSupportSse);
        }
        if status == StatusCode::NOT_FOUND && session_was_attached {
            return Err(StreamableHttpError::SessionExpired);
        }
        reject_auth_challenge(&response)?;
        if let Some(error) = status_error(status, response.headers()) {
            return Err(error.into());
        }
        let response = response.error_for_status().map_err(client_error)?;
        let content_type = response
            .headers()
            .get(CONTENT_TYPE)
            .map(|value| value.as_bytes());
        if !content_type
            .is_some_and(|value| media_type_is(value, EVENT_STREAM) || media_type_is(value, JSON))
        {
            return Err(StreamableHttpError::UnexpectedContentType(
                content_type.map(|value| String::from_utf8_lossy(value).into_owned()),
            ));
        }
        Ok(event_stream(
            response,
            max_sse_event_size,
            self.idle_timeout,
        ))
    }
}

/// How long an OAuth request may take when the request names no limit.
const OAUTH_TIMEOUT: Duration = Duration::from_secs(30);

/// The most an OAuth response body may hold.
const MAX_OAUTH_BODY_BYTES: usize = 1024 * 1024;

/// The OAuth HTTP client for a server at `base_url`: discovery, registration, and token
/// requests all go through it.
///
/// Addresses are filtered as rmcp's own client filters them (see [`OAuthAddressPolicy`]):
/// a host the metadata names may be public, loopback only when the server itself is on
/// loopback, and private only when the server itself is on a private address.
pub(crate) fn oauth_http_client(
    base_url: &Url,
) -> Result<Arc<dyn OAuthHttpClient>, reqwest::Error> {
    let proxies = PROXY_VARIABLES
        .iter()
        .filter_map(|name| std::env::var(name).ok());
    Ok(Arc::new(OAuthHttp::new(
        base_url,
        Arc::new(SystemLookup),
        proxy_hosts(proxies),
    )?))
}

/// The environment variables a proxy is configured through.
const PROXY_VARIABLES: [&str; 6] = [
    "HTTP_PROXY",
    "http_proxy",
    "HTTPS_PROXY",
    "https_proxy",
    "ALL_PROXY",
    "all_proxy",
];

/// The hosts of configured proxies, lower case without a trailing dot.
///
/// A request through a proxy resolves only the proxy's name, so these are exempt from the
/// address filter: the proxy resolves the destination, and only it can check what it
/// connects to.
fn proxy_hosts(proxies: impl IntoIterator<Item = String>) -> Vec<String> {
    proxies
        .into_iter()
        .filter_map(|proxy| {
            let proxy = if proxy.contains("://") {
                proxy
            } else {
                format!("http://{proxy}")
            };
            Url::parse(&proxy).ok()?.host_str().map(normalize_host)
        })
        .collect()
}

fn normalize_host(host: &str) -> String {
    host.trim_end_matches('.').to_ascii_lowercase()
}

/// A request or redirect to an address the policy refuses.
#[derive(Debug)]
struct AddressRefused(String);

impl fmt::Display for AddressRefused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "OAuth request to `{}` refused: address not allowed for this server",
            self.0
        )
    }
}

impl std::error::Error for AddressRefused {}

impl AddressRefused {
    fn of(url: &Url) -> Self {
        Self(url.host_str().unwrap_or_default().to_owned())
    }
}

/// Resolves names with the operating system's resolver.
#[derive(Debug)]
struct SystemLookup;

impl Resolve for SystemLookup {
    fn resolve(&self, name: Name) -> Resolving {
        let host = name.as_str().to_owned();
        Box::pin(async move {
            let addrs = tokio::net::lookup_host((host.as_str(), 0)).await?;
            Ok(Box::new(addrs.collect::<Vec<_>>().into_iter()) as Addrs)
        })
    }
}

/// Resolves through `lookup` and drops every address the policy refuses, so a name cannot
/// be pointed at an internal service by whoever controls its DNS.
struct FilteringResolver {
    policy: OAuthAddressPolicy,
    lookup: Arc<dyn Resolve>,
    unfiltered_hosts: Vec<String>,
}

impl Resolve for FilteringResolver {
    fn resolve(&self, name: Name) -> Resolving {
        let policy = self.policy;
        let lookup = self.lookup.clone();
        let host = normalize_host(name.as_str());
        let exempt = self.unfiltered_hosts.contains(&host);
        Box::pin(async move {
            let resolved = lookup.resolve(name).await?;
            if exempt {
                return Ok(resolved);
            }
            let allowed: Vec<SocketAddr> = resolved
                .filter(|address| policy.allows_resolved_ip(address.ip()))
                .collect();
            if allowed.is_empty() {
                return Err(format!(
                    "OAuth request to `{host}` refused: address not allowed for this server"
                )
                .into());
            }
            Ok(Box::new(allowed.into_iter()) as Addrs)
        })
    }
}

struct OAuthHttp {
    follow: reqwest::Client,
    stop: reqwest::Client,
    policy: OAuthAddressPolicy,
}

impl fmt::Debug for OAuthHttp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OAuthHttp").finish_non_exhaustive()
    }
}

impl OAuthHttp {
    fn new(
        base_url: &Url,
        lookup: Arc<dyn Resolve>,
        proxy_hosts: Vec<String>,
    ) -> Result<Self, reqwest::Error> {
        let policy = OAuthAddressPolicy::new(base_url);
        let resolver = Arc::new(FilteringResolver {
            policy,
            lookup,
            unfiltered_hosts: proxy_hosts,
        });
        let build = |redirects: reqwest::redirect::Policy| {
            client_builder()
                .redirect(redirects)
                .dns_resolver(resolver.clone())
                .build()
        };
        // An IP-literal host skips the resolver, so each hop's address is checked here.
        let follow = reqwest::redirect::Policy::custom(move |attempt| {
            if !policy.allows_url(attempt.url()) {
                let refused = AddressRefused::of(attempt.url());
                attempt.error(refused)
            } else if attempt.previous().len() > MAX_REDIRECTS {
                attempt.error(format!("followed more than {MAX_REDIRECTS} redirects"))
            } else {
                attempt.follow()
            }
        });
        Ok(Self {
            follow: build(follow)?,
            stop: build(reqwest::redirect::Policy::none())?,
            policy,
        })
    }

    async fn send(
        &self,
        request: http::Request<Vec<u8>>,
        redirects: OAuthHttpRedirectPolicy,
        timeout: Option<Duration>,
    ) -> Result<http::Response<Vec<u8>>, OAuthHttpClientError> {
        let mut request = reqwest::Request::try_from(request).map_err(HttpError::from)?;
        if !self.policy.allows_url(request.url()) {
            return Err(Box::new(AddressRefused::of(request.url())));
        }
        *request.timeout_mut() = Some(timeout.unwrap_or(OAUTH_TIMEOUT));
        // A policy this crate does not know is treated as the safer one: do not follow.
        let client = match redirects {
            OAuthHttpRedirectPolicy::Follow => &self.follow,
            _ => &self.stop,
        };
        let response = client.execute(request).await.map_err(HttpError::from)?;
        let (status, version, headers) = (
            response.status(),
            response.version(),
            response.headers().clone(),
        );
        let length = response.content_length();
        let body = read_bounded_body(response.bytes_stream(), length, MAX_OAUTH_BODY_BYTES).await?;
        let mut reply = http::Response::new(body);
        *reply.status_mut() = status;
        *reply.version_mut() = version;
        *reply.headers_mut() = headers;
        Ok(reply)
    }
}

impl OAuthHttpClient for OAuthHttp {
    fn execute(&self, request: OAuthHttpRequest) -> OAuthHttpClientFuture<'_> {
        let OAuthHttpRequest {
            request,
            redirect_policy,
            timeout,
            ..
        } = request;
        Box::pin(self.send(request, redirect_policy, timeout))
    }
}

/// Counts the bytes an SSE parser would hold for the event being read.
///
/// An event is bounded as a whole, not per chunk: a server that never ends a line, or never
/// ends an event, would otherwise grow the parser's buffer until memory runs out.
#[derive(Debug)]
struct EventSizeLimiter {
    max_size: usize,
    /// Bytes of finished lines in the current event, each with the newline the parser
    /// puts between `data:` lines when it joins them.
    retained: usize,
    line: usize,
    line_is_comment: bool,
    after_carriage_return: bool,
}

/// An event grew past the limit.
#[derive(Debug)]
struct EventTooLarge;

impl EventSizeLimiter {
    fn new(max_size: usize) -> Self {
        Self {
            max_size,
            retained: 0,
            line: 0,
            line_is_comment: false,
            after_carriage_return: false,
        }
    }

    /// Account for the next bytes of the stream.
    fn observe(&mut self, chunk: &[u8]) -> Result<(), EventTooLarge> {
        for &byte in chunk {
            if std::mem::take(&mut self.after_carriage_return) && byte == b'\n' {
                continue;
            }
            match byte {
                b'\r' => {
                    self.finish_line()?;
                    self.after_carriage_return = true;
                }
                b'\n' => self.finish_line()?,
                _ => {
                    if self.line == 0 {
                        self.line_is_comment = byte == b':';
                    }
                    self.line = self.line.saturating_add(1);
                    self.check()?;
                }
            }
        }
        Ok(())
    }

    fn finish_line(&mut self) -> Result<(), EventTooLarge> {
        if self.line == 0 {
            // A blank line ends the event.
            self.retained = 0;
        } else if !self.line_is_comment {
            self.retained = self.retained.saturating_add(self.line).saturating_add(1);
        }
        self.line = 0;
        self.line_is_comment = false;
        self.check()
    }

    fn check(&self) -> Result<(), EventTooLarge> {
        if self.retained.saturating_add(self.line) > self.max_size {
            Err(EventTooLarge)
        } else {
            Ok(())
        }
    }
}

/// Read a whole body, failing when it grows past `max_size`.
///
/// Bytes are counted as they arrive: a `Content-Length` can reject a body early but never
/// decides how much is read, since a server may send more than it declared.
async fn read_bounded_body<S, B, E>(
    stream: S,
    content_length: Option<u64>,
    max_size: usize,
) -> Result<Vec<u8>, Failure>
where
    S: Stream<Item = Result<B, E>>,
    B: AsRef<[u8]>,
    E: Into<HttpError>,
{
    if content_length.is_some_and(|length| length > max_size as u64) {
        return Err(StreamableHttpError::ResponseBodyTooLarge { max_size });
    }
    futures::pin_mut!(stream);
    let mut body = Vec::new();
    while let Some(chunk) = stream
        .try_next()
        .await
        .map_err(|error| StreamableHttpError::Client(error.into()))?
    {
        let chunk = chunk.as_ref();
        if chunk.len() > max_size - body.len() {
            return Err(StreamableHttpError::ResponseBodyTooLarge { max_size });
        }
        body.extend_from_slice(chunk);
    }
    Ok(body)
}

/// Read the first `max_size` bytes of a body and drop the rest, for a diagnostic.
///
/// The result may end mid-message and must never be parsed as a complete one.
async fn read_truncated_body<S, B, E>(stream: S, max_size: usize) -> Result<Vec<u8>, Failure>
where
    S: Stream<Item = Result<B, E>>,
    B: AsRef<[u8]>,
    E: Into<HttpError>,
{
    futures::pin_mut!(stream);
    let mut body = Vec::new();
    while body.len() < max_size {
        let Some(chunk) = stream
            .try_next()
            .await
            .map_err(|error| StreamableHttpError::Client(error.into()))?
        else {
            break;
        };
        let chunk = chunk.as_ref();
        body.extend_from_slice(&chunk[..chunk.len().min(max_size - body.len())]);
    }
    Ok(body)
}

#[cfg(test)]
mod tests {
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

    fn reply(
        status: StatusCode,
        headers: &[(&str, &str)],
        body: &'static str,
    ) -> http::Response<Body> {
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
        let StreamableHttpPostResponse::Json(ServerJsonRpcMessage::Response(_), Some(session)) =
            reply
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
        let StreamableHttpPostResponse::Sse(mut events, _) = post(&fixture, PING).await.unwrap()
        else {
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
    async fn http_a_401_without_a_challenge_is_a_plain_failure_naming_the_status() {
        let fixture = Fixture::answering(
            StatusCode::UNAUTHORIZED,
            &[("content-type", "text/plain")],
            "nope",
        )
        .await;
        let error = post(&fixture, PING).await.unwrap_err();
        assert!(error.to_string().contains("401"), "{error}");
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
        let StreamableHttpError::HttpStatus(status) = post(&limited, PING).await.unwrap_err()
        else {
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
        let page =
            Fixture::answering(StatusCode::OK, &[("content-type", "text/html")], "<html>").await;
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

    #[tokio::test(start_paused = true)]
    async fn http_an_sse_stream_that_keeps_sending_data_is_not_closed_by_the_idle_timeout() {
        let chunks = stream::unfold(0u8, |sent| async move {
            if sent == 3 {
                return None;
            }
            tokio::time::sleep(Duration::from_secs(20)).await;
            Some((Ok::<_, std::io::Error>(b"data: x\n\n".to_vec()), sent + 1))
        });
        let response =
            reqwest::Response::from(http::Response::new(reqwest::Body::wrap_stream(chunks)));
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
        let fixture = Fixture::serving(|_| {
            reply(StatusCode::TEMPORARY_REDIRECT, &[("location", "/mcp")], "")
        })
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
    async fn http_oauth_a_response_over_a_mebibyte_is_refused_and_one_of_exactly_a_mebibyte_is_not()
    {
        let big =
            Fixture::serving(|_| http::Response::new(Body::from(vec![b'x'; 1024 * 1024 + 1])))
                .await;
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
        let body = r#"{"jsonrpc":"2.0","id":"server-error","error":{"code":-32601,"message":"no discover"}}"#;
        let fixture = Fixture::answering(
            StatusCode::BAD_REQUEST,
            &[("content-type", "text/plain")],
            body,
        )
        .await;
        let reply = post(&fixture, DISCOVER).await.unwrap();
        let StreamableHttpPostResponse::Json(ServerJsonRpcMessage::Error(error), None) = reply
        else {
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
        let fixture =
            Fixture::answering(StatusCode::BAD_GATEWAY, JSON, "<html>upstream down").await;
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
        let fixture =
            Fixture::serving(|_| reply(StatusCode::FOUND, &[("location", "/mcp")], "")).await;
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
        let StreamableHttpPostResponse::Json(ServerJsonRpcMessage::Error(error), None) = reply
        else {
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
            scope_of_challenge(
                r#"Bearer error="insufficient_scope", scope="files:read files:write""#
            ),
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
}
