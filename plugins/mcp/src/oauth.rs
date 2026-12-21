//! OAuth for remote servers: stored credentials and the interactive login.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use rmcp::transport::auth::{
    AuthError, AuthorizationManager, AuthorizationRequest, AuthorizationSession,
    CredentialRefreshGuard, CredentialStore, OAuthClientConfig, OAuthHttpClient, StoredCredentials,
};
use serde::{Deserialize, Serialize};
use servo_agent_sdk::{SecretStore, SecretValue, SecretsHandle};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Mutex;
use tokio::task::JoinSet;
use url::Url;

use crate::config::OAuthConfig;
use crate::error::{Kind, McpError};
use crate::escape::{escape, escape_line, flatten};

/// The name of the secret holding a server's OAuth credentials.
pub(crate) fn credential_name(server: &str) -> String {
    format!("mcp/{server}")
}

/// The name of the secret holding a dynamically registered client.
fn registration_name(server: &str) -> String {
    format!("mcp/{server}/client")
}

/// A dynamic client registration reused across logins to one server and issuer.
///
/// Deliberately not `Debug`: it may carry a client secret. A registration is bound
/// to the exact redirect URI it was created for, so a new redirect URI needs a new
/// registration even though the old one cannot be deleted without RFC 7592 support.
#[derive(Serialize, Deserialize)]
struct Registration {
    url: String,
    issuer: String,
    client_id: String,
    client_secret: Option<String>,
    redirect_uri: String,
}

impl Registration {
    fn usable_for(&self, url: &Url, issuer: &str, redirect_uri: &str) -> bool {
        self.url == url.as_str() && self.issuer == issuer && self.redirect_uri == redirect_uri
    }

    /// The loopback port this registration's redirect URI requires, when it is one
    /// of Servo's callback URIs.
    fn redirect_port(&self) -> Option<u16> {
        let redirect = Url::parse(&self.redirect_uri).ok()?;
        (redirect.scheme() == "http"
            && redirect.host_str() == Some("127.0.0.1")
            && redirect.path() == "/callback"
            && redirect.query().is_none()
            && redirect.fragment().is_none())
        .then(|| redirect.port())
        .flatten()
    }
}

/// What one secret holds: the credentials and the server URL they were issued for.
///
/// Tokens are valid for one resource, so credentials that no longer match the
/// server's URL are never offered to rmcp.
#[derive(Serialize, Deserialize)]
struct Entry {
    url: String,
    credentials: StoredCredentials,
}

/// rmcp's view of one server's credentials, kept in the build's secret store.
///
/// The secret store's methods are synchronous and a keychain call can block on a
/// system prompt, so every call runs on the blocking pool.
#[derive(Debug)]
struct SecretCredentialStore {
    name: String,
    url: String,
    /// The pre-registered client the credentials must belong to, when config names one.
    pinned_client: Option<String>,
    secrets: SecretsHandle,
    /// Serializes refreshes through this store, including against another store
    /// for the same server in this process.
    refresh: Arc<Mutex<()>>,
    /// Where processes lock one stored credential's refresh and save. A server
    /// that rotates refresh tokens rejects a second exchange of the old token, so
    /// two Servo processes refreshing the same server must take turns.
    lock_dir: Option<PathBuf>,
}

impl SecretCredentialStore {
    fn new(server: &str, url: &Url, oauth: Option<&OAuthConfig>, secrets: &SecretsHandle) -> Self {
        Self {
            name: credential_name(server),
            url: url.as_str().to_owned(),
            pinned_client: oauth.and_then(|oauth| oauth.client_id.clone()),
            secrets: secrets.clone(),
            refresh: Arc::new(Mutex::new(())),
            lock_dir: None,
        }
    }

    /// Coordinate refreshes with other processes by locking under `dir`.
    fn with_lock_dir(mut self, dir: Option<&Path>) -> Self {
        self.lock_dir = dir.map(Path::to_path_buf);
        self
    }

    fn store(&self) -> Result<Arc<dyn SecretStore>, AuthError> {
        self.secrets.store().ok_or_else(|| {
            AuthError::CredentialStoreError(
                "this build has no secret store; enable the `secrets` plugin".into(),
            )
        })
    }
}

/// Run a secret store call off the async threads.
///
/// The store's error text never carries a secret value (the SDK's `Error::Secret`
/// promises that), so it is safe to pass on.
async fn blocking<T: Send + 'static>(
    call: impl FnOnce() -> servo_agent_sdk::Result<T> + Send + 'static,
) -> Result<T, AuthError> {
    tokio::task::spawn_blocking(call)
        .await
        .map_err(|_| AuthError::CredentialStoreError("the secret store call was cancelled".into()))?
        .map_err(|error| AuthError::CredentialStoreError(error.to_string()))
}

#[async_trait]
impl CredentialStore for SecretCredentialStore {
    async fn load(&self) -> Result<Option<StoredCredentials>, AuthError> {
        let Some(store) = self.secrets.store() else {
            return Ok(None);
        };
        let name = self.name.clone();
        let Some(value) = blocking(move || store.get(&name)).await? else {
            return Ok(None);
        };
        // The parse error is dropped on purpose: serde quotes the offending
        // fragment, and the fragment would be a token.
        let Ok(entry) = serde_json::from_str::<Entry>(value.expose_secret()) else {
            return Ok(None);
        };
        let for_another_client = self
            .pinned_client
            .as_ref()
            .is_some_and(|pinned| *pinned != entry.credentials.client_id);
        if entry.url != self.url || for_another_client {
            return Ok(None);
        }
        Ok(Some(entry.credentials))
    }

    async fn save(&self, credentials: StoredCredentials) -> Result<(), AuthError> {
        let store = self.store()?;
        let entry = Entry {
            url: self.url.clone(),
            credentials,
        };
        let value =
            SecretValue::new(serde_json::to_string(&entry).map_err(|_| {
                AuthError::CredentialStoreError("could not encode credentials".into())
            })?);
        let name = self.name.clone();
        blocking(move || store.set(&name, &value)).await
    }

    async fn clear(&self) -> Result<(), AuthError> {
        let Some(store) = self.secrets.store() else {
            return Ok(());
        };
        let name = self.name.clone();
        blocking(move || store.remove(&name)).await.map(|_| ())
    }

    async fn acquire_refresh_guard(&self) -> Result<Option<CredentialRefreshGuard>, AuthError> {
        let local = Arc::clone(&self.refresh).lock_owned().await;
        let file = self.lock_file().await?;
        Ok(Some(CredentialRefreshGuard::new((local, file))))
    }
}

/// How long to wait between attempts to take a refresh lock held by another process.
const REFRESH_LOCK_RETRY: Duration = Duration::from_millis(10);

impl SecretCredentialStore {
    /// The cross-process lock for this server's stored credentials, when a lock
    /// directory is configured.
    async fn lock_file(&self) -> Result<Option<File>, AuthError> {
        let Some(dir) = self.lock_dir.clone() else {
            return Ok(None);
        };
        // Only the stored entry's identity names the lock; a client setting may
        // change between processes while both still read the same secret.
        let mut digest = Sha256::new();
        digest.update(self.name.as_bytes());
        digest.update([0]);
        digest.update(self.url.as_bytes());
        let key: String = digest
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        let path = dir.join(format!("{key}.lock"));
        let file = tokio::task::spawn_blocking(move || -> std::io::Result<File> {
            fs::create_dir_all(&dir)?;
            OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(&path)
        })
        .await
        .map_err(|_| AuthError::CredentialStoreError("the refresh lock call was cancelled".into()))?
        .map_err(|error| {
            AuthError::CredentialStoreError(format!("could not open the refresh lock: {error}"))
        })?;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Some(file)),
                Err(TryLockError::WouldBlock) => tokio::time::sleep(REFRESH_LOCK_RETRY).await,
                Err(TryLockError::Error(error)) => {
                    return Err(AuthError::CredentialStoreError(format!(
                        "could not take the refresh lock: {error}"
                    )));
                }
            }
        }
    }
}

/// What the browser's redirect carried.
///
/// Deliberately not `Debug`: `Granted` holds the authorization code.
enum Callback {
    /// The person approved: the code to exchange, with the `state` and issuer it came with.
    Granted {
        code: String,
        state: String,
        issuer: Option<String>,
    },
    /// The authorization server reported that no login happened.
    Denied {
        error: String,
        description: Option<String>,
    },
}

/// Why the wait for the browser ended without a callback.
#[derive(Debug)]
enum WaitError {
    TimedOut,
    Failed(std::io::Error),
}

/// The longest request head the listener reads before refusing the connection.
const MAX_REQUEST_HEAD: usize = 8 * 1024;

/// The most connections served at once. A browser opens a handful; anything beyond
/// this is refused without spawning another task, so local processes cannot grow
/// the listener's task set without bound.
const MAX_CALLBACK_CONNECTIONS: usize = 32;

/// How long refusing an excess connection may wait on the peer.
const REFUSE_TIMEOUT: Duration = Duration::from_millis(100);

/// How long a connection has to deliver its request head. A browser may open a
/// connection ahead of the request and never use it; idle connections are capped
/// and released after this timer.
const REQUEST_HEAD_TIMEOUT: Duration = Duration::from_secs(10);

/// Serve the loopback listener until the browser delivers the callback for `expected_state`.
///
/// Anything else that reaches the port is answered and ignored: the listener is
/// reachable by every local process and, through the browser, every web page, so a
/// request that does not carry this login's `state` must not be able to end it.
async fn await_callback(
    listener: TcpListener,
    expected_state: &str,
    timeout: Duration,
) -> Result<Callback, WaitError> {
    let deadline = tokio::time::Instant::now() + timeout;
    let mut connections = JoinSet::new();
    loop {
        tokio::select! {
            accepted = listener.accept() => {
                let (mut stream, _) = accepted.map_err(WaitError::Failed)?;
                while let Some(finished) = connections.try_join_next() {
                    if let Ok(Some(callback)) = finished {
                        return Ok(callback);
                    }
                }
                if connections.len() >= MAX_CALLBACK_CONNECTIONS {
                    let _ = tokio::time::timeout(
                        REFUSE_TIMEOUT,
                        reply(
                            &mut stream,
                            "503 Service Unavailable",
                            "Servo is busy with another request. Try again.",
                        ),
                    )
                    .await;
                    continue;
                }
                connections.spawn(serve_connection(stream, expected_state.to_owned()));
            }
            Some(finished) = connections.join_next() => {
                if let Ok(Some(callback)) = finished {
                    return Ok(callback);
                }
            }
            () = tokio::time::sleep_until(deadline) => return Err(WaitError::TimedOut),
        }
    }
}

/// How a connection's request head ended.
enum Head {
    Complete(String),
    TooLong,
    Closed,
}

async fn read_head(stream: &mut TcpStream) -> Head {
    let mut head = Vec::new();
    let mut chunk = [0u8; 1024];
    loop {
        match stream.read(&mut chunk).await {
            Ok(0) | Err(_) => return Head::Closed,
            Ok(read) => head.extend_from_slice(&chunk[..read]),
        }
        // The whole head is read, not just the request line: closing a socket that
        // still has unread input resets it, and a reset can swallow the reply.
        if head.windows(4).any(|window| window == b"\r\n\r\n") {
            return Head::Complete(String::from_utf8_lossy(&head).into_owned());
        }
        if head.len() > MAX_REQUEST_HEAD {
            return Head::TooLong;
        }
    }
}

