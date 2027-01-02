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

use crate::config::OWNED_HEADERS;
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
/// A valid call can run without interim events for as long as its server's call timeout,
/// 120 seconds unless the entry sets one, so the idle limit matches it and grows with a
/// longer one; the call timeout bounds the POST stream, and this bounds a listener GET or a
/// POST whose peer vanished without closing the socket.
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

    /// The same client, whose streams may be quiet for as long as a call of
    /// `call_timeout` may run.
    pub(crate) fn outliving(mut self, call_timeout: Duration) -> Self {
        self.idle_timeout = self.idle_timeout.max(call_timeout);
        self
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
pub(crate) fn scope_of_challenge(challenge: &str) -> Option<String> {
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

/// The headers that rmcp hands over apart from those the transport sets itself. Of these
/// `MCP-Protocol-Version` is left: rmcp's worker hands that over after the handshake.
fn refuse_owned_header(name: &HeaderName) -> Result<(), Failure> {
    if name != "mcp-protocol-version" && OWNED_HEADERS.contains(&name.as_str()) {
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

/// A 401, or a 403 that carries a `WWW-Authenticate` challenge, as the error that asks for it.
/// A 401 asks for a login with or without one, as it does on the older transport.
fn reject_auth_challenge(response: &reqwest::Response) -> Result<(), Failure> {
    let status = response.status();
    if !matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        return Ok(());
    }
    let Some(challenge) = response.headers().get(WWW_AUTHENTICATE) else {
        return match status {
            StatusCode::UNAUTHORIZED => Err(StreamableHttpError::AuthRequired(
                AuthRequiredError::new(String::new()),
            )),
            _ => Ok(()),
        };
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
            "OAuth request to {} refused: address not allowed for this server",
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
                    "OAuth request to {host} refused: address not allowed for this server"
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
mod tests;
