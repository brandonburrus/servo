//! The MCP client handshake, shared by every transport.

use std::borrow::Cow;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use rmcp::handler::client::ClientHandler;
use rmcp::model::{
    ClientCapabilities, ClientConfig, DiscoverRequestMethod, ElicitRequestParams, ElicitResult,
    ElicitationAction, ElicitationCapability, ErrorCode, ErrorData, FormElicitationCapability,
    Implementation, JsonRpcMessage, ProtocolVersion, RequestId, RootsCapabilities,
    ServerNotification, ServerResult, SubscriptionFilter, UrlElicitationCapability,
};
use rmcp::service::{
    ClientCacheConfig, ClientInitializeError, ClientLifecycleMode, ClientServiceExt,
    NotificationContext, Peer, RequestContext, RoleClient, RunningService, RxJsonRpcMessage,
    ServiceError, Subscription, TxJsonRpcMessage,
};
use rmcp::transport::{IntoTransport, Transport};
use servo_agent_plugin_sdk::{CanvasLink, ElicitationOutcome, ElicitationRequest, SessionOps};
use tokio::sync::Notify;
use tokio::time::Instant;

use crate::error::McpError;

/// How long a server has to finish the handshake before the attempt fails.
pub(crate) const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);

/// What a server has sent of its own accord on one connection: that what it listed is not so
/// any more, and what it asks the owner.
#[derive(Debug, Default)]
pub(crate) struct Stale {
    /// Set until the tools are listed again.
    pub(crate) tools: AtomicBool,
    /// Whether the server is known to say so when its tools change.
    pub(crate) tells_of_tools: AtomicBool,
    /// Set off by a change to the prompts or the resources.
    pub(crate) offers: Notify,
    /// How long the owner has been thinking about its questions.
    pub(crate) asked: Asked,
}

/// The time in which at least one question of a connection stood open. It is the owner's, and
/// not part of what the server took.
#[derive(Debug, Default)]
pub(crate) struct Asked(Mutex<Waits>);

#[derive(Debug, Default)]
struct Waits {
    open: usize,
    /// When the first of those that are open was asked.
    since: Option<Instant>,
    /// The time that is over.
    past: Duration,
}

impl Asked {
    fn waits(&self) -> std::sync::MutexGuard<'_, Waits> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Count a question as open until the answer is dropped.
    pub(crate) fn open(&self) -> Open<'_> {
        let mut waits = self.waits();
        waits.open += 1;
        waits.since.get_or_insert_with(Instant::now);
        Open(self)
    }

    /// Whether a question is open, and how long there was one so far.
    pub(crate) fn waited(&self) -> (bool, Duration) {
        let waits = self.waits();
        let now = waits.since.map(|since| since.elapsed());
        (now.is_some(), waits.past + now.unwrap_or_default())
    }
}

/// One question that waits for the owner.
pub(crate) struct Open<'a>(&'a Asked);

impl Drop for Open<'_> {
    fn drop(&mut self) {
        let mut waits = self.0.waits();
        waits.open -= 1;
        if waits.open == 0
            && let Some(since) = waits.since.take()
        {
            waits.past += since.elapsed();
        }
    }
}

/// The session an MCP connection asks for help with server questions.
///
/// A connection outlives any one command, so the handle is attached when a session
/// command runs and kept for later calls on the same connection. A connection with
/// no handle declines every elicitation rather than guessing.
#[derive(Default)]
pub(crate) struct ElicitationBridge {
    session: Mutex<Option<Weak<dyn SessionOps>>>,
    /// The apps that show the pages of tools, which a server is told about.
    apps: Mutex<Option<CanvasLink>>,
}

impl ElicitationBridge {
    /// Remember `session`, if there is one. A call with no session never erases the
    /// handle an earlier call attached.
    pub(crate) fn attach(&self, session: Option<Arc<dyn SessionOps>>) {
        if let Some(session) = session {
            *self.session.lock().unwrap_or_else(PoisonError::into_inner) =
                Some(Arc::downgrade(&session));
        }
    }

    /// Have servers that start from now on hear of the apps that `link` leads to.
    pub(crate) fn shows_on(&self, link: CanvasLink) {
        *self.apps.lock().unwrap_or_else(PoisonError::into_inner) = Some(link);
    }

    fn shows_pages(&self) -> bool {
        let apps = self.apps.lock().unwrap_or_else(PoisonError::into_inner);
        apps.as_ref().is_some_and(CanvasLink::is_offered)
    }

    fn session(&self) -> Option<Arc<dyn SessionOps>> {
        self.session
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .and_then(Weak::upgrade)
    }

