//! The legacy HTTP+SSE transport (MCP 2024-11-05), which rmcp no longer carries.
//!
//! The client opens a long-lived `GET` on the SSE URL. The first event, named `endpoint`,
//! names the URL to `POST` requests to; every reply and server message then arrives as a
//! `message` event on the stream. When the stream ends the transport is closed and the
//! connection layer reconnects, so there is no retry loop here.

use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use futures::future::BoxFuture;
use futures::stream::BoxStream;
use http::header::{ACCEPT, CONTENT_TYPE, WWW_AUTHENTICATE};
use http::{HeaderMap, StatusCode};
use rmcp::RoleClient;
use rmcp::model::{ClientJsonRpcMessage, ServerJsonRpcMessage};
use rmcp::transport::Transport;
use rmcp::transport::streamable_http_client::AuthRequiredError;
use sse_stream::Sse;
use url::Url;

use crate::http::{
    EVENT_STREAM, HttpError, JSON, MAX_SSE_EVENT_SIZE, client_builder, event_stream, media_type_is,
};

/// How long the server has to send the `endpoint` event after the stream opens.
pub(crate) const ENDPOINT_TIMEOUT: Duration = Duration::from_secs(15);

/// Supplies the bearer token for the stream request and for each `POST`.
///
/// Asked every time rather than once, so a long-lived connection keeps working past the
/// token's expiry: the source refreshes it. `Ok(None)` sends the request without one.
pub(crate) type TokenSource =
    Arc<dyn Fn() -> BoxFuture<'static, Result<Option<String>, String>> + Send + Sync>;

/// What opening the stream needs.
pub(crate) struct Connect {
    /// The SSE stream's URL.
    pub url: Url,
    /// Headers sent with the stream request and every `POST`.
    pub headers: HeaderMap,
    /// The bearer token, when there is one.
    pub token: Option<TokenSource>,
    /// How long to wait for the `endpoint` event.
    pub endpoint_timeout: Duration,
}

/// Why the transport could not open or could not send.
#[derive(Debug)]
pub(crate) enum LegacyError {
    /// The server answered 401. Carries the challenge, which `rmcp` recognizes as
    /// "authorization required" through [`std::error::Error::source`].
    AuthRequired(AuthRequiredError),
    /// Any other HTTP failure.
    Status(StatusCode),
    /// The request did not complete.
    Request(HttpError),
    /// The stream URL answered with something other than an event stream.
    NotAStream(Option<String>),
    /// No `endpoint` event arrived in time.
    EndpointTimeout(Duration),
    /// The stream ended before the `endpoint` event.
    EndedBeforeEndpoint,
    /// The `endpoint` event did not hold a usable URL.
    BadEndpoint,
    /// The `endpoint` event named another origin than the stream. Carries its host.
    CrossOriginEndpoint(String),
    /// The stream broke before the `endpoint` event.
    Stream(String),
    /// The token source failed.
    Token(String),
    /// A message could not be written as JSON.
    Encode(serde_json::Error),
}

impl fmt::Display for LegacyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AuthRequired(_) => f.write_str("the server answered 401 and needs authorization"),
            Self::Status(status) => write!(f, "the server answered HTTP {status}"),
            Self::Request(error) => write!(f, "the request failed: {error}"),
            Self::NotAStream(Some(kind)) => write!(
                f,
                "the stream URL answered with `{kind}`, not an event stream"
            ),
            Self::NotAStream(None) => {
                f.write_str("the stream URL answered with no content type, not an event stream")
            }
            Self::EndpointTimeout(wait) => {
                write!(
                    f,
                    "the server sent no endpoint event within {} seconds",
                    wait.as_secs_f32()
                )
            }
            Self::EndedBeforeEndpoint => {
                f.write_str("the stream ended before the server sent its endpoint")
            }
            Self::BadEndpoint => f.write_str("the server's endpoint event did not hold a URL"),
            Self::CrossOriginEndpoint(host) => write!(
                f,
                "the server's endpoint is on another origin (`{host}`) than its stream, so nothing was sent to it"
            ),
            Self::Stream(why) => write!(f, "the stream failed: {why}"),
            Self::Token(why) => write!(f, "no access token: {why}"),
            Self::Encode(error) => write!(f, "a message could not be written: {error}"),
        }
    }
}

impl std::error::Error for LegacyError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::AuthRequired(challenge) => Some(challenge),
            Self::Encode(error) => Some(error),
            _ => None,
        }
    }
}

