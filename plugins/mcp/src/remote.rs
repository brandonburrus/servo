//! Connecting to servers over HTTP: Streamable HTTP and the legacy HTTP+SSE transport.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use http::{HeaderName, HeaderValue};
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::auth::{AuthClient, AuthError, AuthorizationManager};
use rmcp::transport::common::client_side_sse::ExponentialBackoff;
use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
use servo_agent_plugin_sdk::SecretsHandle;
use url::Url;

use crate::client::{self, Client, ElicitationBridge, Stale, StartError};
use crate::config::OAuthConfig;
use crate::error::{Kind, McpError};
use crate::http::{HttpClient, HttpError, SSE_IDLE_TIMEOUT, oauth_http_client};
use crate::oauth;
use crate::sse::{self, Connect, ENDPOINT_TIMEOUT, LegacyError, TokenSource};

/// What a remote connection needs, with every secret already resolved.
pub(crate) struct RemoteRequest<'a> {
    /// The server's name, for messages and for the stored credential's name.
    pub server: &'a str,
    /// The endpoint: the MCP endpoint for `http`, the SSE stream for `sse`.
    pub url: &'a Url,
    /// Headers to send with every request, secrets already resolved.
    pub headers: Vec<(String, String)>,
    /// A pre-registered OAuth client, when the entry names one.
    pub oauth: Option<&'a OAuthConfig>,
    /// How long one tool call may run: a stream is not ended as idle before then.
    pub call_timeout: Duration,
    /// Where stored OAuth credentials are read from.
    pub secrets: &'a SecretsHandle,
    /// The project root exposed to the server as an MCP root, when there is one.
    pub project_root: Option<&'a Path>,
    /// Where processes coordinate credential refreshes, when the host names a home.
    pub lock_dir: Option<&'a Path>,
    /// Set when the server reports that its tool list changed.
    pub stale: Arc<Stale>,
    /// Where the client asks the session's owner for elicitation input.
    pub elicitation: Arc<ElicitationBridge>,
}

/// How many times a dropped listener stream is reopened, and the first wait before it;
/// each wait after that doubles.
const STREAM_RETRIES: usize = 3;
const STREAM_RETRY_BASE: Duration = Duration::from_millis(500);

/// Headers as the HTTP types, each marked sensitive so a debug print never shows its value.
///
/// A header the HTTP types refuse fails the start for good, naming the header and never
/// its value, which may be a secret.
fn custom_headers(
    headers: &[(String, String)],
) -> Result<Vec<(HeaderName, HeaderValue)>, StartError> {
    headers
        .iter()
        .map(|(name, value)| {
            let header_name = HeaderName::from_bytes(name.as_bytes()).map_err(|_| {
                StartError::Permanent(format!("the header name {name} is not valid"))
            })?;
            let mut header_value = HeaderValue::from_str(value).map_err(|_| {
                StartError::Permanent(format!("the value of the header {name} is not valid"))
            })?;
            header_value.set_sensitive(true);
            Ok((header_name, header_value))
        })
        .collect()
}

/// A failure of the OAuth setup, as the outcome the connection layer acts on.
fn setup_failed(error: McpError) -> StartError {
    match error.kind() {
        Kind::NeedsLogin => StartError::AuthRequired,
        // It will not be stored by waiting.
        Kind::MissingSecret => StartError::Known(error),
        _ => StartError::Failed(error.problem().to_owned()),
    }
}

/// The stored credentials for the server, as a manager that attaches and refreshes the token.
async fn load_manager(
    request: &RemoteRequest<'_>,
) -> Result<Option<AuthorizationManager>, StartError> {
    let http = oauth_http_client(request.url).map_err(|error| {
        StartError::Failed(format!(
            "the OAuth HTTP client could not start: {}",
            HttpError::from(error)
        ))
    })?;
    oauth::load_manager(
        request.server,
        request.url,
        request.oauth,
        request.secrets,
        request.lock_dir,
        http,
    )
    .await
    .map_err(setup_failed)
}