    /// Ask the attached session to resolve one elicitation from `server`.
    ///
    /// Without a session, or for a request kind this client does not know, the
    /// answer is a decline: nothing is accepted that no one saw.
    pub(crate) async fn answer(
        &self,
        server: &str,
        request_id: String,
        request: ElicitRequestParams,
        cancelled: impl std::future::Future<Output = ()> + Send,
    ) -> ElicitResult {
        let (mode, message, requested_schema, url) = match request {
            ElicitRequestParams::FormElicitationParams {
                message,
                requested_schema,
                ..
            } => {
                let schema = match serde_json::to_value(requested_schema) {
                    Ok(schema) => Some(schema),
                    Err(_) => return declined(),
                };
                ("form", message, schema, None)
            }
            ElicitRequestParams::UrlElicitationParams { message, url, .. } => {
                ("url", message, None, Some(url))
            }
            _ => return declined(),
        };
        let Some(session) = self.session() else {
            return declined();
        };
        let request =
            ElicitationRequest::new(server.to_owned(), request_id, mode.to_owned(), message)
                .with_requested_schema(requested_schema)
                .with_url(url);
        let outcome = tokio::select! {
            biased;
            () = cancelled => {
                ElicitationOutcome::cancelled("cancel", Some("cancelled".to_owned()))
            }
            outcome = session.elicit(request) => outcome,
        };
        match outcome.action.as_str() {
            "accept" => match outcome.content {
                Some(content) => ElicitResult::new(ElicitationAction::Accept).with_content(content),
                None => ElicitResult::new(ElicitationAction::Accept),
            },
            "cancel" => ElicitResult::new(ElicitationAction::Cancel),
            _ => ElicitResult::new(ElicitationAction::Decline),
        }
    }
}

/// The client's side of one connection.
///
/// It answers the server's questions about who the client is, notes when the
/// server says that a list changed, so the plugin fetches it again,
/// and routes authorisation requests to the session's owner.
#[derive(Clone)]
pub(crate) struct Handler {
    stale: Arc<Stale>,
    project_root: Option<PathBuf>,
    server: Arc<str>,
    elicitation: Arc<ElicitationBridge>,
}

impl fmt::Debug for Handler {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Handler")
            .field("server", &self.server)
            .field("stale", &self.stale)
            .finish_non_exhaustive()
    }
}

/// The answer to a server that asks for the roots.
#[allow(deprecated)]
pub(crate) fn roots(project_root: Option<&Path>) -> rmcp::model::ListRootsResult {
    let uri = project_root.and_then(|root| url::Url::from_file_path(root).ok());
    let roots = uri.map(|uri| rmcp::model::Root::new(uri.to_string()));
    rmcp::model::ListRootsResult::new(roots.into_iter().collect())
}

/// The first wait before the list changes are asked for again, and the longest. Each wait
/// doubles, because some hosts cut every stream after a while.
const LISTEN_AGAIN: (Duration, Duration) = (Duration::from_secs(1), Duration::from_secs(300));