/// How long one `POST` may take. The server only has to accept it: the reply comes back
/// on the stream.
const POST_TIMEOUT: Duration = Duration::from_secs(30);

/// The open transport: `POST` out, events in.
pub(crate) struct SseTransport {
    client: reqwest::Client,
    endpoint: Url,
    headers: HeaderMap,
    token: Option<TokenSource>,
    events: BoxStream<'static, Result<Sse, sse_stream::Error>>,
}

impl fmt::Debug for SseTransport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SseTransport").finish_non_exhaustive()
    }
}

/// [`connect_with_idle`] at the default idle limit.
#[cfg(test)]
pub(crate) async fn connect(options: Connect) -> Result<SseTransport, LegacyError> {
    connect_with_idle(options, crate::http::SSE_IDLE_TIMEOUT).await
}

/// Open the stream, wait for the `endpoint` event, and return the transport,
/// which ends a stream quiet for `idle_timeout`.
pub(crate) async fn connect_with_idle(
    options: Connect,
    idle_timeout: Duration,
) -> Result<SseTransport, LegacyError> {
    let Connect {
        url,
        headers,
        token,
        endpoint_timeout,
    } = options;
    // No redirects: the headers, and the token, go only where the config pointed.
    let client = client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(request_failed)?;
    let mut request = client
        .get(url.clone())
        .headers(headers.clone())
        .header(ACCEPT, EVENT_STREAM);
    if let Some(bearer) = bearer(token.as_ref()).await? {
        request = request.bearer_auth(bearer);
    }
    let response = request.send().await.map_err(request_failed)?;
    check_status(&response)?;
    let content_type = response
        .headers()
        .get(CONTENT_TYPE)
        .map(|value| value.as_bytes());
    if !content_type.is_some_and(|value| media_type_is(value, EVENT_STREAM)) {
        return Err(LegacyError::NotAStream(
            content_type.map(|value| String::from_utf8_lossy(value).into_owned()),
        ));
    }
    let mut events = event_stream(response, MAX_SSE_EVENT_SIZE, idle_timeout);
    let data = tokio::time::timeout(endpoint_timeout, endpoint_event(&mut events))
        .await
        .map_err(|_| LegacyError::EndpointTimeout(endpoint_timeout))??;
    Ok(SseTransport {
        client,
        endpoint: resolve_endpoint(&url, &data)?,
        headers,
        token,
        events,
    })
}

fn request_failed(error: reqwest::Error) -> LegacyError {
    LegacyError::Request(error.into())
}

async fn bearer(token: Option<&TokenSource>) -> Result<Option<String>, LegacyError> {
    match token {
        Some(source) => source().await.map_err(LegacyError::Token),
        None => Ok(None),
    }
}

/// A 2xx is success; a 401 asks for authorization; anything else is a failure.
fn check_status(response: &reqwest::Response) -> Result<(), LegacyError> {
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    if status == StatusCode::UNAUTHORIZED {
        let challenge = response
            .headers()
            .get(WWW_AUTHENTICATE)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default();
        return Err(LegacyError::AuthRequired(AuthRequiredError::new(
            challenge.to_owned(),
        )));
    }
    Err(LegacyError::Status(status))
}

/// The data of the first `endpoint` event; other events before it are ignored.
async fn endpoint_event(
    events: &mut BoxStream<'static, Result<Sse, sse_stream::Error>>,
) -> Result<String, LegacyError> {
    while let Some(event) = events.next().await {
        let event = event.map_err(|error| LegacyError::Stream(error.to_string()))?;
        if event.event.as_deref() == Some("endpoint") {
            return Ok(event.data.unwrap_or_default());
        }
    }
    Err(LegacyError::EndedBeforeEndpoint)
}

/// The URL to `POST` to, which must share the stream's scheme, host, and port.
///
/// The endpoint comes from the server, and every `POST` carries the configured headers and
/// the token. Without this check a server could name a host of its choosing and have the
/// client send its credentials there.
fn resolve_endpoint(stream: &Url, data: &str) -> Result<Url, LegacyError> {
    let data = data.trim();
    if data.is_empty() {
        return Err(LegacyError::BadEndpoint);
    }
    let endpoint = stream.join(data).map_err(|_| LegacyError::BadEndpoint)?;
    if endpoint.origin() != stream.origin() {
        return Err(LegacyError::CrossOriginEndpoint(
            endpoint.host_str().unwrap_or_default().to_owned(),
        ));
    }
    Ok(endpoint)
}

impl Transport<RoleClient> for SseTransport {
    type Error = LegacyError;

