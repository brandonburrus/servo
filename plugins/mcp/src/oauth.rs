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
use servo_agent_plugin_sdk::{SecretStore, SecretValue, SecretsHandle};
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
                "this build has no secret store; enable the secrets plugin".into(),
            )
        })
    }
}

/// Run a secret store call off the async threads.
///
/// The store's error text never carries a secret value (the SDK's `Error::Secret`
/// promises that), so it is safe to pass on.
async fn blocking<T: Send + 'static>(
    call: impl FnOnce() -> servo_agent_plugin_sdk::Result<T> + Send + 'static,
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

/// How long to wait for a refresh lock held by another process.
///
/// It is held for one exchange of a token, which takes a second or so. This is well below
/// what one handshake may take, so that a connection fails with the reason and not for its
/// length, and with its retries a connection still outlasts a slow exchange.
const REFRESH_LOCK_PATIENCE: Duration = Duration::from_secs(10);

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
        let opened = path.clone();
        let file = tokio::task::spawn_blocking(move || -> std::io::Result<File> {
            fs::create_dir_all(&dir)?;
            OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .open(opened)
        })
        .await
        .map_err(|_| AuthError::CredentialStoreError("the refresh lock call was cancelled".into()))?
        .map_err(|error| {
            AuthError::CredentialStoreError(format!("could not open the refresh lock: {error}"))
        })?;
        let deadline = tokio::time::Instant::now() + REFRESH_LOCK_PATIENCE;
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Some(file)),
                Err(TryLockError::WouldBlock) if tokio::time::Instant::now() >= deadline => {
                    return Err(AuthError::CredentialStoreError(format!(
                        "could not take the refresh lock {}: another process does not let go of \
                         it; end the process that lsof shows for the lock, and try again",
                        path.display()
                    )));
                }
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
                    // Read what the refusal is answering first: closing a socket
                    // with an unread request resets it and can swallow the reply.
                    let _ = tokio::time::timeout(REFUSE_TIMEOUT, read_head(&mut stream)).await;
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
            format!("mcp server {server} login failed: could not encode its client registration"),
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
                "mcp server {server} has nowhere to keep a login: this build has no secret store"
            ),
            "enable the secrets plugin, then run the login again",
        ));
    }
    let preregistered = preregistered(server, oauth, secrets).await?;
    let mut manager = AuthorizationManager::new_with_oauth_http_client(url.as_str(), http)
        .await
        .map_err(|error| auth_error(server, &error))?;
    manager.set_credential_store(SecretCredentialStore::new(server, url, oauth, secrets));
    // Servers with their login page on another origin than the issuer often leave `iss`
    // out of the callback, and the person could do nothing about a refusal. One that
    // names another issuer is still refused, and so is a missing one that the server
    // said it sends.
    manager.set_allow_missing_response_issuer(true);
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
                        "mcp server {server} cannot listen on port {port} (oauth.callback_port): {error}"
                    ),
                    "free the port, or choose another one in oauth.callback_port",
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
        "Open this URL in a browser to log in to {}:\n{}",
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
        format!("mcp server {server} login failed: {what}"),
        hint,
    )
}

/// Explain an rmcp failure to the person, without passing on anything but its text.
///
/// rmcp's messages describe what failed and never quote a token, code, or verifier.
fn auth_error(server: &str, error: &AuthError) -> McpError {
    match error {
        // Not the address, which can have been filled in from the environment.
        AuthError::DiscoveryRequestFailed { source, .. } => McpError::connect(
            server,
            format!("how it logs in could not be read: {source}"),
        ),
        AuthError::RegistrationFailed(detail) => failed(
            server,
            format!(
                "registering Servo as a client failed: {}",
                printable(detail)
            ),
            "if the server does not register clients itself, register one with its authorization server and set oauth.client_id (and oauth.client_secret) in the server's entry",
        ),
        AuthError::CredentialStoreError(detail) => failed(
            server,
            format!("the secret store failed: {}", printable(detail)),
            "check that the secrets plugin is enabled and the keychain is unlocked",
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
            format!("mcp server {server}: could not delete its stored login: {error}"),
            "check that the secret store is available, then try again",
        ));
    }
    Ok(removed)
}

#[cfg(test)]
mod tests;