/// Connect over Streamable HTTP.
///
/// A stored token is attached and refreshed by rmcp's `AuthClient`. With none, requests go
/// out bare and a 401 surfaces as [`StartError::AuthRequired`].
pub(crate) async fn start_http(request: RemoteRequest<'_>) -> Result<Client, StartError> {
    let manager = load_manager(&request).await?;
    connect_http(request, manager).await
}

async fn connect_http(
    request: RemoteRequest<'_>,
    manager: Option<AuthorizationManager>,
) -> Result<Client, StartError> {
    let headers = custom_headers(&request.headers)?;
    let http = HttpClient::new()
        .map_err(|error| {
            StartError::Failed(format!(
                "the HTTP client could not start: {}",
                HttpError::from(error)
            ))
        })?
        .outliving(request.call_timeout);
    let mut config = StreamableHttpClientTransportConfig::with_uri(request.url.as_str())
        .custom_headers(headers.into_iter().collect::<HashMap<_, _>>());
    let mut retry = ExponentialBackoff::default();
    retry.max_times = Some(STREAM_RETRIES);
    retry.base_duration = STREAM_RETRY_BASE;
    config.retry_config = Arc::new(retry);
    match manager {
        Some(manager) => {
            let transport =
                StreamableHttpClientTransport::with_client(AuthClient::new(http, manager), config);
            client::serve(
                transport,
                request.server,
                request.stale,
                request.project_root,
                Arc::clone(&request.elicitation),
            )
            .await
        }
        None => {
            let transport = StreamableHttpClientTransport::with_client(http, config);
            client::serve(
                transport,
                request.server,
                request.stale,
                request.project_root,
                Arc::clone(&request.elicitation),
            )
            .await
        }
    }
}

/// Connect over the legacy HTTP+SSE transport.
pub(crate) async fn start_sse(request: RemoteRequest<'_>) -> Result<Client, StartError> {
    let manager = load_manager(&request).await?;
    connect_sse(request, manager, ENDPOINT_TIMEOUT).await
}

/// [`start_sse`] with the manager and the wait for the `endpoint` event chosen, so a test
/// need not store credentials or wait out the real timeout.
async fn connect_sse(
    request: RemoteRequest<'_>,
    manager: Option<AuthorizationManager>,
    endpoint_timeout: Duration,
) -> Result<Client, StartError> {
    let headers = custom_headers(&request.headers)?;
    let options = Connect {
        url: request.url.clone(),
        headers: headers.into_iter().collect(),
        token: manager.map(token_source),
        endpoint_timeout,
    };
    let idle_timeout = SSE_IDLE_TIMEOUT.max(request.call_timeout);
    let transport = sse::connect_with_idle(options, idle_timeout)
        .await
        .map_err(start_error)?;
    client::serve(
        transport,
        request.server,
        request.stale,
        request.project_root,
        Arc::clone(&request.elicitation),
    )
    .await
}

/// The manager as a source of tokens, asked on each request so an expiring token is refreshed.
///
/// No usable credential is no token, and the server decides whether that is enough.
fn token_source(manager: AuthorizationManager) -> TokenSource {
    let manager = Arc::new(manager);
    Arc::new(move || {
        let manager = manager.clone();
        Box::pin(async move {
            match manager.get_access_token().await {
                Ok(token) => Ok(Some(token)),
                Err(AuthError::AuthorizationRequired) => Ok(None),
                Err(error) => Err(error.to_string()),
            }
        })
    })
}

/// What a failure to open the stream means for the connection layer: authorization is
/// needed, a server that answers wrongly will answer wrongly again, and anything else may
/// pass.
fn start_error(error: LegacyError) -> StartError {
    match error {
        LegacyError::AuthRequired(_) => StartError::AuthRequired,
        LegacyError::NotAStream(_)
        | LegacyError::EndpointTimeout(_)
        | LegacyError::BadEndpoint
        | LegacyError::CrossOriginEndpoint(_)
        | LegacyError::Encode(_) => StartError::Permanent(error.to_string()),
        LegacyError::Status(_)
        | LegacyError::Request(_)
        | LegacyError::EndedBeforeEndpoint
        | LegacyError::Stream(_)
        | LegacyError::Token(_) => StartError::Failed(error.to_string()),
    }
}

#[cfg(test)]
mod tests;