/// Answer one connection; `Some` only for the callback that ends the wait.
async fn serve_connection(mut stream: TcpStream, expected_state: String) -> Option<Callback> {
    let head = match tokio::time::timeout(REQUEST_HEAD_TIMEOUT, read_head(&mut stream)).await {
        Ok(Head::Complete(head)) => head,
        Ok(Head::TooLong) => {
            reply(&mut stream, "400 Bad Request", "That request is too large.").await;
            return None;
        }
        Ok(Head::Closed) | Err(_) => return None,
    };
    let mut request_line = head.lines().next().unwrap_or_default().split_whitespace();
    let target = match (request_line.next(), request_line.next()) {
        (Some("GET"), Some(target)) => target,
        _ => "",
    };
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if path != "/callback" {
        reply(&mut stream, "404 Not Found", "Nothing here.").await;
        return None;
    }

    let mut code = None;
    let mut state = None;
    let mut issuer = None;
    let mut error = None;
    let mut description = None;
    for (key, value) in url::form_urlencoded::parse(query.as_bytes()) {
        let value = Some(value.into_owned());
        match key.as_ref() {
            "code" => code = value,
            "state" => state = value,
            "iss" => issuer = value,
            "error" => error = value,
            "error_description" => description = value,
            _ => {}
        }
    }

    let callback = match (state, error, code) {
        (Some(state), error, code) if state == expected_state => match (error, code) {
            (Some(error), _) => Callback::Denied { error, description },
            (None, Some(code)) => Callback::Granted {
                code,
                state,
                issuer,
            },
            (None, None) => return refuse(&mut stream).await,
        },
        _ => return refuse(&mut stream).await,
    };
    match callback {
        Callback::Granted { .. } => {
            reply(
                &mut stream,
                "200 OK",
                "You can close this tab and return to Servo.",
            )
            .await;
        }
        Callback::Denied { .. } => {
            reply(
                &mut stream,
                "400 Bad Request",
                "The login was not completed. You can close this tab and return to Servo.",
            )
            .await;
        }
    }
    Some(callback)
}

async fn refuse(stream: &mut TcpStream) -> Option<Callback> {
    reply(
        stream,
        "400 Bad Request",
        "This request does not belong to the login Servo is waiting for.",
    )
    .await;
    None
}

/// Write a short page and close. The text is fixed: nothing the request carried is
/// echoed into it.
async fn reply(stream: &mut TcpStream, status: &str, text: &str) {
    let body = format!("<!doctype html><meta charset=\"utf-8\"><title>Servo</title><p>{text}</p>");
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    // A browser that has gone away is not a failure of the login.
    let _ = stream.write_all(response.as_bytes()).await;
    // An excess connection's request has not been read. Draining what has arrived
    // before closing keeps the kernel from resetting the socket and swallowing the
    // refusal the peer is about to read.
    let mut discard = [0u8; 1024];
    while matches!(stream.try_read(&mut discard), Ok(read) if read > 0) {}
    let _ = stream.shutdown().await;
}

/// A client the person registered with the authorization server by hand.
///
/// Deliberately not `Debug`: it carries the client secret.
struct Preregistered {
    client_id: String,
    client_secret: Option<String>,
}

/// The client the entry names, with its secret read from the secret store.
async fn preregistered(
    server: &str,
    oauth: Option<&OAuthConfig>,
    secrets: &SecretsHandle,
) -> Result<Option<Preregistered>, McpError> {
    let Some(client_id) = oauth.and_then(|oauth| oauth.client_id.clone()) else {
        return Ok(None);
    };
    let Some(name) = oauth.and_then(|oauth| oauth.client_secret.as_deref()) else {
        return Ok(Some(Preregistered {
            client_id,
            client_secret: None,
        }));
    };
    let store = secrets
        .store()
        .ok_or_else(|| McpError::missing_secret(server, name))?;
    let lookup = name.to_owned();
    let secret = blocking(move || store.get(&lookup))
        .await
        .map_err(|error| auth_error(server, &error))?
        .ok_or_else(|| McpError::missing_secret(server, name))?;
    Ok(Some(Preregistered {
        client_id,
        client_secret: Some(secret.expose_secret().to_owned()),
    }))
}

/// The authorization manager for `server`, loaded from stored credentials.
///
/// `None` when nothing is stored for this server at this `url`, or when the build has
/// no secret store: the caller then connects without a token and the server decides
/// whether that is enough.
pub(crate) async fn load_manager(
    server: &str,
    url: &Url,
    oauth: Option<&OAuthConfig>,
    secrets: &SecretsHandle,
    lock_dir: Option<&Path>,
    http: Arc<dyn OAuthHttpClient>,
) -> Result<Option<AuthorizationManager>, McpError> {
    let mut manager = AuthorizationManager::new_with_oauth_http_client(url.as_str(), http)
        .await
        .map_err(|error| auth_error(server, &error))?;
    manager.set_credential_store(
        SecretCredentialStore::new(server, url, oauth, secrets).with_lock_dir(lock_dir),
    );
    let restored = manager
        .initialize_from_store()
        .await
        .map_err(|error| auth_error(server, &error))?;
    if !restored {
        return Ok(None);
    }
    // rmcp restores a client from its id alone, which is all a public client has. A
    // confidential client has to authenticate its refreshes, so it is configured
    // again with the secret.
    if let Some(Preregistered {
        client_id,
        client_secret: Some(client_secret),
    }) = preregistered(server, oauth, secrets).await?
    {
        manager
            .configure_client(
                OAuthClientConfig::new(client_id, url.as_str()).with_client_secret(client_secret),
            )
            .map_err(|error| auth_error(server, &error))?;
    }
    Ok(Some(manager))
}

/// The stored dynamic client for `server`, when one was registered for this URL and
/// authorization server identity.
async fn load_registration(
    server: &str,
    url: &Url,
    issuer: &str,
    secrets: &SecretsHandle,
) -> Result<Option<Registration>, McpError> {
    let Some(store) = secrets.store() else {
        return Ok(None);
    };
    let name = registration_name(server);
    let Some(value) = blocking(move || store.get(&name))
        .await
        .map_err(|error| auth_error(server, &error))?
    else {
        return Ok(None);
    };
    // Like credentials, a malformed registration is ignored without echoing it:
    // the parse error could quote a client secret.
    let Ok(registration) = serde_json::from_str::<Registration>(value.expose_secret()) else {
        return Ok(None);
    };
    Ok((registration.url == url.as_str() && registration.issuer == issuer).then_some(registration))
}

/// Persist a dynamic client before the browser opens, so a denied or interrupted
/// login does not leave an unusable registration behind on the next attempt.
async fn save_registration(
    server: &str,
    registration: &Registration,
    secrets: &SecretsHandle,
) -> Result<(), McpError> {
    let store = secrets
        .store()
        .ok_or_else(|| McpError::missing_secret(server, &registration_name(server)))?;
    let value = SecretValue::new(serde_json::to_string(registration).map_err(|_| {
        McpError::new(
            Kind::Request,
            format!("mcp server `{server}` login failed: could not encode its client registration"),
            "run the login again",
        )
    })?);
    let name = registration_name(server);
    blocking(move || store.set(&name, &value))
        .await
        .map_err(|error| auth_error(server, &error))
}

/// Everything an interactive login needs.
pub(crate) struct LoginPlan<'a> {
    /// The server's name.
    pub server: &'a str,
    /// The server's URL.
    pub url: &'a Url,
    /// A pre-registered OAuth client, when the entry names one.
    pub oauth: Option<&'a OAuthConfig>,
    /// Where the credentials are stored.
    pub secrets: &'a SecretsHandle,
    /// The HTTP client the flow's requests go through.
    pub http: Arc<dyn OAuthHttpClient>,
    /// Open the authorization URL in a browser; `false` when it could not.
    pub open_browser: &'a (dyn Fn(&str) -> bool + Sync),
    /// Say something to the person while the flow waits, such as the URL.
    pub announce: &'a (dyn Fn(&str) + Sync),
}

/// What a successful login produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct LoginOutcome {
    /// The scopes the server granted.
    pub scopes: Vec<String>,
}

/// How long the browser has to deliver the redirect before the login gives up.
const CALLBACK_TIMEOUT: Duration = Duration::from_secs(5 * 60);

/// Run the authorization flow and store the credentials.
pub(crate) async fn login(plan: LoginPlan<'_>) -> Result<LoginOutcome, McpError> {
    login_within(plan, CALLBACK_TIMEOUT).await
}