/// Hear of the server's list changes for as long as the connection is up.
///
/// From protocol 2026-07-28 on a server says so only on a stream that the client opened for it.
/// One of an earlier protocol says so unasked, which reaches the [`Handler`].
pub(crate) async fn listen(peer: Peer<RoleClient>, stale: Arc<Stale>, server: String) {
    let Some(info) = peer.peer_info() else {
        return;
    };
    let can = &info.capabilities;
    let tools = can.tools.as_ref().and_then(|it| it.list_changed);
    if info.protocol_version.has_initialize() {
        stale
            .tells_of_tools
            .store(tools == Some(true), Ordering::SeqCst);
        return;
    }
    let mut wanted = SubscriptionFilter::new();
    wanted.tools_list_changed = tools.filter(|says| *says);
    wanted.prompts_list_changed =
        (can.prompts.as_ref().and_then(|it| it.list_changed)).filter(|says| *says);
    wanted.resources_list_changed =
        (can.resources.as_ref().and_then(|it| it.list_changed)).filter(|says| *says);
    if wanted == SubscriptionFilter::new() {
        return;
    }
    let (mut wait, longest) = LISTEN_AGAIN;
    while !peer.is_transport_closed() {
        match peer.listen(wanted.clone()).await {
            Ok(subscription) => {
                hear(subscription, &stale).await;
                stale.tells_of_tools.store(false, Ordering::SeqCst);
                stale.tools.store(true, Ordering::SeqCst);
            }
            // It has answered, so asking again would change nothing.
            Err(ServiceError::McpError(error)) if !is_stream_closed(&error) => {
                tracing::debug!(target: "servo_mcp", server, "it does not tell of changes: {error}");
                return;
            }
            Err(error) => {
                tracing::debug!(target: "servo_mcp", server, "could not ask for changes: {error}");
            }
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(longest);
    }
}

/// Note what `subscription` says until it ends.
async fn hear(mut subscription: Subscription, stale: &Stale) {
    // What changed before it was open was not said.
    let tools = subscription.acknowledged().tools_list_changed == Some(true);
    stale.tools.store(true, Ordering::SeqCst);
    stale.tells_of_tools.store(tools, Ordering::SeqCst);
    stale.offers.notify_one();
    while let Ok(Some(said)) = subscription.next().await {
        match said {
            ServerNotification::ToolListChangedNotification(_) => {
                stale.tools.store(true, Ordering::SeqCst);
            }
            ServerNotification::PromptListChangedNotification(_)
            | ServerNotification::ResourceListChangedNotification(_) => stale.offers.notify_one(),
            _ => {}
        }
    }
}

/// The message rmcp uses for a streamable HTTP response stream that ended
/// before its final response. A request is not safe to repeat after that.
pub(crate) const STREAM_CLOSED: &str =
    "streamable HTTP response stream closed before its final response";

/// Whether an MCP error is rmcp's signal that a response stream ended before
/// its final response. The marker's random token is not part of the contract;
/// the exact message and a numeric marker are what is observable.
pub(crate) fn is_stream_closed(data: &ErrorData) -> bool {
    data.code == ErrorCode::INTERNAL_ERROR
        && data.message == STREAM_CLOSED
        && data
            .data
            .as_ref()
            .and_then(|data| data.get("io.modelcontextprotocol/transportClosed"))
            .is_some_and(serde_json::Value::is_u64)
}

impl ClientHandler for Handler {
    fn get_info(&self) -> ClientConfig {
        let mut capabilities = ClientCapabilities::default();
        if self.project_root.is_some() {
            capabilities.roots = Some(RootsCapabilities::default());
        }
        capabilities.elicitation = Some(
            ElicitationCapability::new()
                .with_form(FormElicitationCapability::new())
                .with_url(UrlElicitationCapability::new()),
        );
        if self.elicitation.shows_pages() {
            capabilities.extensions = Some(crate::views::apps::capability());
        }
        ClientConfig::new(
            capabilities,
            Implementation::new("servo", env!("CARGO_PKG_VERSION")),
        )
    }

    #[allow(deprecated)]
    async fn list_roots(
        &self,
        _context: rmcp::service::RequestContext<RoleClient>,
    ) -> Result<rmcp::model::ListRootsResult, rmcp::ErrorData> {
        Ok(roots(self.project_root.as_deref()))
    }

    async fn create_elicitation(
        &self,
        request: ElicitRequestParams,
        context: RequestContext<RoleClient>,
    ) -> Result<ElicitResult, ErrorData> {
        let _open = self.stale.asked.open();
        Ok(self
            .elicitation
            .answer(
                &self.server,
                context.id.to_string(),
                request,
                context.ct.cancelled(),
            )
            .await)
    }

    async fn on_tool_list_changed(&self, _context: NotificationContext<RoleClient>) {
        self.stale.tools.store(true, Ordering::SeqCst);
    }

    async fn on_prompt_list_changed(&self, _context: NotificationContext<RoleClient>) {
        self.stale.offers.notify_one();
    }

    async fn on_resource_list_changed(&self, _context: NotificationContext<RoleClient>) {
        self.stale.offers.notify_one();
    }
}

fn declined() -> ElicitResult {
    ElicitResult::new(ElicitationAction::Decline)
}

/// A connected client.
pub(crate) type Client = RunningService<RoleClient, Handler>;

/// Why a connection did not come up.
#[derive(Debug)]
pub(crate) enum StartError {
    /// The server answered that it needs authorization.
    AuthRequired,
    /// A failure worth trying again: the server may simply not be up yet.
    Failed(String),
    /// The other side was gone before it had answered, which is worth trying again too.
    Ended(String),
    /// A failure trying again will not change: a program that does not exist, a
    /// handshake that never finished.
    Permanent(String),
    /// A program that was started and did not come up. Trying again will not change it.
    Program(Failed),
    /// A failure that says itself what to do about it.
    Known(McpError),
}

/// How a program did not come up.
#[derive(Debug)]
pub(crate) struct Failed {
    pub detail: String,
    /// Whether it was gone before it had answered.
    pub ended: bool,
    /// The last that it wrote to its standard error.
    pub wrote: Option<String>,
    /// What to do about it, when there is more than looking at its entry.
    pub advice: Option<String>,
}

impl StartError {
    /// What failed, and whether the other side was gone. An error is one that says more.
    pub(crate) fn detail(self) -> Result<(String, bool), Self> {
        match self {
            Self::Failed(detail) | Self::Permanent(detail) => Ok((detail, false)),
            Self::Ended(detail) => Ok((detail, true)),
            other => Err(other),
        }
    }
}

/// A transport that lets a server go on with an older protocol when it knows
/// `server/discover` and refuses every version that has it.
///
/// Such a server names the versions that it speaks. rmcp ends the connection there, because
/// none of them is on the list it asks for, though `initialize` would have been answered.
/// Told that the server doesn't know the request, rmcp goes on to that by itself.
struct OlderToo<T>(T);

impl<T: Transport<RoleClient>> Transport<RoleClient> for OlderToo<T> {
    type Error = T::Error;

    fn name() -> Cow<'static, str> {
        T::name()
    }

    fn send(
        &mut self,
        item: TxJsonRpcMessage<RoleClient>,
    ) -> impl Future<Output = Result<(), Self::Error>> + Send + 'static {
        self.0.send(item)
    }

    async fn receive(&mut self) -> Option<RxJsonRpcMessage<RoleClient>> {
        let mut message = self.0.receive().await?;
        if let Some((id, speaks)) = refused_version(&message)
            && !speaks.contains(&ProtocolVersion::LATEST)
            && speaks
                .iter()
                .any(|version| ProtocolVersion::known_up_to(&OLDER).contains(version))
        {
            let unknown = ErrorData::method_not_found::<DiscoverRequestMethod>();
            message = JsonRpcMessage::error(unknown, id);
        }
        Some(message)
    }

    fn close(&mut self) -> impl Future<Output = Result<(), Self::Error>> + Send {
        self.0.close()
    }
}