    fn send(
        &mut self,
        item: ClientJsonRpcMessage,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send + 'static {
        let (client, endpoint) = (self.client.clone(), self.endpoint.clone());
        let (headers, token) = (self.headers.clone(), self.token.clone());
        async move {
            let body = serde_json::to_vec(&item).map_err(LegacyError::Encode)?;
            let mut request = client
                .post(endpoint)
                .headers(headers)
                .header(CONTENT_TYPE, JSON)
                .timeout(POST_TIMEOUT)
                .body(body);
            if let Some(bearer) = bearer(token.as_ref()).await? {
                request = request.bearer_auth(bearer);
            }
            let response = request.send().await.map_err(request_failed)?;
            check_status(&response)
        }
    }

    async fn receive(&mut self) -> Option<ServerJsonRpcMessage> {
        loop {
            let event = match self.events.next().await? {
                Ok(event) => event,
                Err(error) => {
                    tracing::debug!(%error, "the legacy SSE stream failed");
                    return None;
                }
            };
            // An event with no name is a `message`, by the SSE specification.
            if event.event.as_deref().unwrap_or("message") != "message" {
                continue;
            }
            let Some(data) = event.data else { continue };
            match serde_json::from_str(&data) {
                Ok(message) => return Some(message),
                // The text is not logged: it is the server's, and may hold a tool's output.
                Err(error) => {
                    tracing::warn!(%error, "dropping a message from the server that is not JSON-RPC")
                }
            }
        }
    }

    async fn close(&mut self) -> Result<(), Self::Error> {
        // Dropping the stream closes the connection.
        self.events = futures::stream::empty().boxed();
        Ok(())
    }
}

#[cfg(test)]
pub(crate) mod fixture {
    //! A hand-written legacy SSE server on loopback, for the tests of this module and of
    //! `remote`.

    use std::net::Ipv4Addr;
    use std::sync::{Arc, Mutex};

    use axum::Router;
    use axum::body::Body;
    use axum::extract::State;
    use axum::response::sse::{Event, Sse};
    use axum::routing::{get, post};
    use futures::StreamExt;
    use http::{HeaderMap, StatusCode};
    use serde_json::{Value, json};
    use tokio::sync::mpsc;

    /// How the fixture behaves; the default is a healthy server.
    #[derive(Clone, Debug)]
    pub(crate) struct Behavior {
        /// What the `endpoint` event carries; `None` sends no such event.
        pub endpoint: Option<String>,
        /// Close the stream right after the `endpoint` event.
        pub end_after_endpoint: bool,
        /// The status of the stream request.
        pub stream_status: StatusCode,
        /// The status of every `POST`.
        pub post_status: StatusCode,
        /// The `Content-Type` of the stream.
        pub content_type: &'static str,
    }

    impl Default for Behavior {
        fn default() -> Self {
            Self {
                endpoint: Some("/messages".to_owned()),
                end_after_endpoint: false,
                stream_status: StatusCode::OK,
                post_status: StatusCode::ACCEPTED,
                content_type: "text/event-stream",
            }
        }
    }

    #[derive(Default)]
    pub(crate) struct Seen {
        /// The headers of each stream request.
        pub streams: Vec<HeaderMap>,
        /// The headers and JSON body of each `POST`.
        pub posts: Vec<(HeaderMap, Value)>,
    }

    struct Shared {
        behavior: Behavior,
        seen: Mutex<Seen>,
        stream: Mutex<Option<mpsc::UnboundedSender<Event>>>,
        /// Streams left open with no sender, so their HTTP responses stay half-open.
        orphaned: Mutex<Vec<mpsc::UnboundedSender<Event>>>,
    }

    pub(crate) struct Legacy {
        /// The SSE stream's URL.
        pub url: String,
        shared: Arc<Shared>,
    }

    impl Legacy {
        /// Start the fixture. `{origin}` in `behavior.endpoint` stands for its own origin.
        pub(crate) async fn start(mut behavior: Behavior) -> Self {
            let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
                .await
                .unwrap();
            let origin = format!("http://{}", listener.local_addr().unwrap());
            behavior.endpoint = behavior
                .endpoint
                .map(|endpoint| endpoint.replace("{origin}", &origin));
            let shared = Arc::new(Shared {
                behavior,
                seen: Mutex::new(Seen::default()),
                stream: Mutex::new(None),
                orphaned: Mutex::new(Vec::new()),
            });
            let app = Router::new()
                .route("/sse", get(stream))
                .route("/messages", post(accept))
                .with_state(shared.clone());
            let url = format!("{origin}/sse");
            tokio::spawn(async move { axum::serve(listener, app).await });
            Self { url, shared }
        }