/// [`login`] with the wait for the browser bounded by `timeout`.
async fn login_within(plan: LoginPlan<'_>, timeout: Duration) -> Result<LoginOutcome, McpError> {
    let LoginPlan {
        server,
        url,
        oauth,
        secrets,
        http,
        open_browser,
        announce,
    } = plan;

    if secrets.store().is_none() {
        return Err(McpError::new(
            Kind::Config,
            format!(
                "mcp server `{server}` has nowhere to keep a login: this build has no secret store"
            ),
            "enable the `secrets` plugin, then run the login again",
        ));
    }
    let preregistered = preregistered(server, oauth, secrets).await?;
    let mut manager = AuthorizationManager::new_with_oauth_http_client(url.as_str(), http)
        .await
        .map_err(|error| auth_error(server, &error))?;
    manager.set_credential_store(SecretCredentialStore::new(server, url, oauth, secrets));
    let resolution = manager
        .resolve_metadata()
        .await
        .map_err(|error| auth_error(server, &error))?;
    // Credentials are recorded against this identity, and a dynamic client must
    // not be sent to an authorization server other than the one that issued it.
    let issuer = resolution
        .metadata
        .issuer
        .clone()
        .unwrap_or_else(|| resolution.metadata.token_endpoint.clone());
    manager.set_metadata(resolution.metadata);

    let saved = match preregistered {
        Some(_) => None,
        None => load_registration(server, url, &issuer, secrets).await?,
    };
    let preferred_port = saved.as_ref().and_then(Registration::redirect_port);
    let listener = bind_callback(server, oauth, preferred_port).await?;
    let port = listener
        .local_addr()
        .map_err(|error| failed(server, error, "run the login again"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");

    let mut scopes = manager.select_initial_scopes(&[]).await;
    for scope in oauth
        .map(|oauth| oauth.scopes.as_slice())
        .unwrap_or_default()
    {
        if !scopes.contains(scope) {
            scopes.push(scope.clone());
        }
    }
    let mut request = AuthorizationRequest::new(&redirect_uri)
        .with_client_name("Servo")
        .with_scopes(scopes)
        .with_initial_scope_selection();
    if let Some(Preregistered {
        client_id,
        client_secret,
    }) = preregistered
    {
        request = request.with_preregistered_client(client_id);
        if let Some(client_secret) = client_secret {
            request = request.with_client_secret(client_secret);
        }
    } else if let Some(registration) =
        saved.filter(|registration| registration.usable_for(url, &issuer, &redirect_uri))
    {
        request = request.with_preregistered_client(registration.client_id);
        if let Some(client_secret) = registration.client_secret {
            request = request.with_client_secret(client_secret);
        }
    } else {
        let scopes: Vec<&str> = request.scopes.iter().map(String::as_str).collect();
        let config = manager
            .register_client("Servo", &redirect_uri, &scopes)
            .await
            .map_err(|error| {
                auth_error(
                    server,
                    &AuthError::RegistrationFailed(format!("Dynamic registration failed: {error}")),
                )
            })?;
        save_registration(
            server,
            &Registration {
                url: url.as_str().to_owned(),
                issuer,
                client_id: config.client_id.clone(),
                client_secret: config.client_secret.clone(),
                redirect_uri: redirect_uri.clone(),
            },
            secrets,
        )
        .await?;
        request = request.with_preregistered_client(config.client_id);
        if let Some(client_secret) = config.client_secret {
            request = request.with_client_secret(client_secret);
        }
    }
    let session = AuthorizationSession::new(manager, request)
        .await
        .map_err(|(_, error)| auth_error(server, &error))?;

    let authorization_url = session.get_authorization_url().to_owned();
    let state = Url::parse(&authorization_url)
        .ok()
        .and_then(|parsed| {
            parsed
                .query_pairs()
                .find_map(|(key, value)| (key == "state").then(|| value.into_owned()))
        })
        .ok_or_else(|| {
            failed(
                server,
                "the authorization URL carries no state",
                "run the login again",
            )
        })?;
    // The URL is announced whether or not a browser opened: it is the only way to
    // finish the login when none did.
    open_browser(&authorization_url);
    announce(&login_prompt(server, &authorization_url));

    let callback =
        await_callback(listener, &state, timeout)
            .await
            .map_err(|error| match error {
                WaitError::TimedOut => failed(
                    server,
                    "timed out waiting for the browser to finish the login",
                    "run the login again, and approve the request in the browser",
                ),
                WaitError::Failed(error) => failed(
                    server,
                    format!("the local redirect listener failed: {error}"),
                    "run the login again",
                ),
            })?;
    let (code, state, issuer) = match callback {
        Callback::Granted {
            code,
            state,
            issuer,
        } => (code, state, issuer),
        Callback::Denied { error, description } => {
            let reason = match description {
                Some(description) => format!("{}: {}", printable(&error), printable(&description)),
                None => printable(&error),
            };
            return Err(failed(
                server,
                format!("the authorization server did not grant it ({reason})"),
                "run the login again and approve the request in the browser",
            ));
        }
    };
    session
        .handle_callback_with_issuer(&code, &state, issuer.as_deref())
        .await
        .map_err(|error| auth_error(server, &error))?;

    // Read the credentials back instead of trusting the write: a store that
    // accepted the call and kept nothing would otherwise report a login that the
    // next connection cannot find.
    let (_, token) = session
        .get_credentials()
        .await
        .map_err(|error| auth_error(server, &error))?;
    if token.is_none() {
        return Err(failed(
            server,
            "the login finished but its credentials were not stored",
            "check that the secret store is working, then run the login again",
        ));
    }
    Ok(LoginOutcome {
        scopes: session.auth_manager.get_current_scopes().await,
    })
}

/// Listen on loopback for the browser's redirect: on `oauth.callback_port`, on the
/// port a reusable registration requires, or on any free port.
async fn bind_callback(
    server: &str,
    oauth: Option<&OAuthConfig>,
    preferred: Option<u16>,
) -> Result<TcpListener, McpError> {
    if let Some(port) = oauth.and_then(|oauth| oauth.callback_port) {
        return TcpListener::bind((Ipv4Addr::LOCALHOST, port))
            .await
            .map_err(|error| {
                McpError::new(
                    Kind::Config,
                    format!(
                        "mcp server `{server}` cannot listen on port {port} (`oauth.callback_port`): {error}"
                    ),
                    "free the port, or choose another one in `oauth.callback_port`",
                )
            });
    }
    if let Some(port) = preferred.filter(|port| *port != 0)
        && let Ok(listener) = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).await
    {
        return Ok(listener);
    }
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(|error| {
            failed(
                server,
                format!("could not listen for the browser's redirect on 127.0.0.1: {error}"),
                "check that local connections are allowed, then run the login again",
            )
        })
}

/// The authorization URL announcement, with server text made safe for a terminal.
fn login_prompt(server: &str, authorization_url: &str) -> String {
    format!(
        "Open this URL in a browser to log in to `{}`:\n{}",
        escape_line(server),
        escape(authorization_url)
    )
}

/// Text from a server, flattened to one line, cut to 200 characters, and escaped.
fn printable(text: &str) -> String {
    let flat = flatten(text);
    let line: String = flat.chars().take(200).collect();
    escape(&line).into_owned()
}

/// A login failure in the standard problem and hint shape.
fn failed(server: &str, what: impl std::fmt::Display, hint: &str) -> McpError {
    McpError::new(
        Kind::Request,
        format!("mcp server `{server}` login failed: {what}"),
        hint,
    )
}

/// Explain an rmcp failure to the person, without passing on anything but its text.
///
/// rmcp's messages describe what failed and never quote a token, code, or verifier.
fn auth_error(server: &str, error: &AuthError) -> McpError {
    match error {
        AuthError::DiscoveryRequestFailed { url, source } => {
            McpError::connect(server, format!("{url}: {source}"))
        }
        AuthError::RegistrationFailed(detail) => failed(
            server,
            format!(
                "registering Servo as a client failed: {}",
                printable(detail)
            ),
            "if the server does not register clients itself, register one with its authorization server and set `oauth.client_id` (and `oauth.client_secret`) in the server's entry",
        ),
        AuthError::CredentialStoreError(detail) => failed(
            server,
            format!("the secret store failed: {}", printable(detail)),
            "check that the `secrets` plugin is enabled and the keychain is unlocked",
        ),
        other => failed(server, printable(&other.to_string()), "run the login again"),
    }
}

/// Delete the stored credentials for `server`; whether there were any.
///
/// Called from the synchronous `servo mcp rm` path, so it talks to the store directly.
pub(crate) fn forget(server: &str, secrets: &SecretsHandle) -> Result<bool, McpError> {
    let Some(store) = secrets.store() else {
        return Ok(false);
    };
    let mut removed = false;
    let mut failure = None;
    for name in [credential_name(server), registration_name(server)] {
        match store.remove(&name) {
            Ok(existed) => removed |= existed,
            Err(error) => {
                failure.get_or_insert(error);
            }
        }
    }
    if let Some(error) = failure {
        return Err(McpError::new(
            Kind::Request,
            format!("mcp server `{server}`: could not delete its stored login: {error}"),
            "check that the secret store is available, then try again",
        ));
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::net::SocketAddr;
    use std::sync::Mutex as StdMutex;
    use std::time::Duration;

    use rmcp::transport::auth::OAuthTokenResponse;
    use serde_json::{Value, json};
    use servo_agent_sdk::{Error, SecretEntry};

    use super::*;

    /// How the fake secret store misbehaves.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Fault {
        None,
        FailReads,
        FailWrites,
        DropWrites,
    }

    /// An in-memory secret store that enforces the real store's value rules.
    struct FakeSecretStore {
        entries: StdMutex<BTreeMap<String, String>>,
        fault: StdMutex<Fault>,
        fail_remove_for: StdMutex<Option<String>>,
    }

    impl FakeSecretStore {
        fn new() -> Arc<Self> {
            Arc::new(Self {
                entries: StdMutex::new(BTreeMap::new()),
                fault: StdMutex::new(Fault::None),
                fail_remove_for: StdMutex::new(None),
            })
        }

        fn handle(self: &Arc<Self>) -> SecretsHandle {
            let handle = SecretsHandle::new();
            handle.provide(Some(Arc::clone(self) as Arc<dyn SecretStore>));
            handle
        }

        fn fault(&self, fault: Fault) {
            *self.fault.lock().unwrap() = fault;
        }

        fn fail_remove(&self, name: &str) {
            *self.fail_remove_for.lock().unwrap() = Some(name.to_owned());
        }

        fn raw(&self, name: &str) -> Option<String> {
            self.entries.lock().unwrap().get(name).cloned()
        }

        fn put(&self, name: &str, value: &str) {
            self.entries
                .lock()
                .unwrap()
                .insert(name.to_owned(), value.to_owned());
        }
    }

    impl SecretStore for FakeSecretStore {
        fn id(&self) -> &str {
            "fake"
        }

        fn get(&self, name: &str) -> servo_agent_sdk::Result<Option<SecretValue>> {
            if *self.fault.lock().unwrap() == Fault::FailReads {
                return Err(Error::Secret {
                    problem: "the keychain is locked".into(),
                    hint: "unlock it".into(),
                });
            }
            Ok(self.raw(name).map(SecretValue::new))
        }

        fn set(&self, name: &str, value: &SecretValue) -> servo_agent_sdk::Result<()> {
            let text = value.expose_secret();
            if text.is_empty() || text.chars().any(char::is_control) {
                return Err(Error::Secret {
                    problem: "the secret value is not storable".into(),
                    hint: "store plain text".into(),
                });
            }
            match *self.fault.lock().unwrap() {
                Fault::FailWrites => Err(Error::Secret {
                    problem: "the keychain refused the write".into(),
                    hint: "unlock it".into(),
                }),
                Fault::DropWrites => Ok(()),
                _ => {
                    self.put(name, text);
                    Ok(())
                }
            }
        }

        fn remove(&self, name: &str) -> servo_agent_sdk::Result<bool> {
            if *self.fault.lock().unwrap() == Fault::FailWrites
                || self.fail_remove_for.lock().unwrap().as_deref() == Some(name)
            {
                return Err(Error::Secret {
                    problem: "the keychain refused the delete".into(),
                    hint: "unlock it".into(),
                });
            }
            Ok(self.entries.lock().unwrap().remove(name).is_some())
        }

        fn list(&self) -> servo_agent_sdk::Result<Vec<SecretEntry>> {
            Ok(self
                .entries
                .lock()
                .unwrap()
                .keys()
                .map(|name| SecretEntry {
                    name: name.clone(),
                    updated_at: None,
                })
                .collect())
        }
    }

    fn token_response(access: &str, refresh: &str) -> OAuthTokenResponse {
        serde_json::from_value(json!({
            "access_token": access,
            "token_type": "Bearer",
            "refresh_token": refresh,
            "expires_in": 3600,
            "scope": "read write",
        }))
        .unwrap()
    }

    fn credentials(client_id: &str, access: &str, refresh: &str) -> StoredCredentials {
        StoredCredentials::new(
            client_id.to_owned(),
            Some(token_response(access, refresh)),
            vec!["read".into(), "write".into()],
            Some(1_700_000_000),
        )
        .with_issuer(Some("https://auth.example".into()))
    }

    fn as_json(credentials: &StoredCredentials) -> Value {
        serde_json::to_value(credentials).unwrap()
    }

    fn url(text: &str) -> Url {
        Url::parse(text).unwrap()
    }

    fn store_for(server: &str, server_url: &str, secrets: &SecretsHandle) -> SecretCredentialStore {
        SecretCredentialStore::new(server, &url(server_url), None, secrets)
    }

    #[tokio::test]
    async fn a_saved_credential_is_loaded_back_unchanged() {
        let secrets = FakeSecretStore::new();
        let store = store_for("linear", "https://mcp.example/mcp", &secrets.handle());
        let saved = credentials("client-1", "access-1", "refresh-1");

        store.save(saved.clone()).await.unwrap();
        let loaded = store.load().await.unwrap().expect("a credential");

        assert_eq!(as_json(&loaded), as_json(&saved));
    }

    #[tokio::test]
    async fn the_credential_is_one_compact_json_value_naming_the_server_url() {
        let secrets = FakeSecretStore::new();
        let store = store_for("linear", "https://mcp.example/mcp", &secrets.handle());
        let saved = credentials("client-1", "access-1", "refresh-1");

        store.save(saved.clone()).await.unwrap();

        let raw = secrets
            .raw("mcp/linear")
            .expect("stored under mcp/<server>");
        let stored: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(stored["url"], "https://mcp.example/mcp");
        assert_eq!(stored["credentials"], as_json(&saved));
        assert!(!raw.contains('\n'), "compact JSON has no line breaks");
    }

    #[tokio::test]
    async fn a_credential_stored_for_another_url_is_ignored() {
        let secrets = FakeSecretStore::new();
        let old = store_for("linear", "https://old.example/mcp", &secrets.handle());
        old.save(credentials("client-1", "access-1", "refresh-1"))
            .await
            .unwrap();

        let repointed = store_for("linear", "https://new.example/mcp", &secrets.handle());

        assert!(
            old.load().await.unwrap().is_some(),
            "still valid for its own URL"
        );
        assert!(repointed.load().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn an_unparsable_stored_entry_is_treated_as_absent() {
        let secrets = FakeSecretStore::new();
        secrets.put("mcp/linear", "not json at all");
        let store = store_for("linear", "https://mcp.example/mcp", &secrets.handle());

        assert!(store.load().await.unwrap().is_none());

        store
            .save(credentials("client-1", "access-1", "refresh-1"))
            .await
            .unwrap();
        assert!(
            store.load().await.unwrap().is_some(),
            "a login replaces the junk"
        );
    }

    #[tokio::test]
    async fn without_a_secret_store_nothing_loads_and_saving_names_the_secrets_plugin() {
        let none = SecretsHandle::new();
        let store = store_for("linear", "https://mcp.example/mcp", &none);

        assert!(store.load().await.unwrap().is_none());
        store.clear().await.unwrap();
        let error = store
            .save(credentials("client-1", "access-1", "refresh-1"))
            .await
            .expect_err("nowhere to save");
        assert!(error.to_string().contains("secrets"), "{error}");
    }

    #[tokio::test]
    async fn clearing_removes_the_stored_entry() {
        let secrets = FakeSecretStore::new();
        let store = store_for("linear", "https://mcp.example/mcp", &secrets.handle());
        store
            .save(credentials("client-1", "access-1", "refresh-1"))
            .await
            .unwrap();

        assert!(secrets.raw("mcp/linear").is_some());
        store.clear().await.unwrap();

        assert!(secrets.raw("mcp/linear").is_none());
        assert!(store.load().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn a_credential_for_another_preregistered_client_is_ignored() {
        let secrets = FakeSecretStore::new();
        let oauth = |id: &str| OAuthConfig {
            client_id: Some(id.into()),
            ..OAuthConfig::default()
        };
        let server_url = url("https://mcp.example/mcp");
        let old = SecretCredentialStore::new(
            "linear",
            &server_url,
            Some(&oauth("old")),
            &secrets.handle(),
        );
        old.save(credentials("old", "access-1", "refresh-1"))
            .await
            .unwrap();

        let new = SecretCredentialStore::new(
            "linear",
            &server_url,
            Some(&oauth("new")),
            &secrets.handle(),
        );
        let same = SecretCredentialStore::new(
            "linear",
            &server_url,
            Some(&oauth("old")),
            &secrets.handle(),
        );

        assert!(new.load().await.unwrap().is_none());
        assert!(same.load().await.unwrap().is_some());
    }

    #[tokio::test]
    async fn a_failing_secret_store_is_a_credential_store_error_that_keeps_the_value_out() {
        let secrets = FakeSecretStore::new();
        let store = store_for("linear", "https://mcp.example/mcp", &secrets.handle());
        store
            .save(credentials("client-1", "access-SECRET", "refresh-SECRET"))
            .await
            .unwrap();

        secrets.fault(Fault::FailReads);
        let read = store.load().await.expect_err("the read fails");
        secrets.fault(Fault::FailWrites);
        let write = store
            .save(credentials("client-1", "access-SECRET", "refresh-SECRET"))
            .await
            .expect_err("the write fails");

        for error in [read, write] {
            assert!(
                matches!(error, AuthError::CredentialStoreError(_)),
                "{error:?}"
            );
            assert!(!format!("{error} {error:?}").contains("SECRET"));
        }
    }

    #[tokio::test]
    async fn two_refreshes_of_one_server_run_one_at_a_time() {
        let secrets = FakeSecretStore::new();
        let store = Arc::new(store_for(
            "linear",
            "https://mcp.example/mcp",
            &secrets.handle(),
        ));

        let first = store
            .acquire_refresh_guard()
            .await
            .unwrap()
            .expect("a guard");
        let waiting = {
            let store = Arc::clone(&store);
            tokio::spawn(async move { store.acquire_refresh_guard().await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            !waiting.is_finished(),
            "the second refresh waits for the first"
        );

        drop(first);
        let second = tokio::time::timeout(Duration::from_secs(5), waiting)
            .await
            .expect("released")
            .unwrap()
            .unwrap();
        assert!(second.is_some());
    }

    #[tokio::test]
    async fn two_processes_refreshing_one_stored_credential_take_turns() {
        let secrets = FakeSecretStore::new();
        let dir = tempfile::tempdir().expect("a lock directory");
        let store = |server: &str, url_text: &str| {
            Arc::new(store_for(server, url_text, &secrets.handle()).with_lock_dir(Some(dir.path())))
        };
        let first = store("linear", "https://mcp.example/mcp");
        let second = store("linear", "https://mcp.example/mcp");
        let other = store("other", "https://mcp.example/other");

        let held = first
            .acquire_refresh_guard()
            .await
            .unwrap()
            .expect("a guard");
        let waiting = {
            let second = Arc::clone(&second);
            tokio::spawn(async move { second.acquire_refresh_guard().await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            !waiting.is_finished(),
            "another process's refresh of the same credential waits"
        );
        let unrelated = tokio::time::timeout(Duration::from_secs(1), other.acquire_refresh_guard())
            .await
            .expect("another credential's lock is independent")
            .unwrap();
        assert!(unrelated.is_some());
        drop(unrelated);

        drop(held);
        let second_guard = tokio::time::timeout(Duration::from_secs(5), waiting)
            .await
            .expect("released")
            .unwrap()
            .unwrap();
        assert!(second_guard.is_some());
    }

    #[tokio::test]
    async fn forgetting_removes_the_entry_once_and_then_reports_nothing_left() {
        let secrets = FakeSecretStore::new();
        let handle = secrets.handle();
        store_for("linear", "https://mcp.example/mcp", &handle)
            .save(credentials("client-1", "access-1", "refresh-1"))
            .await
            .unwrap();
        secrets.put("mcp/linear/client", "{\"client_id\":\"dynamic-client\"}");
        store_for("other", "https://mcp.example/other", &handle)
            .save(credentials("client-2", "access-2", "refresh-2"))
            .await
            .unwrap();
        secrets.put("mcp/other/client", "{\"client_id\":\"other-client\"}");

        assert!(forget("linear", &handle).unwrap());
        assert!(!forget("linear", &handle).unwrap());
        assert!(secrets.raw("mcp/linear/client").is_none());
        assert!(
            secrets.raw("mcp/other").is_some(),
            "another server's login stays"
        );
        assert!(secrets.raw("mcp/other/client").is_some());
    }

    #[test]
    fn forgetting_removes_the_registration_even_when_credentials_cannot_be_deleted() {
        let secrets = FakeSecretStore::new();
        let handle = secrets.handle();
        secrets.put("mcp/linear", "{}");
        secrets.put("mcp/linear/client", "{}");
        secrets.fail_remove("mcp/linear");

        let error = forget("linear", &handle).expect_err("the credentials fail to delete");

        assert!(error.problem().contains("keychain refused"), "{error}");
        assert!(
            secrets.raw("mcp/linear/client").is_none(),
            "the other stored key is still removed"
        );
        assert!(secrets.raw("mcp/linear").is_some());
    }

    #[test]
    fn forgetting_without_a_secret_store_removes_nothing() {
        assert!(!forget("linear", &SecretsHandle::new()).unwrap());
    }

    #[test]
    fn forgetting_when_the_store_fails_names_the_server() {
        let secrets = FakeSecretStore::new();
        secrets.put("mcp/linear", "{}");
        secrets.fault(Fault::FailWrites);

        let error = forget("linear", &secrets.handle()).expect_err("the delete fails");

        assert!(error.problem().contains("`linear`"), "{error}");
        assert!(error.problem().contains("keychain refused"), "{error}");
    }

    async fn browse(addr: SocketAddr, request_line: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(format!("{request_line}\r\nHost: 127.0.0.1\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        let status = response.split_whitespace().nth(1).unwrap().parse().unwrap();
        let body = response.split("\r\n\r\n").nth(1).unwrap_or("").to_owned();
        (status, body)
    }

    async fn fetch(addr: SocketAddr, target: &str) -> (u16, String) {
        browse(addr, &format!("GET {target} HTTP/1.1")).await
    }

    /// A listener on an ephemeral loopback port, and the wait running on it.
    async fn waiting_for(
        state: &'static str,
        timeout: Duration,
    ) -> (
        SocketAddr,
        tokio::task::JoinHandle<Result<Callback, WaitError>>,
    ) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        (addr, tokio::spawn(await_callback(listener, state, timeout)))
    }

    async fn finished(
        waiting: tokio::task::JoinHandle<Result<Callback, WaitError>>,
    ) -> Result<Callback, WaitError> {
        tokio::time::timeout(Duration::from_secs(5), waiting)
            .await
            .expect("the wait ended")
            .unwrap()
    }

    #[tokio::test]
    async fn the_callback_page_thanks_the_person_and_hands_back_the_code() {
        let (addr, waiting) = waiting_for("state-1", Duration::from_secs(10)).await;

        let (status, body) = fetch(addr, "/callback?code=code-1&state=state-1").await;

        assert_eq!(status, 200);
        assert!(
            body.contains("You can close this tab and return to Servo."),
            "{body}"
        );
        let Ok(Callback::Granted {
            code,
            state,
            issuer,
        }) = finished(waiting).await
        else {
            panic!("expected a granted callback");
        };
        assert_eq!(
            (code.as_str(), state.as_str(), issuer),
            ("code-1", "state-1", None)
        );
    }

    #[tokio::test]
    async fn percent_encoded_and_issuer_values_arrive_decoded() {
        let (addr, waiting) = waiting_for("state-1", Duration::from_secs(10)).await;

        fetch(
            addr,
            "/callback?code=a%2Fb%3D%20c&state=state-1&iss=https%3A%2F%2Fauth.example&utm_source=mail",
        )
        .await;

        let Ok(Callback::Granted { code, issuer, .. }) = finished(waiting).await else {
            panic!("expected a granted callback");
        };
        assert_eq!(code, "a/b= c");
        assert_eq!(issuer.as_deref(), Some("https://auth.example"));
    }

    #[tokio::test]
    async fn other_paths_and_methods_get_a_404_and_the_wait_continues() {
        let (addr, waiting) = waiting_for("state-1", Duration::from_secs(10)).await;

        assert_eq!(fetch(addr, "/other?code=c&state=state-1").await.0, 404);
        assert_eq!(fetch(addr, "/favicon.ico").await.0, 404);
        assert_eq!(
            browse(addr, "POST /callback?code=c&state=state-1 HTTP/1.1")
                .await
                .0,
            404
        );
        assert!(!waiting.is_finished(), "the flow keeps waiting");

        fetch(addr, "/callback?code=code-1&state=state-1").await;
        assert!(matches!(
            finished(waiting).await,
            Ok(Callback::Granted { .. })
        ));
    }

    #[tokio::test]
    async fn a_callback_with_the_wrong_state_is_refused_and_the_wait_continues() {
        let (addr, waiting) = waiting_for("state-1", Duration::from_secs(10)).await;

        let (status, body) = fetch(addr, "/callback?code=forged&state=other").await;
        assert_eq!(status, 400);
        assert!(!body.contains("close this tab"), "{body}");
        assert_eq!(
            fetch(addr, "/callback?code=forged").await.0,
            400,
            "no state at all"
        );
        assert!(
            !waiting.is_finished(),
            "a forged request cannot end the login"
        );

        fetch(addr, "/callback?code=code-1&state=state-1").await;
        let Ok(Callback::Granted { code, .. }) = finished(waiting).await else {
            panic!("expected a granted callback");
        };
        assert_eq!(code, "code-1");
    }

    #[tokio::test]
    async fn a_callback_with_neither_code_nor_error_is_refused_and_the_wait_continues() {
        let (addr, waiting) = waiting_for("state-1", Duration::from_secs(10)).await;

        assert_eq!(fetch(addr, "/callback?state=state-1").await.0, 400);
        assert!(!waiting.is_finished());

        fetch(addr, "/callback?code=code-1&state=state-1").await;
        assert!(matches!(
            finished(waiting).await,
            Ok(Callback::Granted { .. })
        ));
    }

    #[tokio::test]
    async fn a_provider_error_ends_the_wait_as_a_denial_without_echoing_it_into_the_page() {
        let (addr, waiting) = waiting_for("state-1", Duration::from_secs(10)).await;

        let (status, body) = fetch(
            addr,
            "/callback?error=access_denied&error_description=%3Cscript%3Ealert(1)%3C%2Fscript%3E&state=state-1",
        )
        .await;

        assert_eq!(status, 400);
        assert!(!body.contains("<script>"), "{body}");
        let Ok(Callback::Denied { error, description }) = finished(waiting).await else {
            panic!("expected a denial");
        };
        assert_eq!(error, "access_denied");
        assert_eq!(description.as_deref(), Some("<script>alert(1)</script>"));
    }

    #[tokio::test]
    async fn an_idle_connection_does_not_hold_up_the_real_callback() {
        let (addr, waiting) = waiting_for("state-1", Duration::from_secs(10)).await;
        let _preconnect = TcpStream::connect(addr).await.unwrap();

        fetch(addr, "/callback?code=code-1&state=state-1").await;

        assert!(matches!(
            finished(waiting).await,
            Ok(Callback::Granted { .. })
        ));
    }

    #[tokio::test]
    async fn excess_callback_connections_are_refused_and_the_wait_continues() {
        let (addr, waiting) = waiting_for("state-1", Duration::from_secs(10)).await;
        let mut idle = Vec::new();
        for _ in 0..MAX_CALLBACK_CONNECTIONS {
            idle.push(TcpStream::connect(addr).await.unwrap());
        }

        assert_eq!(
            fetch(addr, "/callback?code=forged&state=other").await.0,
            503,
            "the connection cap refuses work without spawning another task"
        );
        assert!(
            !waiting.is_finished(),
            "a refused connection does not end the wait"
        );

        drop(idle);
        let mut delivered = false;
        for _ in 0..100 {
            let (status, _) = fetch(addr, "/callback?code=code-1&state=state-1").await;
            if status == 200 {
                delivered = true;
                break;
            }
            assert_eq!(status, 503, "the cap is full until an idle connection ends");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            delivered,
            "a real callback succeeds once connections are released"
        );
        assert!(matches!(
            finished(waiting).await,
            Ok(Callback::Granted { .. })
        ));
    }

    #[tokio::test]
    async fn a_request_head_that_never_ends_is_refused_and_the_wait_continues() {
        let (addr, waiting) = waiting_for("state-1", Duration::from_secs(10)).await;
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(&vec![b'a'; MAX_REQUEST_HEAD + 1])
            .await
            .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        assert!(response.starts_with("HTTP/1.1 400"), "{response}");
        assert!(!waiting.is_finished());

        fetch(addr, "/callback?code=code-1&state=state-1").await;
        assert!(matches!(
            finished(waiting).await,
            Ok(Callback::Granted { .. })
        ));
    }

    #[tokio::test]
    async fn waiting_gives_up_when_the_time_is_up() {
        let started = tokio::time::Instant::now();
        let (addr, waiting) = waiting_for("state-1", Duration::from_millis(200)).await;
        assert_eq!(
            fetch(addr, "/other").await.0,
            404,
            "it was listening meanwhile"
        );

        assert!(matches!(finished(waiting).await, Err(WaitError::TimedOut)));
        assert!(started.elapsed() >= Duration::from_millis(200));
    }

    use std::collections::{HashMap, HashSet};
    use std::future::Future;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use axum::extract::{Form, Query, State};
    use axum::http::{StatusCode, header};
    use axum::response::{IntoResponse, Response};
    use axum::routing::{any, get, post};
    use axum::{Json, Router};
    use base64::Engine;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD;
    use rmcp::transport::auth::{
        OAuthHttpClientError, OAuthHttpClientFuture, OAuthHttpRedirectPolicy, OAuthHttpRequest,
    };
    use sha2::{Digest, Sha256};

    /// The `OAuthHttpClient` the plugin's real transports will provide, reduced to
    /// what the flow needs, over the same `reqwest` the workspace uses.
    struct TestHttp {
        follow: reqwest::Client,
        stop: reqwest::Client,
    }

    impl TestHttp {
        fn new() -> Arc<Self> {
            let build = |policy| {
                reqwest::Client::builder()
                    .no_proxy()
                    .redirect(policy)
                    .build()
                    .unwrap()
            };
            Arc::new(Self {
                follow: build(reqwest::redirect::Policy::limited(10)),
                stop: build(reqwest::redirect::Policy::none()),
            })
        }
    }

    impl OAuthHttpClient for TestHttp {
        fn execute(&self, request: OAuthHttpRequest) -> OAuthHttpClientFuture<'_> {
            Box::pin(async move {
                let client = match request.redirect_policy {
                    OAuthHttpRedirectPolicy::Follow => &self.follow,
                    _ => &self.stop,
                };
                let wire = reqwest::Request::try_from(request.request)
                    .map_err(|error| Box::new(error) as OAuthHttpClientError)?;
                let response = client
                    .execute(wire)
                    .await
                    .map_err(|error| Box::new(error) as OAuthHttpClientError)?;
                let mut builder = http::Response::builder().status(response.status());
                for (name, value) in response.headers() {
                    builder = builder.header(name, value);
                }
                let body = response
                    .bytes()
                    .await
                    .map_err(|error| Box::new(error) as OAuthHttpClientError)?;
                builder
                    .body(body.to_vec())
                    .map_err(|error| Box::new(error) as OAuthHttpClientError)
            })
        }
    }

    /// What `/authorize` promised a code to.
    struct Grant {
        challenge: String,
        client_id: String,
        redirect_uri: String,
        scope: Option<String>,
    }

    /// A protected resource and its authorization server on one loopback port.
    struct Fake {
        base: String,
        /// The one client allowed to authenticate at `/token`, when it is confidential.
        confidential: Option<(String, String)>,
        registrations: StdMutex<Vec<Value>>,
        registration_ids: AtomicUsize,
        alternate_issuer: AtomicBool,
        callback_issuer: StdMutex<Option<String>>,
        authorizations: StdMutex<Vec<BTreeMap<String, String>>>,
        token_requests: StdMutex<Vec<BTreeMap<String, String>>>,
        grants: StdMutex<HashMap<String, Grant>>,
        refresh_tokens: StdMutex<HashSet<String>>,
        codes: AtomicUsize,
        tokens: AtomicUsize,
        reject_codes: AtomicBool,
    }

    impl Fake {
        fn mcp_url(&self) -> Url {
            url(&format!("{}/mcp", self.base))
        }

        fn form_value(&self, grant: &str, key: &str) -> Vec<String> {
            self.token_requests
                .lock()
                .unwrap()
                .iter()
                .filter(|form| form.get("grant_type").is_some_and(|value| value == grant))
                .filter_map(|form| form.get(key).cloned())
                .collect()
        }

        /// Everything the server minted or saw that must never appear in a message.
        fn secrets(&self) -> Vec<String> {
            let mut secrets: Vec<String> = self.grants.lock().unwrap().keys().cloned().collect();
            for form in self.token_requests.lock().unwrap().iter() {
                for key in ["code", "code_verifier", "client_secret", "refresh_token"] {
                    secrets.extend(form.get(key).cloned());
                }
            }
            secrets.extend(self.refresh_tokens.lock().unwrap().iter().cloned());
            secrets.extend((1..=4).map(|n| format!("access-{n}")));
            secrets
        }
    }

    fn token_error(error: &str) -> Response {
        (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": error, "error_description": "no" })),
        )
            .into_response()
    }

    async fn resource(State(fake): State<Arc<Fake>>) -> Response {
        let challenge = format!(
            "Bearer resource_metadata=\"{}/.well-known/oauth-protected-resource/mcp\", scope=\"read\"",
            fake.base
        );
        (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, challenge)],
        )
            .into_response()
    }

    async fn resource_metadata(State(fake): State<Arc<Fake>>) -> Json<Value> {
        let authorization_server = if fake.alternate_issuer.load(Ordering::SeqCst) {
            format!("{}/other-issuer", fake.base)
        } else {
            fake.base.clone()
        };
        Json(json!({
            "resource": format!("{}/mcp", fake.base),
            "authorization_servers": [authorization_server],
            "scopes_supported": ["read", "write"],
        }))
    }

    async fn server_metadata(State(fake): State<Arc<Fake>>) -> Json<Value> {
        let base = &fake.base;
        let issuer = if fake.alternate_issuer.load(Ordering::SeqCst) {
            format!("{base}/other-issuer")
        } else {
            base.clone()
        };
        Json(json!({
            "issuer": issuer,
            "authorization_endpoint": format!("{base}/authorize"),
            "token_endpoint": format!("{base}/token"),
            "registration_endpoint": format!("{base}/register"),
            "code_challenge_methods_supported": ["S256"],
            "response_types_supported": ["code"],
            "scopes_supported": ["read", "write"],
            "token_endpoint_auth_methods_supported": ["client_secret_post", "none"],
        }))
    }

    async fn register(State(fake): State<Arc<Fake>>, Json(body): Json<Value>) -> Response {
        let redirect_uris = body["redirect_uris"].clone();
        fake.registrations.lock().unwrap().push(body);
        let n = fake.registration_ids.fetch_add(1, Ordering::SeqCst) + 1;
        let client_id = if n == 1 {
            "dynamic-client".to_owned()
        } else {
            format!("dynamic-client-{n}")
        };
        (
            StatusCode::CREATED,
            Json(json!({ "client_id": client_id, "redirect_uris": redirect_uris })),
        )
            .into_response()
    }

    async fn authorize(
        State(fake): State<Arc<Fake>>,
        Query(params): Query<BTreeMap<String, String>>,
    ) -> Response {
        fake.authorizations.lock().unwrap().push(params.clone());
        let get = |key: &str| params.get(key).cloned().unwrap_or_default();
        if get("response_type") != "code" || get("code_challenge_method") != "S256" {
            return (StatusCode::BAD_REQUEST, "unsupported request").into_response();
        }
        let code = format!("code-{}", fake.codes.fetch_add(1, Ordering::SeqCst) + 1);
        fake.grants.lock().unwrap().insert(
            code.clone(),
            Grant {
                challenge: get("code_challenge"),
                client_id: get("client_id"),
                redirect_uri: get("redirect_uri"),
                scope: params.get("scope").cloned(),
            },
        );
        let mut location = Url::parse(&get("redirect_uri")).unwrap();
        let mut location_query = location.query_pairs_mut();
        location_query
            .append_pair("code", &code)
            .append_pair("state", &get("state"));
        if let Some(issuer) = fake.callback_issuer.lock().unwrap().clone() {
            location_query.append_pair("iss", &issuer);
        }
        drop(location_query);
        (
            StatusCode::FOUND,
            [(header::LOCATION, location.to_string())],
        )
            .into_response()
    }

    async fn token(
        State(fake): State<Arc<Fake>>,
        Form(form): Form<BTreeMap<String, String>>,
    ) -> Response {
        fake.token_requests.lock().unwrap().push(form.clone());
        let get = |key: &str| form.get(key).cloned().unwrap_or_default();
        let resource = format!("{}/mcp", fake.base);
        let authenticated = fake
            .confidential
            .as_ref()
            .is_none_or(|(id, secret)| get("client_id") == *id && get("client_secret") == *secret);
        if !authenticated || get("resource") != resource {
            return token_error("invalid_client");
        }
        let scope = match get("grant_type").as_str() {
            "authorization_code" => {
                let Some(grant) = fake.grants.lock().unwrap().remove(&get("code")) else {
                    return token_error("invalid_grant");
                };
                let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(get("code_verifier")));
                if fake.reject_codes.load(Ordering::SeqCst)
                    || challenge != grant.challenge
                    || get("redirect_uri") != grant.redirect_uri
                    || get("client_id") != grant.client_id
                {
                    return token_error("invalid_grant");
                }
                grant.scope
            }
            "refresh_token" => {
                if !fake
                    .refresh_tokens
                    .lock()
                    .unwrap()
                    .remove(&get("refresh_token"))
                {
                    return token_error("invalid_grant");
                }
                Some("read write".to_owned())
            }
            _ => return token_error("unsupported_grant_type"),
        };
        let n = fake.tokens.fetch_add(1, Ordering::SeqCst) + 1;
        fake.refresh_tokens
            .lock()
            .unwrap()
            .insert(format!("refresh-{n}"));
        let mut body = json!({
            "access_token": format!("access-{n}"),
            "token_type": "Bearer",
            "expires_in": 3600,
            "refresh_token": format!("refresh-{n}"),
        });
        if let Some(scope) = scope {
            body["scope"] = Value::String(scope);
        }
        Json(body).into_response()
    }

    async fn serve_fake(confidential: Option<(&str, &str)>) -> Arc<Fake> {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let fake = Arc::new(Fake {
            base: format!("http://{}", listener.local_addr().unwrap()),
            confidential: confidential.map(|(id, secret)| (id.to_owned(), secret.to_owned())),
            registrations: StdMutex::default(),
            registration_ids: AtomicUsize::new(0),
            alternate_issuer: AtomicBool::new(false),
            callback_issuer: StdMutex::new(None),
            authorizations: StdMutex::default(),
            token_requests: StdMutex::default(),
            grants: StdMutex::default(),
            refresh_tokens: StdMutex::default(),
            codes: AtomicUsize::new(0),
            tokens: AtomicUsize::new(0),
            reject_codes: AtomicBool::new(false),
        });
        let app = Router::new()
            .route("/mcp", any(resource))
            .route(
                "/.well-known/oauth-protected-resource/mcp",
                get(resource_metadata),
            )
            .route(
                "/.well-known/oauth-authorization-server",
                get(server_metadata),
            )
            .route(
                "/.well-known/oauth-authorization-server/other-issuer",
                get(server_metadata),
            )
            .route("/register", post(register))
            .route("/authorize", get(authorize))
            .route("/token", post(token))
            .with_state(Arc::clone(&fake));
        tokio::spawn(async move { axum::serve(listener, app).await });
        fake
    }

    /// A fake server, an empty secret store, and the URL a plugin entry would name.
    struct Harness {
        fake: Arc<Fake>,
        secrets: Arc<FakeSecretStore>,
        url: Url,
    }

    async fn harness() -> Harness {
        let fake = serve_fake(None).await;
        Harness {
            url: fake.mcp_url(),
            fake,
            secrets: FakeSecretStore::new(),
        }
    }

    /// What one login did, as the person at the terminal would see it.
    struct Run {
        result: Result<LoginOutcome, McpError>,
        announced: Vec<String>,
        opened: Vec<String>,
    }

    /// Run a login while `person` plays the human: it gets the URL the flow opens, or,
    /// when the browser cannot be opened, the URL in the announcement.
    async fn run_login<F, Fut>(
        harness: &Harness,
        oauth: Option<&OAuthConfig>,
        timeout: Duration,
        can_open: bool,
        person: F,
    ) -> Run
    where
        F: FnOnce(String) -> Fut,
        Fut: Future<Output = ()>,
    {
        let (sender, mut urls) = tokio::sync::mpsc::unbounded_channel::<(bool, String)>();
        let announced = Arc::new(StdMutex::new(Vec::new()));
        let handle = harness.secrets.handle();
        let flow = async {
            let opened = sender.clone();
            let open = move |url: &str| {
                let _ = opened.send((true, url.to_owned()));
                can_open
            };
            let said = Arc::clone(&announced);
            let announce = move |message: &str| {
                said.lock().unwrap().push(message.to_owned());
                let url = message
                    .split_whitespace()
                    .find(|word| word.starts_with("http"));
                if let Some(url) = url {
                    let _ = sender.send((false, url.to_owned()));
                }
            };
            login_within(
                LoginPlan {
                    server: "linear",
                    url: &harness.url,
                    oauth,
                    secrets: &handle,
                    http: TestHttp::new(),
                    open_browser: &open,
                    announce: &announce,
                },
                timeout,
            )
            .await
        };
        let human = async {
            let mut opened = Vec::new();
            let mut act = Some(person);
            while let Some((from_open, url)) = urls.recv().await {
                if from_open {
                    opened.push(url.clone());
                }
                // The person acts on the opened URL, or on the announced one when
                // nothing opened.
                if from_open == can_open
                    && let Some(act) = act.take()
                {
                    act(url).await;
                }
            }
            opened
        };
        let (result, opened) = tokio::join!(flow, human);
        let announced = announced.lock().unwrap().clone();
        Run {
            result,
            announced,
            opened,
        }
    }

    fn no_redirects() -> reqwest::Client {
        reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap()
    }

    /// Follow the authorization URL to the redirect the server answers with.
    async fn authorize_at(authorization_url: &str) -> Url {
        let response = no_redirects().get(authorization_url).send().await.unwrap();
        assert_eq!(response.status(), 302, "the authorization server redirects");
        let location = response.headers()[header::LOCATION].to_str().unwrap();
        Url::parse(location).unwrap()
    }

    /// Open `url` the way the browser would.
    async fn visit(url: &Url) -> (u16, String) {
        let response = no_redirects().get(url.as_str()).send().await.unwrap();
        (response.status().as_u16(), response.text().await.unwrap())
    }

    /// A person who approves the request.
    async fn approve(authorization_url: String) {
        let callback = authorize_at(&authorization_url).await;
        assert_eq!(visit(&callback).await.0, 200);
    }

    fn stored_entry(harness: &Harness) -> Value {
        let raw = harness.secrets.raw("mcp/linear").expect("a stored login");
        serde_json::from_str(&raw).unwrap()
    }

    #[tokio::test]
    async fn logging_in_registers_a_client_and_stores_the_credentials_it_is_granted() {
        let harness = harness().await;

        let run = run_login(&harness, None, Duration::from_secs(10), true, approve).await;

        let outcome = run.result.expect("the login succeeds");
        assert_eq!(outcome.scopes, vec!["read".to_owned()]);

        let registrations = harness.fake.registrations.lock().unwrap();
        assert_eq!(registrations.len(), 1, "one dynamic registration");
        assert_eq!(registrations[0]["client_name"], "Servo");
        assert_eq!(registrations[0]["token_endpoint_auth_method"], "none");
        let redirect = registrations[0]["redirect_uris"][0].as_str().unwrap();
        assert!(redirect.starts_with("http://127.0.0.1:"), "{redirect}");
        assert!(redirect.ends_with("/callback"), "{redirect}");

        let authorizations = harness.fake.authorizations.lock().unwrap();
        assert_eq!(authorizations[0]["client_id"], "dynamic-client");
        assert_eq!(authorizations[0]["code_challenge_method"], "S256");
        assert_eq!(
            authorizations[0]["resource"],
            harness.fake.mcp_url().as_str()
        );
        assert_eq!(authorizations[0]["redirect_uri"], redirect);

        assert_eq!(
            harness
                .fake
                .form_value("authorization_code", "resource")
                .len(),
            1
        );
        assert_eq!(run.opened.len(), 1, "the browser was opened once");
        assert!(
            run.announced[0].contains(&run.opened[0]),
            "the URL is always announced"
        );

        let entry = stored_entry(&harness);
        assert_eq!(entry["url"], harness.fake.mcp_url().as_str());
        assert_eq!(entry["credentials"]["client_id"], "dynamic-client");
        assert_eq!(
            entry["credentials"]["token_response"]["access_token"],
            "access-1"
        );
        assert_eq!(entry["credentials"]["issuer"], harness.fake.base.as_str());
    }

    #[tokio::test]
    async fn a_denied_login_keeps_its_registration_for_the_next_login_to_reuse() {
        let harness = harness().await;
        let person = |authorization_url: String| async move {
            let callback = authorize_at(&authorization_url).await;
            assert_eq!(visit(&denial(&callback, "try later")).await.0, 400);
        };
        let denied = run_login(&harness, None, Duration::from_secs(10), true, person).await;
        denied.result.expect_err("the person denied the login");
        assert!(
            harness.secrets.raw("mcp/linear/client").is_some(),
            "the registration is preserved across a denied attempt"
        );
        assert!(harness.secrets.raw("mcp/linear").is_none());

        log_in(&harness).await;

        assert_eq!(
            harness.fake.registrations.lock().unwrap().len(),
            1,
            "the second login reuses the saved registration"
        );
        let authorizations = harness.fake.authorizations.lock().unwrap();
        assert_eq!(authorizations.len(), 2);
        assert_eq!(authorizations[0]["client_id"], "dynamic-client");
        assert_eq!(authorizations[1]["client_id"], "dynamic-client");
        assert_eq!(
            authorizations[0]["redirect_uri"],
            authorizations[1]["redirect_uri"]
        );
        assert_eq!(
            stored_entry(&harness)["credentials"]["client_id"],
            "dynamic-client"
        );
    }

    #[tokio::test]
    async fn a_new_issuer_registers_a_new_client_instead_of_reusing_the_old_one() {
        let harness = harness().await;
        log_in(&harness).await;
        assert!(harness.secrets.raw("mcp/linear/client").is_some());
        harness.fake.alternate_issuer.store(true, Ordering::SeqCst);
        log_in(&harness).await;

        assert_eq!(
            harness.fake.registrations.lock().unwrap().len(),
            2,
            "a client registered with one authorization server is not handed to another"
        );
        let authorizations = harness.fake.authorizations.lock().unwrap();
        assert_eq!(authorizations[0]["client_id"], "dynamic-client");
        assert_eq!(authorizations[1]["client_id"], "dynamic-client-2");
        drop(authorizations);
        let entry = stored_entry(&harness);
        assert_eq!(entry["credentials"]["client_id"], "dynamic-client-2");
        assert_eq!(
            entry["credentials"]["issuer"],
            format!("{}/other-issuer", harness.fake.base)
        );
        let saved: Value =
            serde_json::from_str(&harness.secrets.raw("mcp/linear/client").unwrap()).unwrap();
        assert_eq!(
            saved["issuer"],
            format!("{}/other-issuer", harness.fake.base)
        );
        assert_eq!(saved["client_id"], "dynamic-client-2");
    }

    #[tokio::test]
    async fn a_redirected_callback_with_another_issuer_neither_exchanges_nor_stores() {
        let harness = harness().await;
        *harness.fake.callback_issuer.lock().unwrap() =
            Some("https://other-auth.example/issuer".to_owned());

        let run = run_login(&harness, None, Duration::from_secs(10), true, approve).await;

        let error = run
            .result
            .expect_err("the issuer is not the one discovered");
        assert!(
            error.problem().contains("issuer mismatch"),
            "{}",
            error.problem()
        );
        assert!(
            harness.fake.token_requests.lock().unwrap().is_empty(),
            "a callback from another issuer is never exchanged"
        );
        assert!(harness.secrets.raw("mcp/linear").is_none());
    }

    #[tokio::test]
    async fn a_saved_registration_is_usable_only_for_its_url_issuer_and_redirect() {
        let harness = harness().await;
        let registration = Registration {
            url: harness.url.as_str().to_owned(),
            issuer: harness.fake.base.clone(),
            client_id: "saved-client".to_owned(),
            client_secret: Some("saved-secret".to_owned()),
            redirect_uri: "http://127.0.0.1:43210/callback".to_owned(),
        };
        assert!(registration.usable_for(
            &harness.url,
            &harness.fake.base,
            "http://127.0.0.1:43210/callback"
        ));
        assert!(!registration.usable_for(
            &url(&format!("{}/other", harness.fake.base)),
            &harness.fake.base,
            "http://127.0.0.1:43210/callback"
        ));
        assert!(!registration.usable_for(
            &harness.url,
            "https://other-auth.example",
            "http://127.0.0.1:43210/callback"
        ));
        assert!(!registration.usable_for(
            &harness.url,
            &harness.fake.base,
            "http://127.0.0.1:43211/callback"
        ));
        assert_eq!(registration.redirect_port(), Some(43210));

        save_registration("linear", &registration, &harness.secrets.handle())
            .await
            .unwrap();
        let handle = harness.secrets.handle();
        assert!(
            load_registration("linear", &harness.url, &harness.fake.base, &handle)
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            load_registration(
                "linear",
                &url(&format!("{}/other", harness.fake.base)),
                &harness.fake.base,
                &handle
            )
            .await
            .unwrap()
            .is_none()
        );

        harness
            .secrets
            .put("mcp/linear/client", "{\"client_secret\": \"not-json");
        assert!(
            load_registration("linear", &harness.url, &harness.fake.base, &handle)
                .await
                .unwrap()
                .is_none(),
            "malformed registrations are ignored"
        );
    }

    async fn manager_for(harness: &Harness) -> Option<AuthorizationManager> {
        load_manager(
            "linear",
            &harness.url,
            None,
            &harness.secrets.handle(),
            None,
            TestHttp::new(),
        )
        .await
        .expect("loading does not fail")
    }

    async fn log_in(harness: &Harness) {
        run_login(harness, None, Duration::from_secs(10), true, approve)
            .await
            .result
            .expect("the login succeeds");
    }

    /// Store a login that expired long ago, as a server that last ran a while ago would have.
    async fn seed_expired_login(harness: &Harness, issuer: &str, refresh: &str) {
        let store =
            SecretCredentialStore::new("linear", &harness.url, None, &harness.secrets.handle());
        let credentials = credentials("dynamic-client", "access-seed", refresh)
            .with_issuer(Some(issuer.to_owned()));
        store.save(credentials).await.unwrap();
    }

    #[tokio::test]
    async fn after_a_login_the_stored_credentials_give_a_manager_that_serves_the_token() {
        let harness = harness().await;
        assert!(
            manager_for(&harness).await.is_none(),
            "nothing stored before the login"
        );

        log_in(&harness).await;

        let manager = manager_for(&harness)
            .await
            .expect("a manager after the login");
        assert_eq!(manager.get_access_token().await.unwrap(), "access-1");
    }

    #[tokio::test]
    async fn without_a_secret_store_there_is_no_manager() {
        let harness = harness().await;

        let manager = load_manager(
            "linear",
            &harness.url,
            None,
            &SecretsHandle::new(),
            None,
            TestHttp::new(),
        )
        .await
        .expect("a missing store is not an error");

        assert!(manager.is_none());
    }

    #[tokio::test]
    async fn a_login_stored_for_another_url_gives_no_manager() {
        let harness = harness().await;
        log_in(&harness).await;
        let moved = Harness {
            fake: Arc::clone(&harness.fake),
            secrets: Arc::clone(&harness.secrets),
            url: url(&format!("{}/other-endpoint", harness.fake.base)),
        };

        assert!(manager_for(&moved).await.is_none());
        assert!(
            manager_for(&harness).await.is_some(),
            "the original URL still works"
        );
    }

    #[tokio::test]
    async fn an_unparsable_stored_login_gives_no_manager() {
        let harness = harness().await;
        harness.secrets.put("mcp/linear", "{\"url\": 12");
        assert!(manager_for(&harness).await.is_none());

        log_in(&harness).await;

        assert!(
            manager_for(&harness).await.is_some(),
            "a new login replaces the junk"
        );
    }

    #[tokio::test]
    async fn an_expired_token_is_refreshed_and_the_new_credentials_are_written_back() {
        let harness = harness().await;
        seed_expired_login(&harness, &harness.fake.base, "refresh-seed").await;
        harness
            .fake
            .refresh_tokens
            .lock()
            .unwrap()
            .insert("refresh-seed".to_owned());
        let manager = manager_for(&harness).await.expect("a manager");

        let token = manager.get_access_token().await.unwrap();

        assert_eq!(token, "access-1");
        let entry = stored_entry(&harness);
        assert_eq!(
            entry["credentials"]["token_response"]["access_token"],
            "access-1"
        );
        assert_eq!(
            entry["credentials"]["token_response"]["refresh_token"],
            "refresh-1"
        );
        assert_eq!(entry["url"], harness.url.as_str());
        assert_eq!(
            harness.fake.form_value("refresh_token", "refresh_token"),
            vec!["refresh-seed".to_owned()]
        );
        assert_eq!(
            harness.fake.form_value("refresh_token", "resource"),
            vec![harness.url.to_string()]
        );
    }

    #[tokio::test]
    async fn two_processes_share_one_rotating_refresh_without_failing_login() {
        let harness = harness().await;
        seed_expired_login(&harness, &harness.fake.base, "refresh-seed").await;
        harness
            .fake
            .refresh_tokens
            .lock()
            .unwrap()
            .insert("refresh-seed".to_owned());
        let dir = tempfile::tempdir().expect("a lock directory");
        let manager = || async {
            load_manager(
                "linear",
                &harness.url,
                None,
                &harness.secrets.handle(),
                Some(dir.path()),
                TestHttp::new(),
            )
            .await
            .expect("loading does not fail")
            .expect("a manager")
        };
        let first = manager().await;
        let second = manager().await;

        let (one, two) = tokio::join!(first.get_access_token(), second.get_access_token());

        let mut tokens = [one.unwrap(), two.unwrap()];
        tokens.sort();
        assert_eq!(tokens, ["access-1", "access-2"]);
        assert_eq!(
            harness.fake.form_value("refresh_token", "refresh_token"),
            vec!["refresh-seed".to_owned(), "refresh-1".to_owned()],
            "the second process reads the token the first saved instead of reusing the rotated one"
        );
        assert_eq!(
            stored_entry(&harness)["credentials"]["token_response"]["refresh_token"],
            "refresh-2"
        );
    }

    #[tokio::test]
    async fn a_refresh_the_server_rejects_leaves_the_login_required() {
        let harness = harness().await;
        seed_expired_login(&harness, &harness.fake.base, "refresh-unknown").await;
        let manager = manager_for(&harness).await.expect("a manager");

        let error = manager
            .get_access_token()
            .await
            .expect_err("the refresh fails");

        assert!(
            matches!(error, AuthError::AuthorizationRequired),
            "{error:?}"
        );
        let entry = stored_entry(&harness);
        assert_eq!(
            entry["credentials"]["token_response"]["access_token"], "access-seed",
            "a failed refresh leaves the stored login alone"
        );
    }

    #[tokio::test]
    async fn stored_credentials_for_an_unreachable_server_are_a_connection_error() {
        let secrets = FakeSecretStore::new();
        let dead = url("http://127.0.0.1:1/mcp");
        let harness = Harness {
            fake: serve_fake(None).await,
            secrets,
            url: dead,
        };
        seed_expired_login(&harness, "http://127.0.0.1:1", "refresh-seed").await;

        let error = load_manager(
            "linear",
            &harness.url,
            None,
            &harness.secrets.handle(),
            None,
            TestHttp::new(),
        )
        .await
        .err()
        .expect("the server is down");

        assert_eq!(error.kind(), Kind::Connect);
        assert!(error.problem().contains("`linear`"), "{error}");
    }

    /// A fake server that only lets `registered-client` authenticate, with its secret
    /// stored under `linear-client-secret` unless `store_secret` is false.
    async fn confidential_harness(store_secret: bool) -> (Harness, OAuthConfig) {
        let fake = serve_fake(Some(("registered-client", "shh-client-secret"))).await;
        let harness = Harness {
            url: fake.mcp_url(),
            fake,
            secrets: FakeSecretStore::new(),
        };
        if store_secret {
            harness
                .secrets
                .put("linear-client-secret", "shh-client-secret");
        }
        let oauth = OAuthConfig {
            client_id: Some("registered-client".into()),
            client_secret: Some("linear-client-secret".into()),
            ..OAuthConfig::default()
        };
        (harness, oauth)
    }

    #[tokio::test]
    async fn scopes_from_config_are_requested_on_top_of_the_ones_the_challenge_names() {
        let harness = harness().await;
        let oauth = OAuthConfig {
            scopes: vec!["write".into(), "read".into()],
            ..OAuthConfig::default()
        };

        let run = run_login(
            &harness,
            Some(&oauth),
            Duration::from_secs(10),
            true,
            approve,
        )
        .await;

        let outcome = run.result.expect("the login succeeds");
        assert_eq!(outcome.scopes, vec!["read".to_owned(), "write".to_owned()]);
        assert_eq!(
            harness.fake.authorizations.lock().unwrap()[0]["scope"],
            "read write"
        );
        assert_eq!(
            harness.fake.registrations.lock().unwrap()[0]["scope"],
            "read write"
        );
    }

    #[tokio::test]
    async fn a_preregistered_public_client_logs_in_without_registering() {
        let harness = harness().await;
        let oauth = OAuthConfig {
            client_id: Some("my-public-client".into()),
            ..OAuthConfig::default()
        };

        let run = run_login(
            &harness,
            Some(&oauth),
            Duration::from_secs(10),
            true,
            approve,
        )
        .await;

        run.result.expect("the login succeeds");
        assert!(harness.fake.registrations.lock().unwrap().is_empty());
        assert_eq!(
            harness.fake.authorizations.lock().unwrap()[0]["client_id"],
            "my-public-client"
        );
        assert_eq!(
            stored_entry(&harness)["credentials"]["client_id"],
            "my-public-client"
        );
    }

    #[tokio::test]
    async fn a_preregistered_client_logs_in_with_its_stored_secret_and_refreshes_with_it() {
        let (harness, oauth) = confidential_harness(true).await;

        let run = run_login(
            &harness,
            Some(&oauth),
            Duration::from_secs(10),
            true,
            approve,
        )
        .await;

        run.result.expect("the login succeeds");
        assert!(
            harness.fake.registrations.lock().unwrap().is_empty(),
            "no registration"
        );
        assert_eq!(
            harness
                .fake
                .form_value("authorization_code", "client_secret"),
            vec!["shh-client-secret".to_owned()]
        );
        let raw = harness.secrets.raw("mcp/linear").unwrap();
        assert!(
            !raw.contains("shh-client-secret"),
            "the client secret stays in its own secret"
        );

        // Age the stored login so the next token read has to refresh.
        let mut entry = stored_entry(&harness);
        entry["credentials"]["token_received_at"] = json!(1_700_000_000);
        harness.secrets.put("mcp/linear", &entry.to_string());
        let manager = load_manager(
            "linear",
            &harness.url,
            Some(&oauth),
            &harness.secrets.handle(),
            None,
            TestHttp::new(),
        )
        .await
        .unwrap()
        .expect("a manager");

        assert_eq!(manager.get_access_token().await.unwrap(), "access-2");
        assert_eq!(
            harness.fake.form_value("refresh_token", "client_secret"),
            vec!["shh-client-secret".to_owned()]
        );
    }

    #[tokio::test]
    async fn a_client_secret_that_is_not_stored_fails_the_login_before_the_browser_opens() {
        let (harness, oauth) = confidential_harness(false).await;

        let run = run_login(
            &harness,
            Some(&oauth),
            Duration::from_secs(10),
            true,
            approve,
        )
        .await;

        let error = run.result.expect_err("the secret is missing");
        assert_eq!(error.kind(), Kind::MissingSecret);
        assert!(
            error.problem().contains("`linear-client-secret`"),
            "{error}"
        );
        assert!(run.opened.is_empty() && run.announced.is_empty());
    }

    fn query_value(url: &Url, key: &str) -> String {
        url.query_pairs()
            .find_map(|(name, value)| (name == key).then(|| value.into_owned()))
            .unwrap_or_default()
    }

    /// What the server's redirect would be if the person had pressed Deny.
    fn denial(callback: &Url, description: &str) -> Url {
        let mut denied = callback.clone();
        denied.set_query(None);
        denied
            .query_pairs_mut()
            .append_pair("error", "access_denied")
            .append_pair("error_description", description)
            .append_pair("state", &query_value(callback, "state"));
        denied
    }

    /// Nothing the server minted or saw may appear in an error, shown or debugged.
    fn assert_no_secret_in(fake: &Fake, error: &McpError) {
        let text = format!(
            "{} | {} | {error:?} | {error}",
            error.problem(),
            error.hint()
        );
        for secret in fake
            .secrets()
            .into_iter()
            .filter(|secret| !secret.is_empty())
        {
            assert!(!text.contains(&secret), "an error message carries a secret");
        }
    }

    #[tokio::test]
    async fn a_denied_login_reports_the_providers_reason_and_stores_nothing() {
        let harness = harness().await;
        let person = |authorization_url: String| async move {
            let callback = authorize_at(&authorization_url).await;
            let denied = denial(&callback, "the user said no\u{1b}[31m");
            assert_eq!(visit(&denied).await.0, 400);
        };

        let run = run_login(&harness, None, Duration::from_secs(10), true, person).await;

        let error = run.result.expect_err("the person denied the login");
        assert_eq!(error.kind(), Kind::Request);
        assert!(error.problem().contains("`linear`"), "{error}");
        assert!(error.problem().contains("access_denied"), "{error}");
        assert!(error.problem().contains("the user said no"), "{error}");
        assert!(
            !error.problem().contains('\u{1b}'),
            "terminal escapes are not passed on"
        );
        assert!(
            error.hint().contains("run the login again"),
            "{}",
            error.hint()
        );
        assert!(harness.secrets.raw("mcp/linear").is_none());
        assert!(
            harness.fake.token_requests.lock().unwrap().is_empty(),
            "no code was exchanged"
        );
    }

    #[tokio::test]
    async fn a_forged_callback_does_not_end_the_login_and_the_real_one_still_completes() {
        let harness = harness().await;
        let fake = Arc::clone(&harness.fake);
        let person = |authorization_url: String| async move {
            let callback = authorize_at(&authorization_url).await;
            let mut forged = callback.clone();
            forged.set_query(None);
            forged
                .query_pairs_mut()
                .append_pair("code", "forged-code")
                .append_pair("state", "forged-state");
            assert_eq!(visit(&forged).await.0, 400);
            assert!(
                fake.token_requests.lock().unwrap().is_empty(),
                "nothing was exchanged"
            );
            assert_eq!(visit(&callback).await.0, 200);
        };

        let run = run_login(&harness, None, Duration::from_secs(10), true, person).await;

        run.result.expect("the real callback completes the login");
        assert_eq!(
            harness.fake.form_value("authorization_code", "code").len(),
            1
        );
    }

    #[tokio::test]
    async fn a_login_nobody_finishes_times_out_with_a_clear_error() {
        let harness = harness().await;

        let run = run_login(
            &harness,
            None,
            Duration::from_millis(150),
            true,
            |_| async {},
        )
        .await;

        let error = run.result.expect_err("nobody approved");
        assert_eq!(error.kind(), Kind::Request);
        assert!(error.problem().contains("`linear`"), "{error}");
        assert!(error.problem().contains("timed out"), "{error}");
        assert!(
            error.hint().contains("run the login again"),
            "{}",
            error.hint()
        );
        assert!(harness.secrets.raw("mcp/linear").is_none());
    }

    #[tokio::test]
    async fn a_callback_port_that_is_taken_is_a_config_error_naming_the_setting() {
        let harness = harness().await;
        let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().port();
        let oauth = OAuthConfig {
            callback_port: Some(port),
            ..OAuthConfig::default()
        };

        let run = run_login(
            &harness,
            Some(&oauth),
            Duration::from_secs(10),
            true,
            approve,
        )
        .await;

        let error = run.result.expect_err("the port is in use");
        assert_eq!(error.kind(), Kind::Config);
        assert!(error.problem().contains("`oauth.callback_port`"), "{error}");
        assert!(error.problem().contains(&port.to_string()), "{error}");
        assert!(error.problem().contains("`linear`"), "{error}");
        assert!(
            run.opened.is_empty(),
            "the browser is not opened for a login that cannot finish"
        );
        assert!(harness.fake.registrations.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn the_configured_callback_port_is_the_one_in_the_redirect() {
        let harness = harness().await;
        let port = {
            let probe = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            probe.local_addr().unwrap().port()
        };
        let oauth = OAuthConfig {
            callback_port: Some(port),
            ..OAuthConfig::default()
        };

        let run = run_login(
            &harness,
            Some(&oauth),
            Duration::from_secs(10),
            true,
            approve,
        )
        .await;

        run.result.expect("the login succeeds");
        assert_eq!(
            harness.fake.registrations.lock().unwrap()[0]["redirect_uris"][0],
            format!("http://127.0.0.1:{port}/callback")
        );
    }

    #[tokio::test]
    async fn without_a_secret_store_the_login_stops_first_and_names_the_secrets_plugin() {
        let harness = harness().await;
        let opened = AtomicBool::new(false);
        let open = |_: &str| {
            opened.store(true, Ordering::SeqCst);
            true
        };

        let error = login(LoginPlan {
            server: "linear",
            url: &harness.url,
            oauth: None,
            secrets: &SecretsHandle::new(),
            http: TestHttp::new(),
            open_browser: &open,
            announce: &|_: &str| {},
        })
        .await
        .expect_err("nowhere to keep the login");

        assert!(error.problem().contains("`linear`"), "{error}");
        assert!(error.problem().contains("secret store"), "{error}");
        assert!(
            error.hint().contains("`secrets` plugin"),
            "{}",
            error.hint()
        );
        assert!(!opened.load(Ordering::SeqCst));
        assert!(harness.fake.registrations.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_code_the_server_refuses_fails_the_login_and_stores_nothing() {
        let harness = harness().await;
        harness.fake.reject_codes.store(true, Ordering::SeqCst);

        let run = run_login(&harness, None, Duration::from_secs(10), true, approve).await;

        let error = run.result.expect_err("the exchange is refused");
        assert!(error.problem().contains("`linear`"), "{error}");
        assert!(error.problem().contains("invalid_grant"), "{error}");
        assert_no_secret_in(&harness.fake, &error);
        assert!(harness.secrets.raw("mcp/linear").is_none());
    }

    #[tokio::test]
    async fn a_secret_store_that_refuses_the_write_fails_the_login_with_its_reason() {
        let harness = harness().await;
        harness.secrets.fault(Fault::FailWrites);

        let run = run_login(&harness, None, Duration::from_secs(10), true, approve).await;

        let error = run.result.expect_err("the credentials cannot be kept");
        assert!(
            error.problem().contains("keychain refused the write"),
            "{error}"
        );
        assert!(error.hint().contains("secrets"), "{}", error.hint());
        assert_no_secret_in(&harness.fake, &error);
    }

    #[tokio::test]
    async fn a_secret_store_that_loses_the_write_is_reported_instead_of_trusted() {
        let harness = harness().await;
        harness.secrets.fault(Fault::DropWrites);

        let run = run_login(&harness, None, Duration::from_secs(10), true, approve).await;

        let error = run.result.expect_err("nothing was kept");
        assert!(error.problem().contains("not stored"), "{error}");
        assert_no_secret_in(&harness.fake, &error);
    }

    #[tokio::test]
    async fn a_server_that_does_not_speak_oauth_points_at_registering_a_client() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let app = Router::new().route("/mcp", get(|| async { "hello" }));
        tokio::spawn(async move { axum::serve(listener, app).await });
        let harness = Harness {
            fake: serve_fake(None).await,
            secrets: FakeSecretStore::new(),
            url: url(&format!("{base}/mcp")),
        };

        let run = run_login(&harness, None, Duration::from_secs(10), true, approve).await;

        let error = run.result.expect_err("there is nothing to register with");
        assert!(error.problem().contains("`linear`"), "{error}");
        assert!(error.problem().contains("registering"), "{error}");
        assert!(error.hint().contains("oauth.client_id"), "{}", error.hint());
        assert!(run.opened.is_empty());
    }

    #[tokio::test]
    async fn an_unreachable_server_is_a_connection_error_on_login() {
        let harness = Harness {
            fake: serve_fake(None).await,
            secrets: FakeSecretStore::new(),
            url: url("http://127.0.0.1:1/mcp"),
        };

        let run = run_login(&harness, None, Duration::from_secs(10), true, approve).await;

        let error = run.result.expect_err("nothing listens there");
        assert_eq!(error.kind(), Kind::Connect);
        assert!(error.problem().contains("`linear`"), "{error}");
    }

    #[tokio::test]
    async fn a_browser_that_cannot_be_opened_leaves_the_person_the_url_and_the_login_still_works() {
        let harness = harness().await;

        let run = run_login(&harness, None, Duration::from_secs(10), false, approve).await;

        run.result.expect("the person opened the URL by hand");
        assert_eq!(run.opened.len(), 1, "opening was still attempted");
        assert!(
            run.announced[0].starts_with("Open this URL"),
            "{}",
            run.announced[0]
        );
        assert!(run.announced[0].contains(&run.opened[0]));
    }

    #[test]
    fn a_servers_credentials_live_under_its_own_name() {
        assert_eq!(credential_name("linear"), "mcp/linear");
        assert_eq!(credential_name("my-server"), "mcp/my-server");
    }

    #[tokio::test]
    async fn a_login_shows_nothing_secret_to_the_person_a_log_or_a_debug_print() {
        let harness = harness().await;
        let run = run_login(&harness, None, Duration::from_secs(10), true, approve).await;
        let outcome = run.result.expect("the login succeeds");
        let store =
            SecretCredentialStore::new("linear", &harness.url, None, &harness.secrets.handle());
        let loaded = store.load().await.unwrap().expect("stored credentials");

        let visible = format!(
            "{outcome:?} {:?} {:?} {store:?} {loaded:?} {:?}",
            run.announced,
            run.opened,
            harness.secrets.handle()
        );

        let secrets = harness.fake.secrets();
        for expected in ["access-1", "refresh-1", "code-1"] {
            assert!(
                secrets.iter().any(|secret| secret == expected),
                "the scan covers {expected}"
            );
        }
        assert!(
            secrets.iter().any(|secret| secret.len() >= 43),
            "the scan covers the PKCE verifier"
        );
        for secret in secrets.iter().filter(|secret| !secret.is_empty()) {
            assert!(
                !visible.contains(secret),
                "something printable carries a secret"
            );
        }
    }

    #[tokio::test]
    async fn a_connection_that_closes_before_finishing_its_request_is_ignored() {
        let (addr, waiting) = waiting_for("state-1", Duration::from_secs(10)).await;
        let mut dropped = TcpStream::connect(addr).await.unwrap();
        dropped
            .write_all(b"GET /callback?code=forged&st")
            .await
            .unwrap();
        drop(dropped);

        fetch(addr, "/callback?code=code-1&state=state-1").await;

        let Ok(Callback::Granted { code, .. }) = finished(waiting).await else {
            panic!("expected a granted callback");
        };
        assert_eq!(code, "code-1");
    }

    #[tokio::test]
    async fn a_denial_without_a_description_still_names_the_error() {
        let harness = harness().await;
        let person = |authorization_url: String| async move {
            let callback = authorize_at(&authorization_url).await;
            let mut denied = callback.clone();
            denied.set_query(None);
            denied
                .query_pairs_mut()
                .append_pair("error", "server_error")
                .append_pair("state", &query_value(&callback, "state"));
            assert_eq!(visit(&denied).await.0, 400);
        };

        let run = run_login(&harness, None, Duration::from_secs(10), true, person).await;

        let error = run.result.expect_err("the server reported an error");
        assert!(error.problem().ends_with("(server_error)"), "{error}");
    }

    #[test]
    fn printable_folds_to_one_line_cuts_first_and_spells_controls() {
        let text = format!("  one\ntwo{}  {}", '\u{1b}', "x".repeat(250));
        let printed = printable(&text);
        assert!(printed.starts_with("one two\\u{1b} "), "{printed}");
        assert!(printed.ends_with('x'), "{printed}");
        assert_eq!(printable(&"x".repeat(250)).chars().count(), 200);
        assert!(!printed.contains('\u{1b}'));
        assert_eq!(printable("short\u{202e}"), "short\\u{202e}");
    }

    #[test]
    fn login_prompt_spells_server_text_without_changing_the_clean_url() {
        assert_eq!(
            login_prompt("demo", "https://auth.example/authorize?state=1"),
            "Open this URL in a browser to log in to `demo`:\nhttps://auth.example/authorize?state=1"
        );
        let hostile = login_prompt("srv\u{1b}", "https://auth.example/\u{202e}?state=1");
        assert_eq!(
            hostile,
            "Open this URL in a browser to log in to `srv\\u{1b}`:\nhttps://auth.example/\\u{202e}?state=1"
        );
    }
}