/// The newest version that starts with `initialize`.
const OLDER: ProtocolVersion = ProtocolVersion::LATEST_WITH_INITIALIZE;

/// The versions that a server named in an answer about them, and the request it answers.
fn refused_version(
    message: &RxJsonRpcMessage<RoleClient>,
) -> Option<(Option<RequestId>, Vec<ProtocolVersion>)> {
    match message {
        JsonRpcMessage::Response(response) => match &response.result {
            ServerResult::DiscoverResult(result) => {
                Some((Some(response.id.clone()), result.supported_versions.clone()))
            }
            _ => None,
        },
        JsonRpcMessage::Error(refused)
            if refused.error.code == ErrorCode::UNSUPPORTED_PROTOCOL_VERSION =>
        {
            let speaks = refused.error.data.as_ref()?.get("supported")?.clone();
            Some((refused.id.clone(), serde_json::from_value(speaks).ok()?))
        }
        _ => None,
    }
}

/// Run the handshake over `transport`.
///
/// The client first asks `server/discover` (protocol 2026-07-28) and, when the
/// server is older, falls back to `initialize` with 2025-11-25, which servers
/// back to 2024-11-05 accept. `stale` is told when the server reports that a
/// list changed.
pub(crate) async fn serve<T, E, A>(
    transport: T,
    server: &str,
    stale: Arc<Stale>,
    project_root: Option<&Path>,
    elicitation: Arc<ElicitationBridge>,
) -> Result<Client, StartError>
where
    T: IntoTransport<RoleClient, E, A>,
    E: std::error::Error + Send + Sync + 'static,
{
    let lifecycle = ClientLifecycleMode::Auto {
        // rmcp refuses an empty list: it is the order of revisions to ask for.
        preferred_versions: vec![ProtocolVersion::LATEST],
        legacy_version: Some(OLDER),
    };
    let handshake = Handler {
        stale,
        project_root: project_root.map(Path::to_path_buf),
        server: Arc::from(server),
        elicitation,
    }
    .serve_with_lifecycle(OlderToo(transport.into_transport()), lifecycle);
    match tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake).await {
        Ok(Ok(client)) => {
            // `Server` keeps the tools itself, and knows when it needs them anew. A second copy
            // in rmcp would only answer in between.
            let off = ClientCacheConfig::disabled();
            client.peer().set_response_cache_config(off).await;
            Ok(client)
        }
        Ok(Err(error)) if error.is_authorization_required() => Err(StartError::AuthRequired),
        Ok(Err(
            error @ (ClientInitializeError::ConnectionClosed(_)
            | ClientInitializeError::TransportError { .. }),
        )) => Err(StartError::Ended(describe(&error))),
        Ok(Err(error)) => Err(StartError::Failed(describe(&error))),
        Err(_) => Err(StartError::Permanent(format!(
            "the handshake took longer than {} seconds",
            HANDSHAKE_TIMEOUT.as_secs()
        ))),
    }
}

fn describe(error: &ClientInitializeError) -> String {
    let text = error.to_string();
    text.lines()
        .next()
        .unwrap_or("the handshake failed")
        .to_owned()
}

#[cfg(test)]
mod tests;