        /// The origin, `http://127.0.0.1:port`.
        pub(crate) fn origin(&self) -> String {
            self.url.trim_end_matches("/sse").to_owned()
        }

        /// Send a named event on the open stream.
        pub(crate) fn push(&self, event: &str, data: &str) {
            let stream = self.shared.stream.lock().unwrap();
            let stream = stream.as_ref().expect("no stream is open");
            stream
                .send(Event::default().event(event).data(data))
                .unwrap();
        }

        /// End the open stream.
        pub(crate) fn end_stream(&self) {
            self.shared.stream.lock().unwrap().take();
        }

        /// Keep the open stream's HTTP response open but stop it from carrying events,
        /// as a half-open connection does, so a new GET can open a fresh stream.
        pub(crate) fn sever_stream(&self) {
            if let Some(sender) = self.shared.stream.lock().unwrap().take() {
                self.shared.orphaned.lock().unwrap().push(sender);
            }
        }

        pub(crate) fn with_seen<T>(&self, read: impl FnOnce(&Seen) -> T) -> T {
            read(&self.shared.seen.lock().unwrap())
        }
    }

    async fn stream(
        State(shared): State<Arc<Shared>>,
        headers: HeaderMap,
    ) -> axum::response::Response {
        use axum::response::IntoResponse;
        shared.seen.lock().unwrap().streams.push(headers);
        let behavior = &shared.behavior;
        if behavior.stream_status != StatusCode::OK {
            let mut response = behavior.stream_status.into_response();
            if behavior.stream_status == StatusCode::UNAUTHORIZED {
                response
                    .headers_mut()
                    .insert("www-authenticate", "Bearer realm=\"mcp\"".parse().unwrap());
            }
            return response;
        }
        if behavior.content_type != "text/event-stream" {
            let mut response = http::Response::new(Body::from("{}"));
            response
                .headers_mut()
                .insert("content-type", behavior.content_type.parse().unwrap());
            return response;
        }
        let (sender, receiver) = mpsc::unbounded_channel();
        if let Some(endpoint) = &behavior.endpoint {
            sender
                .send(Event::default().event("endpoint").data(endpoint))
                .unwrap();
        }
        if !behavior.end_after_endpoint {
            *shared.stream.lock().unwrap() = Some(sender);
        }
        let events = futures::stream::unfold(receiver, |mut receiver| async move {
            receiver
                .recv()
                .await
                .map(|event| (Ok::<_, std::convert::Infallible>(event), receiver))
        });
        Sse::new(events.boxed()).into_response()
    }

    /// Answer the way a 2024-11-05 server does: reject `server/discover`, accept
    /// `initialize`, and reply to each request on the stream.
    async fn accept(
        State(shared): State<Arc<Shared>>,
        headers: HeaderMap,
        body: String,
    ) -> StatusCode {
        let request: Value = serde_json::from_str(&body).unwrap();
        shared
            .seen
            .lock()
            .unwrap()
            .posts
            .push((headers, request.clone()));
        if shared.behavior.post_status != StatusCode::ACCEPTED {
            return shared.behavior.post_status;
        }
        let Some(id) = request.get("id").cloned() else {
            return StatusCode::ACCEPTED;
        };
        let reply = match request["method"].as_str().unwrap_or_default() {
            "initialize" => json!({"result": {
                "protocolVersion": "2024-11-05",
                "capabilities": {"tools": {}},
                "serverInfo": {"name": "legacy", "version": "1"},
            }}),
            "tools/list" => json!({"result": {"tools": [{
                "name": "echo",
                "description": "Echo the text back.",
                "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}},
            }]}}),
            "tools/call" => {
                let text = request["params"]["arguments"]["text"]
                    .as_str()
                    .unwrap_or_default();
                json!({"result": {"content": [{"type": "text", "text": format!("echo: {text}")}]}})
            }
            "ping" => json!({"result": {}}),
            _ => json!({"error": {"code": -32601, "message": "Method not found"}}),
        };
        let mut message = json!({"jsonrpc": "2.0", "id": id});
        message
            .as_object_mut()
            .unwrap()
            .extend(reply.as_object().unwrap().clone());
        if let Some(stream) = shared.stream.lock().unwrap().as_ref() {
            let _ = stream.send(Event::default().event("message").data(message.to_string()));
        }
        StatusCode::ACCEPTED
    }
}

#[cfg(test)]
mod tests;
