//! One connection per configured server: started on demand, kept for the session.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use rmcp::RoleClient;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ErrorCode, ErrorData, InputRequest,
    InputRequiredResult, Task, TaskStatus, Tool,
};
use rmcp::service::{Peer, ServiceError};
use servo_agent_sdk::{ConfigScope, SecretsHandle};
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio::time::Instant;

use crate::client::{Client, StartError};
use crate::config::{Entry, Resolved, ServerDef, Transport, ValueSource};
use crate::error::{Kind, McpError};
use crate::pids;
use crate::remote::{self, RemoteRequest};
use crate::stdio::{self, StderrTail};

/// How long to wait before each reconnection attempt after a failed start.
///
/// Three retries bound the damage of a server that is slow to come up; a failure
/// that retrying cannot change (a program that does not exist) is not retried.
const RETRY_DELAYS: [Duration; 3] = [
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
];

/// How long one whole connection attempt, retries included, may take.
const CONNECT_BUDGET: Duration = Duration::from_secs(75);

/// How long a failed connection attempt is remembered, so queued callers do not
/// each pay for the same retry cycle.
const FAILURE_CACHE: Duration = Duration::from_secs(5);

/// How long listing a server's tools may take before it is reported as stuck.
const LIST_TIMEOUT: Duration = Duration::from_secs(60);

/// How long one tool call may take before the connection is dropped.
const CALL_TIMEOUT: Duration = Duration::from_secs(120);

/// The message rmcp uses for a streamable HTTP response stream that ended
/// before its final response. A request is not safe to repeat after that.
const STREAM_CLOSED: &str = "streamable HTTP response stream closed before its final response";

/// How long closing the connections at session end may take, in all.
///
/// The session-end hook is timed out at five seconds by default, so the budget stays
/// under that.
const SHUTDOWN_BUDGET: Duration = Duration::from_millis(4500);

/// How long one server gets to finish closing: the program is given three seconds to
/// leave when its input closes, then its whole process group is sent SIGTERM, and
/// anything still running is killed after the group's grace.
const CLOSE_WAIT: Duration = Duration::from_secs(4);

/// What a server connection is made of once it is up.
struct Live {
    /// Identifies this connection so a late failure cannot tear down a newer one.
    generation: u64,
    client: Client,
    /// Set by the handler when the server says its tool list changed.
    stale: Arc<AtomicBool>,
    /// The program's last words, for stdio servers.
    stderr: Option<Arc<StderrTail>>,
}

/// Everything a start needs. `cwd` is where a stdio server runs.
pub(crate) struct StartContext<'a> {
    pub def: &'a ServerDef,
    pub cwd: &'a Path,
    pub project_root: Option<&'a Path>,
    pub lock_dir: Option<&'a Path>,
    pub pid_dir: Option<&'a Path>,
    pub secrets: &'a SecretsHandle,
    pub stale: Arc<AtomicBool>,
}

/// Brings a connection up. The seam tests replace, so a connection's behavior can
/// be exercised without starting a real program or opening a real socket.
#[async_trait]
pub(crate) trait Starter: Send + Sync {
    async fn start(
        &self,
        context: StartContext<'_>,
    ) -> Result<(Client, Option<Arc<StderrTail>>), StartFailure>;
}

/// Why a start failed, and whether starting again could help.
#[derive(Debug)]
pub(crate) struct StartFailure {
    pub error: McpError,
    pub retry: bool,
}

/// The starter every real connection uses: stdio children and HTTP clients.
pub(crate) struct Transports;

#[async_trait]
impl Starter for Transports {
    async fn start(
        &self,
        StartContext {
            def,
            cwd,
            project_root,
            lock_dir,
            pid_dir,
            secrets,
            stale,
        }: StartContext<'_>,
    ) -> Result<(Client, Option<Arc<StderrTail>>), StartFailure> {
        let name = def.name.as_str();
        let started = match &def.transport {
            Transport::Stdio {
                command,
                args,
                env,
                cwd: _,
            } => {
                let env = resolve(name, env, secrets).await.map_err(permanent)?;
                stdio::start(
                    stdio::Start {
                        server: name,
                        program: command,
                        args,
                        env: &env,
                        cwd,
                        pid_dir,
                    },
                    project_root,
                    stale,
                )
                .await
                .map(|(client, tail)| (client, Some(tail)))
            }
            Transport::Http {
                url,
                headers,
                oauth,
                insecure: _,
            } => {
                let headers = resolve(name, headers, secrets).await.map_err(permanent)?;
                remote::start_http(RemoteRequest {
                    server: name,
                    url,
                    headers,
                    oauth: oauth.as_ref(),
                    secrets,
                    project_root,
                    lock_dir,
                    stale,
                })
                .await
                .map(|client| (client, None))
            }
            Transport::Sse {
                url,
                headers,
                oauth,
                insecure: _,
            } => {
                let headers = resolve(name, headers, secrets).await.map_err(permanent)?;
                remote::start_sse(RemoteRequest {
                    server: name,
                    url,
                    headers,
                    oauth: oauth.as_ref(),
                    secrets,
                    project_root,
                    lock_dir,
                    stale,
                })
                .await
                .map(|client| (client, None))
            }
        };
        started.map_err(|error| match error {
            StartError::AuthRequired => StartFailure {
                error: McpError::needs_login(name),
                retry: false,
            },
            StartError::Failed(detail) => StartFailure {
                error: McpError::connect(name, detail),
                retry: true,
            },
            StartError::Permanent(detail) => StartFailure {
                error: McpError::connect(name, detail),
                retry: false,
            },
        })
    }
}

fn permanent(error: McpError) -> StartFailure {
    StartFailure {
        error,
        retry: false,
    }
}

/// The values a config entry names, with each secret reference read from the store.
///
/// A keychain read can block (and prompt), so it runs off the async threads.
pub(crate) async fn resolve(
    server: &str,
    sources: &BTreeMap<String, ValueSource>,
    secrets: &SecretsHandle,
) -> Result<Vec<(String, String)>, McpError> {
    let mut resolved = Vec::with_capacity(sources.len());
    for (key, source) in sources {
        let value = match source {
            ValueSource::Plain(value) => value.clone(),
            ValueSource::Secret(name) => {
                let store = secrets
                    .store()
                    .ok_or_else(|| McpError::no_secret_store(server, name))?;
                let lookup = name.clone();
                let found = tokio::task::spawn_blocking(move || store.get(&lookup))
                    .await
                    .map_err(|error| McpError::connect(server, error))?
                    .map_err(|error| McpError::connect(server, error))?;
                found
                    .ok_or_else(|| McpError::missing_secret(server, name))?
                    .expose_secret()
                    .to_owned()
            }
        };
        resolved.push((key.clone(), value));
    }
    Ok(resolved)
}

/// How a server stands, for listings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Status {
    /// Connected, with this many tools.
    Ready { tools: usize },
    /// The server wants a login.
    NeedsLogin,
    /// The project definition has not been approved.
    NeedsApproval,
    /// It could not be reached or started.
    Failed(String),
}

#[derive(Default)]
struct State {
    live: Option<Live>,
    tools: Option<Arc<Vec<Tool>>>,
    next_generation: u64,
    failure: Option<CachedFailure>,
}

/// A failed connection attempt, with whether remembering it can spare queued
/// callers the same retry cycle.
struct ConnectFailure {
    error: McpError,
    remember: bool,
}

/// A recent connection failure and when another attempt is worth making.
struct CachedFailure {
    error: McpError,
    until: Instant,
}

/// One configured server and its connection.
pub(crate) struct Server {
    entry: Entry,
    secrets: SecretsHandle,
    starter: Arc<dyn Starter>,
    project_root: Option<PathBuf>,
    lock_dir: Option<PathBuf>,
    pid_dir: Option<PathBuf>,
    delays: Vec<Duration>,
    failure_cache: Duration,
    state: AsyncMutex<State>,
    /// Serializes connection attempts without the state lock, so waiters share
    /// one attempt and a cancelled attempt releases the next caller.
    connecting: AsyncMutex<()>,
    /// Serializes tool listings. Calls do not take it, so a slow listing does
    /// not hold up tool calls.
    listing: AsyncMutex<()>,
    /// Bumped by shutdown to cancel attempts that started before it.
    shutdown: watch::Sender<u64>,
}

fn interpret_call_response(
    server: &str,
    tool: &str,
    response: CallToolResponse,
) -> Result<CallToolResult, McpError> {
    match response {
        CallToolResponse::Complete(result) => Ok(result),
        CallToolResponse::InputRequired(result) => Err(McpError::request(
            server,
            incomplete_input_message(tool, &result),
        )),
        CallToolResponse::Task(result) => Err(McpError::request(
            server,
            incomplete_task_message(tool, &result.task),
        )),
        _ => Err(McpError::request(
            server,
            format!(
                "calling tool `{tool}` returned a result type this client does not recognize; the call was not sent again"
            ),
        )),
    }
}

fn incomplete_input_message(tool: &str, result: &InputRequiredResult) -> String {
    let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
    for request in result
        .input_requests
        .iter()
        .flat_map(|requests| requests.values())
    {
        let kind = match request {
            InputRequest::CreateMessage(_) => "sampling",
            InputRequest::Elicitation(_) => "elicitation",
            InputRequest::ListRoots(_) => "roots",
            _ => "an unrecognized request",
        };
        *kinds.entry(kind).or_default() += 1;
    }
    let asks = if kinds.is_empty() {
        "with opaque request state".to_owned()
    } else {
        let listed = kinds
            .iter()
            .map(|(kind, count)| format!("{kind} ×{count}"))
            .collect::<Vec<_>>()
            .join(", ");
        format!("asking for {listed}")
    };
    format!(
        "the server requires more input before tool `{tool}` can complete ({asks}); Servo does not answer MCP tool input requests, so the call did not complete; retry with an operation that does not need this input"
    )
}

fn incomplete_task_message(tool: &str, task: &Task) -> String {
    let status = match task.status {
        TaskStatus::Working => "working",
        TaskStatus::InputRequired => "waiting for input",
        TaskStatus::Completed => "completed",
        TaskStatus::Failed => "failed",
        TaskStatus::Cancelled => "cancelled",
        _ => "in an unknown state",
    };
    format!(
        "the server returned an asynchronous task for tool `{tool}` (task `{}`, {status}); Servo does not poll MCP tasks, so the call produced no result here; the task may still be running, do not retry the call automatically, and check it through the server or an operation that returns a result synchronously",
        task.task_id
    )
}

impl Server {
    pub(crate) fn new(entry: Entry, secrets: SecretsHandle, starter: Arc<dyn Starter>) -> Self {
        Self {
            entry,
            secrets,
            starter,
            project_root: None,
            lock_dir: None,
            pid_dir: None,
            delays: RETRY_DELAYS.to_vec(),
            failure_cache: FAILURE_CACHE,
            state: AsyncMutex::new(State::default()),
            connecting: AsyncMutex::new(()),
            listing: AsyncMutex::new(()),
            shutdown: watch::channel(0).0,
        }
    }

    fn with_project_root(mut self, project_root: Option<PathBuf>) -> Self {
        self.project_root = project_root;
        self
    }

    fn with_lock_dir(mut self, lock_dir: Option<PathBuf>) -> Self {
        self.lock_dir = lock_dir;
        self
    }

    fn with_pid_dir(mut self, pid_dir: Option<PathBuf>) -> Self {
        self.pid_dir = pid_dir;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_delays(mut self, delays: Vec<Duration>) -> Self {
        self.delays = delays;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_failure_cache(mut self, failure_cache: Duration) -> Self {
        self.failure_cache = failure_cache;
        self
    }

    /// The configured entry and where it came from.
    pub(crate) fn entry(&self) -> &Entry {
        &self.entry
    }

    pub(crate) fn name(&self) -> &str {
        &self.entry.def.name
    }

    /// A live peer and its generation, connecting first when there is none.
    ///
    /// The state lock is only held while inspecting or installing the connection;
    /// one caller performs the attempt and the others wait to share its result.
    async fn ready(&self, cwd: &Path) -> Result<(Peer<RoleClient>, u64), McpError> {
        let mut shutdown = self.shutdown.subscribe();
        let epoch = *shutdown.borrow();
        let mut state = self.state.lock().await;
        if let Some(ready) = live_peer(&state) {
            return Ok(ready);
        }
        // A closed connection is dropped before the next is made, so a program
        // that died is not left running half-way.
        if state.live.take().is_some() {
            state.tools = None;
        }
        if let Some(error) = cached_failure(&state) {
            return Err(error);
        }
        drop(state);

        let _connecting = tokio::select! {
            connecting = self.connecting.lock() => connecting,
            _ = cancel_shutdown(&mut shutdown, epoch) => return Err(self.cancelled()),
        };
        if *shutdown.borrow() != epoch {
            return Err(self.cancelled());
        }
        let generation = {
            let mut state = self.state.lock().await;
            if let Some(ready) = live_peer(&state) {
                return Ok(ready);
            }
            if state.live.take().is_some() {
                state.tools = None;
            }
            if let Some(error) = cached_failure(&state) {
                return Err(error);
            }
            state.failure = None;
            state.next_generation = state.next_generation.wrapping_add(1).max(1);
            state.next_generation
        };

        let attempt = tokio::select! {
            result = tokio::time::timeout(CONNECT_BUDGET, self.connect(cwd)) => match result {
                Ok(result) => result,
                Err(_) => Err(ConnectFailure {
                    error: McpError::connect(
                        self.name(),
                        format!(
                            "the connection attempt took longer than {} seconds",
                            CONNECT_BUDGET.as_secs()
                        ),
                    ),
                    remember: true,
                }),
            },
            _ = cancel_shutdown(&mut shutdown, epoch) => return Err(self.cancelled()),
        };

        let mut state = self.state.lock().await;
        if *shutdown.borrow() != epoch {
            drop(state);
            if let Ok(mut live) = attempt {
                let _ = tokio::time::timeout(CLOSE_WAIT, live.client.close()).await;
            }
            return Err(self.cancelled());
        }
        match attempt {
            Ok(mut live) => {
                live.generation = generation;
                let peer = live.client.peer().clone();
                state.live = Some(live);
                state.failure = None;
                Ok((peer, generation))
            }
            Err(failure) => {
                if failure.remember && failure.error.kind() == Kind::Connect {
                    state.failure = Some(CachedFailure {
                        error: failure.error.clone(),
                        until: Instant::now() + self.failure_cache,
                    });
                }
                Err(failure.error)
            }
        }
    }

    fn cancelled(&self) -> McpError {
        McpError::connect(
            self.name(),
            "the connection attempt was cancelled by shutdown",
        )
    }

    async fn connect(&self, cwd: &Path) -> Result<Live, ConnectFailure> {
        if !self.entry.approved {
            return Err(ConnectFailure {
                error: McpError::needs_approval(self.name()),
                remember: false,
            });
        }
        let cwd = stdio_cwd(&self.entry, cwd).map_err(|error| ConnectFailure {
            error,
            remember: false,
        })?;
        let mut attempt = 0;
        loop {
            let stale = Arc::new(AtomicBool::new(false));
            match self
                .starter
                .start(StartContext {
                    def: &self.entry.def,
                    cwd: &cwd,
                    project_root: self.project_root.as_deref(),
                    lock_dir: self.lock_dir.as_deref(),
                    pid_dir: self.pid_dir.as_deref(),
                    secrets: &self.secrets,
                    stale: Arc::clone(&stale),
                })
                .await
            {
                Ok((client, stderr)) => {
                    return Ok(Live {
                        generation: 0,
                        client,
                        stale,
                        stderr,
                    });
                }
                Err(failure) if failure.retry && attempt < self.delays.len() => {
                    tracing::debug!(
                        target: "servo_mcp",
                        server = self.name(),
                        attempt,
                        "start failed, trying again: {}",
                        failure.error
                    );
                    tokio::time::sleep(self.delays[attempt]).await;
                    attempt += 1;
                }
                Err(failure) => {
                    return Err(ConnectFailure {
                        error: failure.error,
                        remember: failure.retry,
                    });
                }
            }
        }
    }

    /// The server's tools, fetched on first use and again after it says they changed.
    pub(crate) async fn tools(&self, cwd: &Path) -> Result<Arc<Vec<Tool>>, McpError> {
        let _listing = self.listing.lock().await;
        loop {
            let (peer, generation) = self.ready(cwd).await?;
            let mut state = self.state.lock().await;
            if state
                .live
                .as_ref()
                .is_none_or(|live| live.generation != generation)
            {
                continue;
            }
            if state
                .live
                .as_ref()
                .is_some_and(|live| live.stale.swap(false, Ordering::SeqCst))
            {
                state.tools = None;
            }
            if let Some(tools) = &state.tools {
                return Ok(Arc::clone(tools));
            }
            drop(state);
            match tokio::time::timeout(LIST_TIMEOUT, peer.list_all_tools()).await {
                Ok(Ok(tools)) => {
                    let tools = Arc::new(tools);
                    let mut state = self.state.lock().await;
                    if state
                        .live
                        .as_ref()
                        .is_some_and(|live| live.generation == generation)
                    {
                        state.tools = Some(Arc::clone(&tools));
                        return Ok(tools);
                    }
                }
                Ok(Err(error)) => {
                    let mut state = self.state.lock().await;
                    return Err(self.broken(&mut state, generation, error));
                }
                Err(_) => {
                    let mut state = self.state.lock().await;
                    let said = stderr_for(&state, generation);
                    drop_generation(&mut state, generation);
                    let detail = format!(
                        "listing its tools took too long ({} seconds); the connection was dropped; run the command again to reconnect",
                        LIST_TIMEOUT.as_secs()
                    );
                    return Err(self.request_error(detail, said));
                }
            }
        }
    }

    /// Call one tool. The connection's lock is not held while the call runs, so
    /// calls to one server overlap.
    pub(crate) async fn call(
        &self,
        cwd: &Path,
        tool: &str,
        arguments: serde_json::Map<String, serde_json::Value>,
    ) -> Result<CallToolResult, McpError> {
        let (peer, generation) = self.ready(cwd).await?;
        let params = CallToolRequestParams::new(tool.to_owned()).with_arguments(arguments);
        match tokio::time::timeout(CALL_TIMEOUT, peer.call_tool_once(params)).await {
            Ok(Ok(response)) => interpret_call_response(self.name(), tool, response),
            Ok(Err(error)) => {
                let mut state = self.state.lock().await;
                Err(self.broken(&mut state, generation, error))
            }
            Err(_) => {
                let mut state = self.state.lock().await;
                let said = stderr_for(&state, generation);
                drop_generation(&mut state, generation);
                let detail = format!(
                    "calling tool `{tool}` took longer than {} seconds; the connection was dropped; run the command again to reconnect",
                    CALL_TIMEOUT.as_secs()
                );
                Err(self.request_error(detail, said))
            }
        }
    }

    /// Note that a request failed at the connection rather than at the tool, and
    /// say so. A closed connection is dropped so the next request makes a new one;
    /// the failed request itself is not repeated, because a tool call may already
    /// have taken effect.
    fn broken(&self, state: &mut State, generation: u64, error: ServiceError) -> McpError {
        let matching = state
            .live
            .as_ref()
            .is_some_and(|live| live.generation == generation);
        let closed = match &error {
            ServiceError::TransportClosed | ServiceError::Timeout { .. } => true,
            ServiceError::McpError(data) => is_stream_closed(data),
            _ => false,
        } || (matching
            && state.live.as_ref().is_some_and(|live| {
                live.client.is_closed() || live.client.peer().is_transport_closed()
            }));
        if closed {
            // What the program wrote on its way out is usually why it went.
            let said = stderr_for(state, generation);
            drop_generation(state, generation);
            let detail =
                "the connection closed during the request; run the command again to reconnect";
            return self.request_error(detail.to_owned(), said);
        }
        match error {
            ServiceError::McpError(data) => McpError::request(self.name(), data.message),
            other => McpError::request(self.name(), other),
        }
    }

    fn request_error(&self, detail: String, said: Option<String>) -> McpError {
        McpError::request(
            self.name(),
            match said {
                Some(said) => format!("{detail}. The server wrote:\n{said}"),
                None => detail,
            },
        )
    }

    /// Connect if needed and report how the server stands.
    pub(crate) async fn status(&self, cwd: &Path) -> Status {
        if !self.entry.approved {
            return Status::NeedsApproval;
        }
        match self.tools(cwd).await {
            Ok(tools) => Status::Ready { tools: tools.len() },
            Err(error) if error.kind() == crate::error::Kind::NeedsLogin => Status::NeedsLogin,
            Err(error) => Status::Failed(error.problem().to_owned()),
        }
    }

    /// Close the connection, stopping a stdio server's whole process group.
    pub(crate) async fn shutdown(&self) {
        let live = {
            let Ok(mut state) =
                tokio::time::timeout(Duration::from_secs(1), self.state.lock()).await
            else {
                return;
            };
            self.shutdown
                .send_modify(|epoch| *epoch = epoch.wrapping_add(1));
            state.tools = None;
            state.live.take()
        };
        if let Some(mut live) = live {
            // `close` waits for the whole sequence, including the signals to the
            // group; a shorter wait would return at the moment they are due and leave
            // a grandchild running if the process exits right after.
            let _ = tokio::time::timeout(CLOSE_WAIT, live.client.close()).await;
        }
    }
}

/// Whether an MCP error is rmcp's signal that a response stream ended before
/// its final response. The marker's random token is not part of the contract;
/// the exact message and a numeric marker are what is observable.
fn is_stream_closed(data: &ErrorData) -> bool {
    data.code == ErrorCode::INTERNAL_ERROR
        && data.message == STREAM_CLOSED
        && data
            .data
            .as_ref()
            .and_then(|data| data.get("io.modelcontextprotocol/transportClosed"))
            .is_some_and(serde_json::Value::is_u64)
}

/// The stderr a matching live connection has collected, if any.
fn stderr_for(state: &State, generation: u64) -> Option<String> {
    state
        .live
        .as_ref()
        .filter(|live| live.generation == generation)
        .and_then(|live| live.stderr.as_ref())
        .map(|tail| tail.text())
        .filter(|text| !text.is_empty())
}

/// Drop a connection only when it is still the one the failed request used.
fn drop_generation(state: &mut State, generation: u64) {
    if state
        .live
        .as_ref()
        .is_some_and(|live| live.generation == generation)
    {
        state.live = None;
        state.tools = None;
    }
}

/// A usable peer and its generation.
fn live_peer(state: &State) -> Option<(Peer<RoleClient>, u64)> {
    // `is_closed` stays false after the transport ends (the server exited while
    // idle), so the transport is asked as well.
    let live = state.live.as_ref()?;
    if live.client.is_closed() || live.client.peer().is_transport_closed() {
        return None;
    }
    Some((live.client.peer().clone(), live.generation))
}

fn cached_failure(state: &State) -> Option<McpError> {
    let failure = state.failure.as_ref()?;
    (Instant::now() < failure.until).then(|| failure.error.clone())
}

async fn cancel_shutdown(shutdown: &mut watch::Receiver<u64>, epoch: u64) {
    let _ = shutdown.wait_for(|value| *value != epoch).await;
}

fn stdio_cwd(entry: &Entry, cwd: &Path) -> Result<PathBuf, McpError> {
    let Transport::Stdio {
        cwd: configured, ..
    } = &entry.def.transport
    else {
        return Ok(cwd.to_path_buf());
    };
    if let Some(configured) = configured {
        return Ok(if configured.is_absolute() {
            configured.clone()
        } else {
            cwd.join(configured)
        });
    }
    if entry.scope == ConfigScope::User {
        return entry.default_cwd.clone().ok_or_else(|| {
            McpError::config(
                "a user-scope stdio MCP server has no neutral working directory",
                "set SERVO_HOME or HOME",
            )
        });
    }
    Ok(cwd.to_path_buf())
}

/// Every server in effect for a session.
pub(crate) struct Connections {
    servers: BTreeMap<String, Arc<Server>>,
    pid_dir: Option<PathBuf>,
    cwd: OnceLock<PathBuf>,
    /// Where `cwd` falls back to when no session started it.
    fallback: Mutex<Option<PathBuf>>,
}

impl Connections {
    pub(crate) fn new(
        resolved: Resolved,
        secrets: &SecretsHandle,
        starter: Arc<dyn Starter>,
    ) -> Self {
        let project_root = resolved.project_root;
        let lock_dir = resolved.lock_dir;
        let pid_dir = resolved.pid_dir;
        let servers = resolved
            .servers
            .into_iter()
            .map(|(name, entry)| {
                let server = Server::new(entry, secrets.clone(), Arc::clone(&starter))
                    .with_project_root(project_root.clone())
                    .with_lock_dir(lock_dir.clone())
                    .with_pid_dir(pid_dir.clone());
                (name, Arc::new(server))
            })
            .collect();
        Self {
            servers,
            pid_dir,
            cwd: OnceLock::new(),
            fallback: Mutex::new(None),
        }
    }

    /// Reap stdio server groups left behind by a `servo` process that was killed.
    pub(crate) async fn reap_stale_pids(&self) {
        let Some(dir) = self.pid_dir.clone() else {
            return;
        };
        match tokio::task::spawn_blocking(move || pids::reap_stale(&dir)).await {
            Ok(0) => {}
            Ok(count) => tracing::info!(
                target: "servo_mcp",
                count,
                "reaped stale MCP server process groups"
            ),
            Err(error) => {
                tracing::warn!(target: "servo_mcp", "could not reap stale MCP servers: {error}")
            }
        }
    }

    pub(crate) fn get(&self, name: &str) -> Option<Arc<Server>> {
        self.servers.get(name).cloned()
    }

    /// Every server, by name.
    pub(crate) fn servers(&self) -> impl Iterator<Item = &Arc<Server>> {
        self.servers.values()
    }

    /// Record the directory the session runs in, where stdio servers start.
    pub(crate) fn set_cwd(&self, cwd: &Path) {
        let _ = self.cwd.set(cwd.to_path_buf());
    }

    /// The session's directory, or the caller's when no session announced one.
    pub(crate) fn cwd_or(&self, caller: &Path) -> PathBuf {
        if let Some(cwd) = self.cwd.get() {
            return cwd.clone();
        }
        let mut fallback = self.fallback.lock().unwrap_or_else(PoisonError::into_inner);
        fallback.get_or_insert_with(|| caller.to_path_buf()).clone()
    }

    /// Start every server in the background, so the first command finds it up.
    pub(crate) fn warm(&self, cwd: &Path) {
        for server in self
            .servers
            .values()
            .filter(|server| server.entry().approved)
        {
            let server = Arc::clone(server);
            let cwd = cwd.to_path_buf();
            tokio::spawn(async move {
                let _ = server.status(&cwd).await;
            });
        }
    }

    /// Close every connection at once, within a fixed budget; what is still open
    /// after that is killed when it is dropped.
    pub(crate) async fn shutdown(&self) {
        let closing =
            futures::future::join_all(self.servers.values().map(|server| server.shutdown()));
        let _ = tokio::time::timeout(SHUTDOWN_BUDGET, closing).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::Kind;
    use crate::testing::store::MemoryStore;
    use crate::testing::{Fake, Step, entry, entry_with_env, eventually, resolved, shadowed};
    use rmcp::model::{ContentBlock, CreateTaskResult};
    use serde_json::{Value, json};
    use servo_agent_sdk::ConfigScope;
    use tokio::time::Instant;

    const CWD: &str = "/work";
    const USER_FILE: &str = "/home/me/.servo/config.json";

    fn cwd() -> &'static Path {
        Path::new(CWD)
    }

    /// A server over `fake`, with retry delays too short to wait for.
    fn server(fake: &Arc<Fake>) -> Server {
        Server::new(
            entry("fixture", ConfigScope::User, USER_FILE),
            SecretsHandle::new(),
            fake.clone(),
        )
        .with_delays(vec![Duration::from_millis(1); 3])
        .with_failure_cache(Duration::ZERO)
    }

    fn arguments(value: Value) -> serde_json::Map<String, Value> {
        value.as_object().cloned().expect("an object")
    }

    fn text_of(result: &CallToolResult) -> String {
        result
            .content
            .iter()
            .filter_map(|block| match block {
                ContentBlock::Text(text) => Some(text.text.as_str()),
                _ => None,
            })
            .collect()
    }

    fn handle_with(store: MemoryStore) -> SecretsHandle {
        let handle = SecretsHandle::new();
        handle.provide(Some(Arc::new(store)));
        handle
    }

    fn sources(pairs: &[(&str, ValueSource)]) -> BTreeMap<String, ValueSource> {
        pairs
            .iter()
            .map(|(key, source)| ((*key).to_owned(), source.clone()))
            .collect()
    }

    #[tokio::test]
    async fn a_server_connects_on_first_use_and_lists_its_tools() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);
        assert_eq!(fake.attempts(), 0, "nothing connects before it is asked to");

        let tools = server.tools(cwd()).await.expect("lists its tools");

        assert_eq!(fake.attempts(), 1);
        let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_ref()).collect();
        for expected in ["echo", "add", "fail", "slow", "grow"] {
            assert!(names.contains(&expected), "{expected} is listed: {names:?}");
        }
    }

    #[tokio::test]
    async fn the_tool_list_is_fetched_once_per_connection() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);

        let first = server.tools(cwd()).await.expect("lists");
        let second = server.tools(cwd()).await.expect("lists again");

        assert!(
            Arc::ptr_eq(&first, &second),
            "the second listing is the cached one"
        );
        assert_eq!(fake.attempts(), 1, "and it did not connect again");
    }

    #[tokio::test]
    async fn the_tool_list_is_fetched_again_after_the_server_says_it_changed() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);
        let before = server.tools(cwd()).await.expect("lists");
        assert!(!before.iter().any(|tool| tool.name == "grown"));

        server
            .call(cwd(), "grow", serde_json::Map::new())
            .await
            .expect("grows");

        // The notification is handled on the client's own task, a moment after the reply.
        eventually("the refreshed list shows the new tool", || async {
            let tools = server.tools(cwd()).await.expect("lists");
            tools.iter().any(|tool| tool.name == "grown")
        })
        .await;
        let after = server.tools(cwd()).await.expect("lists");
        let again = server.tools(cwd()).await.expect("lists");
        assert!(
            Arc::ptr_eq(&after, &again),
            "the refreshed list is cached in turn"
        );
        assert_eq!(fake.attempts(), 1, "a refresh is not a reconnection");
    }

    #[tokio::test]
    async fn a_server_with_a_hundred_tools_lists_them_all_and_calls_one() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);
        let before = server.tools(cwd()).await.expect("lists");
        assert!(!before.iter().any(|tool| tool.name.starts_with("bulk-")));

        server
            .call(cwd(), "many", serde_json::Map::new())
            .await
            .expect("adds the bulk tools");
        eventually("all hundred tools are listed", || async {
            let listed = server.tools(cwd()).await.expect("lists");
            (0..100).all(|index| {
                listed
                    .iter()
                    .any(|tool| tool.name == format!("bulk-{index:03}"))
            })
        })
        .await;

        let tools = server.tools(cwd()).await.expect("lists");
        assert_eq!(
            tools
                .iter()
                .filter(|tool| tool.name.starts_with("bulk-"))
                .count(),
            100
        );
        let result = server
            .call(cwd(), "bulk-099", serde_json::Map::new())
            .await
            .expect("calls one of the later tools");
        assert_eq!(text_of(&result), "bulk-099");
        assert_eq!(fake.attempts(), 1, "listing and calling use one connection");
    }

    #[tokio::test]
    async fn a_call_returns_what_the_tool_returned() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);

        let result = server
            .call(cwd(), "echo", arguments(json!({ "text": "hello" })))
            .await
            .expect("calls");

        assert_eq!(text_of(&result), "hello");
        assert_ne!(result.is_error, Some(true));
    }

    #[tokio::test]
    async fn a_tool_level_error_is_a_result_and_not_a_failure() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);

        let result = server
            .call(cwd(), "fail", serde_json::Map::new())
            .await
            .expect("the call itself succeeds");

        assert_eq!(result.is_error, Some(true));
        assert_eq!(text_of(&result), "the fixture failed on purpose");
    }

    #[tokio::test]
    async fn a_json_rpc_error_names_the_server_and_leaves_the_connection_usable() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);

        let error = server
            .call(cwd(), "echo", serde_json::Map::new())
            .await
            .expect_err("the server refuses a call without its argument");

        assert_eq!(error.kind(), Kind::Request);
        assert!(
            error.problem().starts_with("mcp server `fixture`: "),
            "{}",
            error.problem()
        );
        assert!(
            error.problem().contains("`text` is required"),
            "{}",
            error.problem()
        );
        let result = server
            .call(cwd(), "echo", arguments(json!({ "text": "still here" })))
            .await
            .expect("the same connection answers the next call");
        assert_eq!(text_of(&result), "still here");
        assert_eq!(
            fake.attempts(),
            1,
            "an error from the server is not a reason to reconnect"
        );
    }

    #[tokio::test]
    async fn an_input_required_response_is_an_actionable_failure_and_keeps_the_connection() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);

        let error = server
            .call(cwd(), "ask", serde_json::Map::new())
            .await
            .expect_err("the call did not complete");

        assert_eq!(error.kind(), Kind::Request);
        assert!(
            error.problem().contains("requires more input"),
            "{}",
            error.problem()
        );
        assert!(error.problem().contains("roots ×1"), "{}", error.problem());
        assert!(
            !error.problem().contains("unexpected response"),
            "{}",
            error.problem()
        );
        let result = server
            .call(cwd(), "echo", arguments(json!({ "text": "still here" })))
            .await
            .expect("the same connection answers the next call");
        assert_eq!(text_of(&result), "still here");
        assert_eq!(fake.attempts(), 1, "the incomplete call is not replayed");
    }

    #[test]
    fn a_task_response_is_an_actionable_failure() {
        let task =
            Task::new("async-7", TaskStatus::Working, "now", "now").with_poll_interval_ms(1000);
        let response = CallToolResponse::Task(CreateTaskResult::new(task));
        let error = interpret_call_response("fixture", "task", response)
            .expect_err("the call produced no result");

        assert_eq!(error.kind(), Kind::Request);
        assert!(
            error.problem().contains("asynchronous task"),
            "{}",
            error.problem()
        );
        assert!(error.problem().contains("async-7"), "{}", error.problem());
        assert!(error.problem().contains("working"), "{}", error.problem());
        assert!(
            !error.problem().contains("unexpected response"),
            "{}",
            error.problem()
        );
    }

    #[tokio::test]
    async fn calling_a_tool_the_server_does_not_have_is_a_request_failure() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);

        let error = server
            .call(cwd(), "nope", serde_json::Map::new())
            .await
            .expect_err("unknown");

        assert_eq!(error.kind(), Kind::Request);
        assert!(
            error.problem().contains("unknown tool `nope`"),
            "{}",
            error.problem()
        );
    }

    #[tokio::test]
    async fn status_reports_a_ready_server_with_its_tool_count() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);
        let count = server.tools(cwd()).await.expect("lists").len();

        assert_eq!(server.status(cwd()).await, Status::Ready { tools: count });
    }

    #[tokio::test]
    async fn status_reports_a_server_that_cannot_start_as_failed_with_the_reason() {
        let fake = Arc::new(Fake::scripted([Step::Refuse { retry: false }]));
        let server = server(&fake);

        assert_eq!(
            server.status(cwd()).await,
            Status::Failed(
                "mcp server `fixture` could not be reached: the fixture refused to start"
                    .to_owned()
            )
        );
    }

    #[tokio::test]
    async fn status_reports_a_server_that_wants_a_login_as_needing_one() {
        let fake = Arc::new(Fake::scripted([Step::NeedsLogin]));
        let server = server(&fake);

        assert_eq!(server.status(cwd()).await, Status::NeedsLogin);
    }

    #[tokio::test]
    async fn an_unapproved_project_server_never_starts_and_reports_how_to_approve_it() {
        let fake = Arc::new(Fake::serving());
        let mut entry = entry("fixture", ConfigScope::Project, "/repo/.servo.json");
        entry.approved = false;
        let server = Server::new(entry, SecretsHandle::new(), fake.clone());
        let unapproved = McpError::needs_approval("fixture");

        for result in [
            server.tools(cwd()).await.map(|_| ()),
            server
                .call(cwd(), "echo", arguments(json!({})))
                .await
                .map(|_| ()),
        ] {
            let error = result.expect_err("refused");
            assert_eq!(error.kind(), Kind::NeedsApproval);
            assert_eq!(error.problem(), unapproved.problem());
            assert!(error.hint().contains("servo mcp approve fixture"));
        }
        assert_eq!(server.status(cwd()).await, Status::NeedsApproval);
        assert_eq!(
            fake.attempts(),
            0,
            "an unapproved definition is never started"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_start_is_retried_after_half_a_second_a_second_and_two_seconds() {
        let fake = Arc::new(Fake::scripted([Step::Refuse { retry: true }; 3]));
        let server = Server::new(
            entry("fixture", ConfigScope::User, USER_FILE),
            SecretsHandle::new(),
            fake.clone(),
        );

        server.tools(cwd()).await.expect("the fourth start serves");

        let starts = fake.started_at();
        assert_eq!(starts.len(), 4);
        let waited: Vec<Duration> = starts.windows(2).map(|pair| pair[1] - pair[0]).collect();
        assert_eq!(
            waited,
            [
                Duration::from_millis(500),
                Duration::from_secs(1),
                Duration::from_secs(2)
            ]
        );
    }

    #[tokio::test]
    async fn a_retry_that_succeeds_after_failures_gives_a_working_connection() {
        let fake = Arc::new(Fake::scripted([Step::Refuse { retry: true }; 2]));
        let server = server(&fake);

        let result = server
            .call(cwd(), "echo", arguments(json!({ "text": "up" })))
            .await
            .expect("the third start serves");

        assert_eq!(text_of(&result), "up");
        assert_eq!(fake.attempts(), 3);
    }

    #[tokio::test]
    async fn retrying_stops_when_the_delays_run_out() {
        let fake = Arc::new(Fake::scripted([Step::Refuse { retry: true }; 10]));
        let server = server(&fake);

        let error = server.tools(cwd()).await.expect_err("never comes up");

        assert_eq!(fake.attempts(), 4, "one start and three retries");
        assert_eq!(error.kind(), Kind::Connect);
    }

    #[tokio::test(start_paused = true)]
    async fn concurrent_callers_share_one_attempt_and_a_cached_failure() {
        let fake = Arc::new(Fake::scripted([Step::Refuse { retry: true }; 4]));
        let server = server(&fake).with_failure_cache(FAILURE_CACHE);

        let (first, second, third) = tokio::join!(
            server.tools(cwd()),
            server.tools(cwd()),
            server.tools(cwd())
        );
        for result in [first, second, third] {
            let error = result.expect_err("the server is blackholed");
            assert_eq!(error.kind(), Kind::Connect);
        }
        assert_eq!(
            fake.attempts(),
            4,
            "the three callers shared one retry cycle"
        );

        let cached = server
            .tools(cwd())
            .await
            .expect_err("a failure is remembered briefly");
        assert_eq!(cached.kind(), Kind::Connect);
        assert_eq!(fake.attempts(), 4, "the cached failure was not retried");

        tokio::time::advance(FAILURE_CACHE).await;
        let tools = server
            .tools(cwd())
            .await
            .expect("the cache expires and the next attempt starts a server");
        assert!(!tools.is_empty());
        assert_eq!(fake.attempts(), 5);
    }

    #[tokio::test(start_paused = true)]
    async fn a_cancelled_connection_attempt_releases_the_next_caller() {
        let fake = Arc::new(Fake::scripted([Step::Hang, Step::Serve]));
        let server = Arc::new(server(&fake));
        let first = tokio::spawn({
            let server = Arc::clone(&server);
            async move { server.tools(cwd()).await }
        });
        eventually("the hanging attempt has begun", || async {
            fake.attempts() == 1
        })
        .await;

        first.abort();
        let _ = first.await;
        let tools = server
            .tools(cwd())
            .await
            .expect("the next caller takes over after cancellation");

        assert!(!tools.is_empty());
        assert_eq!(fake.attempts(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_attempt_is_bounded() {
        let fake = Arc::new(Fake::scripted([Step::Hang]));
        let server = server(&fake);
        let started = Instant::now();

        let error = server
            .tools(cwd())
            .await
            .expect_err("a hanging start eventually fails");

        assert_eq!(error.kind(), Kind::Connect);
        assert!(
            error.problem().contains("took longer than 75 seconds"),
            "{}",
            error.problem()
        );
        assert!(
            started.elapsed() >= CONNECT_BUDGET,
            "{:?}",
            started.elapsed()
        );
        assert!(started.elapsed() < CONNECT_BUDGET + Duration::from_secs(1));
        assert_eq!(fake.attempts(), 1);
    }

    #[tokio::test(start_paused = true)]
    async fn shutdown_cancels_an_attempt_in_progress_without_waiting_for_the_lock() {
        let fake = Arc::new(Fake::scripted([Step::Hang, Step::Serve]));
        let server = Arc::new(server(&fake));
        let connecting = tokio::spawn({
            let server = Arc::clone(&server);
            async move { server.tools(cwd()).await }
        });
        eventually("the hanging attempt has begun", || async {
            fake.attempts() == 1
        })
        .await;
        let started = Instant::now();

        server.shutdown().await;
        let error = connecting
            .await
            .expect("the attempting task did not panic")
            .expect_err("shutdown cancels the attempt");

        assert_eq!(error.kind(), Kind::Connect);
        assert!(
            started.elapsed() < Duration::from_millis(100),
            "shutdown waited {:?} for an attempt that it cancels",
            started.elapsed()
        );
        assert_eq!(fake.attempts(), 1, "the cancelled attempt never came back");
        let tools = server
            .tools(cwd())
            .await
            .expect("a request after shutdown connects afresh");
        assert!(!tools.is_empty());
        assert_eq!(fake.attempts(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn shutdown_ends_a_call_that_is_in_flight_without_waiting_for_its_timeout() {
        let fake = Arc::new(Fake::serving());
        let server = Arc::new(server(&fake));
        server.tools(cwd()).await.expect("connects");
        let calling = tokio::spawn({
            let server = Arc::clone(&server);
            async move {
                server
                    .call(cwd(), "slow", arguments(json!({ "ms": 300_000 })))
                    .await
            }
        });
        tokio::task::yield_now().await;
        let started = Instant::now();

        server.shutdown().await;
        let error = calling
            .await
            .expect("the calling task did not panic")
            .expect_err("shutdown closes the connection");
        assert_eq!(error.kind(), Kind::Request);
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "{:?}",
            started.elapsed()
        );
        assert_eq!(fake.attempts(), 1);
    }

    #[tokio::test]
    async fn a_failure_retrying_cannot_change_is_not_retried() {
        let fake = Arc::new(Fake::scripted([Step::Refuse { retry: false }; 10]));
        let server = server(&fake);

        let error = server.tools(cwd()).await.expect_err("is refused");

        assert_eq!(fake.attempts(), 1);
        assert_eq!(error.kind(), Kind::Connect);
    }

    #[tokio::test]
    async fn a_server_that_wants_a_login_is_not_retried() {
        let fake = Arc::new(Fake::scripted([Step::NeedsLogin; 10]));
        let server = server(&fake);

        let error = server.tools(cwd()).await.expect_err("needs a login");

        assert_eq!(fake.attempts(), 1);
        assert_eq!(error.kind(), Kind::NeedsLogin);
    }

    #[tokio::test]
    async fn with_no_delays_a_failed_start_is_reported_at_once() {
        let fake = Arc::new(Fake::scripted([Step::Refuse { retry: true }; 10]));
        let server = server(&fake).with_delays(Vec::new());

        server.tools(cwd()).await.expect_err("is refused");

        assert_eq!(fake.attempts(), 1);
    }

    #[tokio::test]
    async fn a_server_that_recovers_is_picked_up_by_the_next_request() {
        let fake = Arc::new(Fake::scripted([Step::Refuse { retry: true }; 4]));
        let server = server(&fake);
        server
            .tools(cwd())
            .await
            .expect_err("the first cycle fails");
        assert_eq!(fake.attempts(), 4);

        let tools = server
            .tools(cwd())
            .await
            .expect("the next cycle starts afresh and serves");

        assert!(!tools.is_empty());
        assert_eq!(fake.attempts(), 5);
    }

    #[tokio::test]
    async fn a_call_on_a_connection_that_closed_fails_once_and_the_next_call_reconnects() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);
        server.tools(cwd()).await.expect("connects");
        fake.hang_up();

        let error = server
            .call(cwd(), "echo", arguments(json!({ "text": "lost" })))
            .await
            .expect_err("the connection is gone");

        assert_eq!(error.kind(), Kind::Request);
        assert!(
            error
                .problem()
                .contains("the connection closed during the request"),
            "{}",
            error.problem()
        );
        assert_eq!(
            fake.attempts(),
            1,
            "the failed call was not repeated on a new connection"
        );
        let result = server
            .call(cwd(), "echo", arguments(json!({ "text": "back" })))
            .await
            .expect("the next call reconnects");
        assert_eq!(text_of(&result), "back");
        assert_eq!(fake.attempts(), 2);
    }

    // The server drains the call it will never answer for two seconds before it hangs
    // up, which a paused clock skips.
    #[tokio::test(start_paused = true)]
    async fn a_server_that_goes_away_mid_call_is_not_asked_the_same_call_again() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);

        let error = server
            .call(cwd(), "die", serde_json::Map::new())
            .await
            .expect_err("the server never answers");

        assert!(
            error
                .problem()
                .contains("run the command again to reconnect"),
            "{}",
            error.problem()
        );
        assert_eq!(fake.dies(), 1);
        assert_eq!(fake.attempts(), 1);
        let result = server
            .call(cwd(), "echo", arguments(json!({ "text": "next" })))
            .await
            .expect("reconnects");
        assert_eq!(text_of(&result), "next");
        assert_eq!(fake.dies(), 1, "the call that died was not repeated");
        assert_eq!(fake.attempts(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn concurrent_in_flight_failures_do_not_replay_and_the_next_call_reconnects() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);
        server.tools(cwd()).await.expect("connects");

        let (slow, dying) = tokio::join!(
            server.call(cwd(), "slow", arguments(json!({ "ms": 300_000 }))),
            async {
                tokio::task::yield_now().await;
                server.call(cwd(), "die", serde_json::Map::new()).await
            },
        );

        for (result, name) in [(slow, "slow"), (dying, "die")] {
            let error = result.expect_err("the connection goes away");
            assert!(
                error
                    .problem()
                    .contains("run the command again to reconnect"),
                "the {name} call was not replayed: {}",
                error.problem()
            );
        }
        assert_eq!(fake.dies(), 1);
        assert_eq!(
            fake.attempts(),
            1,
            "neither failed call started a connection"
        );
        let result = server
            .call(cwd(), "echo", arguments(json!({ "text": "next" })))
            .await
            .expect("reconnects");
        assert_eq!(text_of(&result), "next");
        assert_eq!(fake.dies(), 1);
        assert_eq!(fake.attempts(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_call_that_takes_longer_than_two_minutes_drops_its_connection_and_is_not_replayed() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);
        server.tools(cwd()).await.expect("connects");
        let started = Instant::now();

        let error = server
            .call(cwd(), "slow", arguments(json!({ "ms": 300_000 })))
            .await
            .expect_err("the call times out");

        assert_eq!(error.kind(), Kind::Request);
        assert!(
            error.problem().contains(
                "calling tool `slow` took longer than 120 seconds; the connection was dropped; run the command again to reconnect"
            ),
            "{}",
            error.problem()
        );
        assert!(started.elapsed() >= CALL_TIMEOUT, "{:?}", started.elapsed());
        assert_eq!(fake.attempts(), 1, "the call was not repeated");
        let result = server
            .call(cwd(), "echo", arguments(json!({ "text": "next" })))
            .await
            .expect("reconnects");
        assert_eq!(text_of(&result), "next");
        assert_eq!(fake.attempts(), 2);
    }

    #[tokio::test]
    async fn a_listing_after_the_connection_closed_reconnects_instead_of_serving_a_dead_list() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);
        server.tools(cwd()).await.expect("connects");
        fake.hang_up();
        eventually("the server side has ended", || async { fake.open() == 0 }).await;
        // The client's own task notices the end of the stream a moment after the server's.
        tokio::time::sleep(Duration::from_millis(50)).await;

        server.tools(cwd()).await.expect("lists");

        assert_eq!(
            fake.attempts(),
            2,
            "a closed connection is dropped and made again"
        );
    }

    #[tokio::test]
    async fn a_stale_failure_does_not_tear_down_a_fresh_connection() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);
        server
            .call(cwd(), "echo", arguments(json!({ "text": "first" })))
            .await
            .expect("connects");
        let mut state = server.state.lock().await;
        let stale_generation = state.live.as_ref().expect("live").generation;
        assert_eq!(stale_generation, 1);
        let live = state.live.take().expect("live");
        drop(live);
        state.next_generation = 1;
        state.live = Some(Live {
            generation: 2,
            client: {
                let (client, _) = fake
                    .serve("fixture", Arc::new(AtomicBool::new(false)))
                    .await
                    .expect("serves");
                client
            },
            stale: Arc::new(AtomicBool::new(false)),
            stderr: None,
        });
        state.tools = Some(Arc::new(Vec::new()));
        let error = server.broken(&mut state, stale_generation, ServiceError::TransportClosed);
        assert!(
            error
                .problem()
                .contains("the connection closed during the request")
        );
        assert_eq!(state.live.as_ref().map(|live| live.generation), Some(2));
        assert!(state.tools.is_some());
        let error = server.broken(
            &mut state,
            stale_generation,
            ServiceError::McpError(ErrorData::internal_error("a stale request failed", None)),
        );
        assert!(error.problem().contains("a stale request failed"));
        assert_eq!(state.live.as_ref().map(|live| live.generation), Some(2));
        let error = server.broken(
            &mut state,
            2,
            ServiceError::McpError(ErrorData::internal_error("an ordinary server error", None)),
        );
        assert!(error.problem().contains("an ordinary server error"));
        assert_eq!(state.live.as_ref().map(|live| live.generation), Some(2));
        assert!(state.tools.is_some());
        let error = server.broken(
            &mut state,
            2,
            ServiceError::McpError(ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                STREAM_CLOSED,
                Some(json!({ "io.modelcontextprotocol/transportClosed": 7_u64 })),
            )),
        );
        assert!(
            error
                .problem()
                .contains("the connection closed during the request")
        );
        assert!(state.live.is_none());
        assert!(state.tools.is_none());
    }

    #[test]
    fn only_the_exact_closed_stream_signal_is_recognized() {
        let closed = ErrorData::new(
            ErrorCode::INTERNAL_ERROR,
            STREAM_CLOSED,
            Some(json!({ "io.modelcontextprotocol/transportClosed": 7_u64 })),
        );
        assert!(is_stream_closed(&closed));
        for data in [
            ErrorData::internal_error(STREAM_CLOSED, None),
            ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                STREAM_CLOSED,
                Some(json!({ "io.modelcontextprotocol/transportClosed": true })),
            ),
            ErrorData::new(
                ErrorCode::INTERNAL_ERROR,
                "another error",
                Some(json!({ "io.modelcontextprotocol/transportClosed": 7_u64 })),
            ),
            ErrorData::new(
                ErrorCode::INVALID_PARAMS,
                STREAM_CLOSED,
                Some(json!({ "io.modelcontextprotocol/transportClosed": 7_u64 })),
            ),
        ] {
            assert!(!is_stream_closed(&data), "{data:?}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn calls_to_one_server_overlap() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);
        server.tools(cwd()).await.expect("connects");
        let started = Instant::now();

        let (first, second) = tokio::join!(
            server.call(cwd(), "slow", arguments(json!({ "ms": 1000 }))),
            server.call(cwd(), "slow", arguments(json!({ "ms": 1000 }))),
        );

        first.expect("the first finishes");
        second.expect("the second finishes");
        assert!(
            started.elapsed() < Duration::from_millis(1500),
            "two one-second calls took {:?}, so they ran one after the other",
            started.elapsed()
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_listing_is_not_held_up_by_a_call_in_flight() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);
        server.tools(cwd()).await.expect("connects");
        let started = Instant::now();

        let (call_done, listing_done) = tokio::join!(
            async {
                server
                    .call(cwd(), "slow", arguments(json!({ "ms": 1000 })))
                    .await
                    .expect("finishes");
                started.elapsed()
            },
            async {
                server.tools(cwd()).await.expect("lists");
                started.elapsed()
            },
        );

        assert!(call_done >= Duration::from_secs(1));
        assert!(
            listing_done < Duration::from_millis(500),
            "the listing waited {listing_done:?}"
        );
    }

    #[tokio::test]
    async fn shutting_down_closes_the_connection_and_the_next_call_makes_a_new_one() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);
        server.tools(cwd()).await.expect("connects");
        assert_eq!(fake.open(), 1);

        server.shutdown().await;

        eventually("the server side saw the close", || async {
            fake.open() == 0
        })
        .await;
        let result = server
            .call(cwd(), "echo", arguments(json!({ "text": "again" })))
            .await
            .expect("reconnects");
        assert_eq!(text_of(&result), "again");
        assert_eq!(fake.attempts(), 2);
    }

    #[tokio::test]
    async fn shutting_down_a_server_that_never_connected_does_nothing() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);

        server.shutdown().await;

        assert_eq!(fake.attempts(), 0);
        server
            .tools(cwd())
            .await
            .expect("it can still connect afterwards");
    }

    #[tokio::test(start_paused = true)]
    async fn shutting_down_does_not_wait_out_a_connection_attempt_in_progress() {
        let fake = Arc::new(Fake::scripted([Step::Hang]));
        let server = Arc::new(server(&fake));
        let connecting = tokio::spawn({
            let server = Arc::clone(&server);
            async move { server.tools(cwd()).await }
        });
        eventually("the attempt has begun", || async { fake.attempts() == 1 }).await;
        let started = Instant::now();

        server.shutdown().await;

        assert!(
            started.elapsed() <= Duration::from_secs(2),
            "shutdown waited {:?} for a start that never ends",
            started.elapsed()
        );
        connecting.abort();
    }

    #[tokio::test]
    async fn the_handle_given_at_registration_resolves_secrets_when_it_is_filled_later() {
        let fake = Arc::new(Fake::serving());
        let handle = SecretsHandle::new();
        let entry = entry_with_env(
            "fixture",
            ConfigScope::User,
            USER_FILE,
            sources(&[("TOKEN", ValueSource::Secret("fixture-token".into()))]),
        );
        let server = Server::new(entry, handle.clone(), fake.clone());
        handle.provide(Some(Arc::new(
            MemoryStore::new().with("fixture-token", "s3cret"),
        )));

        server.tools(cwd()).await.expect("connects");

        assert_eq!(
            fake.resolved_envs(),
            vec![vec![("TOKEN".to_owned(), "s3cret".to_owned())]]
        );
    }

    #[tokio::test]
    async fn plain_values_resolve_to_themselves_without_a_secret_store() {
        let values = sources(&[
            ("B", ValueSource::Plain("two".into())),
            ("A", ValueSource::Plain("one".into())),
        ]);

        let resolved = resolve("fixture", &values, &SecretsHandle::new())
            .await
            .expect("resolves");

        assert_eq!(
            resolved,
            [
                ("A".to_owned(), "one".to_owned()),
                ("B".to_owned(), "two".to_owned())
            ]
        );
    }

    #[tokio::test]
    async fn a_secret_reference_resolves_to_the_stored_value() {
        let handle = handle_with(MemoryStore::new().with("github-pat", "ghp_abc"));
        let values = sources(&[
            ("MODE", ValueSource::Plain("ro".into())),
            ("TOKEN", ValueSource::Secret("github-pat".into())),
        ]);

        let resolved = resolve("github", &values, &handle).await.expect("resolves");

        assert_eq!(
            resolved,
            [
                ("MODE".to_owned(), "ro".to_owned()),
                ("TOKEN".to_owned(), "ghp_abc".to_owned())
            ]
        );
    }

    #[tokio::test]
    async fn nothing_to_resolve_is_an_empty_list() {
        let resolved = resolve("fixture", &BTreeMap::new(), &SecretsHandle::new())
            .await
            .expect("resolves");

        assert!(resolved.is_empty());
    }

    #[tokio::test]
    async fn an_empty_secret_value_resolves_to_an_empty_string() {
        let handle = handle_with(MemoryStore::new().with("blank", ""));
        let values = sources(&[("TOKEN", ValueSource::Secret("blank".into()))]);

        let resolved = resolve("fixture", &values, &handle)
            .await
            .expect("resolves");

        assert_eq!(resolved, [("TOKEN".to_owned(), String::new())]);
    }

    #[tokio::test]
    async fn a_secret_that_is_not_stored_fails_naming_it_and_the_command_that_stores_it() {
        let handle = handle_with(MemoryStore::new());
        let values = sources(&[("TOKEN", ValueSource::Secret("github-pat".into()))]);

        let error = resolve("github", &values, &handle)
            .await
            .expect_err("is missing");

        assert_eq!(error.kind(), Kind::MissingSecret);
        assert!(error.problem().contains("`github`") && error.problem().contains("`github-pat`"));
        assert!(error.hint().contains("servo secret set github-pat"));
    }

    #[tokio::test]
    async fn a_secret_reference_in_a_build_without_a_store_fails_saying_so() {
        let values = sources(&[("TOKEN", ValueSource::Secret("github-pat".into()))]);

        for handle in [SecretsHandle::new(), {
            let handle = SecretsHandle::new();
            handle.provide(None);
            handle
        }] {
            let error = resolve("github", &values, &handle)
                .await
                .expect_err("has no store");

            assert_eq!(error.kind(), Kind::MissingSecret);
            assert!(
                error.problem().contains("no secret store"),
                "{}",
                error.problem()
            );
            assert!(error.hint().contains("`secrets` plugin"));
        }
    }

    #[tokio::test]
    async fn a_store_that_fails_to_read_fails_the_connection_with_its_reason() {
        let handle = handle_with(MemoryStore::broken("the keychain is locked"));
        let values = sources(&[("TOKEN", ValueSource::Secret("github-pat".into()))]);

        let error = resolve("github", &values, &handle)
            .await
            .expect_err("cannot read");

        assert_eq!(error.kind(), Kind::Connect);
        assert!(
            error.problem().contains("the keychain is locked"),
            "{}",
            error.problem()
        );
    }

    #[tokio::test]
    async fn a_missing_secret_fails_the_start_without_a_retry() {
        let fake = Arc::new(Fake::serving());
        let entry = entry_with_env(
            "fixture",
            ConfigScope::User,
            USER_FILE,
            sources(&[("TOKEN", ValueSource::Secret("absent".into()))]),
        );
        let server = Server::new(entry, handle_with(MemoryStore::new()), fake.clone());

        let error = server.tools(cwd()).await.expect_err("cannot resolve");

        assert_eq!(error.kind(), Kind::MissingSecret);
        assert_eq!(
            fake.attempts(),
            1,
            "a secret that is not stored will not appear by waiting"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_listing_that_never_answers_fails_after_a_minute_naming_the_server() {
        let fake = Arc::new(Fake::serving());
        fake.stall_listing(true);
        let server = server(&fake);
        let started = Instant::now();

        let error = server
            .tools(cwd())
            .await
            .expect_err("the server never lists");

        assert_eq!(error.kind(), Kind::Request);
        assert!(
            error
                .problem()
                .starts_with("mcp server `fixture`: listing its tools took too long"),
            "{}",
            error.problem()
        );
        assert!(
            started.elapsed() >= Duration::from_secs(60),
            "{:?}",
            started.elapsed()
        );
        assert!(
            started.elapsed() < Duration::from_secs(61),
            "{:?}",
            started.elapsed()
        );
        assert!(
            error.problem().contains("the connection was dropped"),
            "{}",
            error.problem()
        );
        fake.stall_listing(false);
        let tools = server.tools(cwd()).await.expect("reconnects");
        assert!(!tools.is_empty());
        assert_eq!(fake.attempts(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_stalled_listing_does_not_hold_up_a_call_and_timeout_drops_only_that_connection() {
        let fake = Arc::new(Fake::serving());
        let server = server(&fake);
        server
            .call(cwd(), "echo", arguments(json!({ "text": "connected" })))
            .await
            .expect("connects");
        fake.stall_listing(true);
        let started = Instant::now();

        let (listing, called) = tokio::join!(server.tools(cwd()), async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            tokio::time::timeout(
                Duration::from_secs(1),
                server.call(cwd(), "echo", arguments(json!({ "text": "during" }))),
            )
            .await
            .expect("the call does not wait for the listing")
            .expect("the call succeeds")
        },);

        let error = listing.expect_err("the listing times out");
        assert!(error.problem().contains("listing its tools took too long"));
        assert_eq!(text_of(&called), "during");
        assert!(started.elapsed() >= LIST_TIMEOUT, "{:?}", started.elapsed());
        fake.stall_listing(false);
        server
            .tools(cwd())
            .await
            .expect("the next listing reconnects");
        assert_eq!(fake.attempts(), 2);
    }

    #[tokio::test(start_paused = true)]
    async fn a_connection_that_closes_during_a_listing_is_dropped_and_the_next_listing_reconnects()
    {
        let fake = Arc::new(Fake::serving());
        fake.stall_listing(true);
        let server = server(&fake);

        let (listing, ()) = tokio::join!(server.tools(cwd()), async {
            eventually("the server was asked to list", || async {
                fake.attempts() == 1
            })
            .await;
            tokio::time::sleep(Duration::from_millis(100)).await;
            fake.hang_up();
        });

        let error = listing.expect_err("the connection closed under the listing");
        assert!(
            error
                .problem()
                .contains("the connection closed during the request"),
            "{}",
            error.problem()
        );
        fake.stall_listing(false);
        let tools = server
            .tools(cwd())
            .await
            .expect("the next listing reconnects");
        assert!(!tools.is_empty());
        assert_eq!(fake.attempts(), 2);
    }

    fn connections(names: &[&str], fake: &Arc<Fake>) -> Connections {
        Connections::new(resolved(names), &SecretsHandle::new(), fake.clone())
    }

    #[tokio::test]
    async fn connections_hold_one_server_per_name_in_name_order() {
        let fake = Arc::new(Fake::serving());
        let mut resolved = resolved(&["zulu", "alpha"]);
        resolved.shadowed.push(shadowed(
            "alpha",
            ConfigScope::User,
            USER_FILE,
            "/repo/.servo.json",
        ));
        let connections = Connections::new(resolved, &SecretsHandle::new(), fake.clone());

        let names: Vec<&str> = connections.servers().map(|server| server.name()).collect();

        assert_eq!(names, ["alpha", "zulu"]);
        assert!(connections.get("alpha").is_some());
        assert!(connections.get("nope").is_none());
    }

    #[tokio::test]
    async fn the_session_directory_wins_over_a_callers() {
        let connections = connections(&[], &Arc::new(Fake::serving()));
        connections.set_cwd(Path::new("/session"));

        assert_eq!(
            connections.cwd_or(Path::new("/caller")),
            PathBuf::from("/session")
        );
    }

    #[tokio::test]
    async fn with_no_session_directory_the_callers_is_used() {
        let connections = connections(&[], &Arc::new(Fake::serving()));

        assert_eq!(
            connections.cwd_or(Path::new("/caller")),
            PathBuf::from("/caller")
        );
    }

    #[tokio::test]
    async fn the_first_session_directory_announced_is_the_one_kept() {
        let connections = connections(&[], &Arc::new(Fake::serving()));
        connections.set_cwd(Path::new("/first"));
        connections.set_cwd(Path::new("/second"));

        assert_eq!(
            connections.cwd_or(Path::new("/caller")),
            PathBuf::from("/first")
        );
    }

    #[tokio::test]
    async fn a_session_directory_announced_after_a_callers_replaces_the_callers() {
        let connections = connections(&[], &Arc::new(Fake::serving()));
        assert_eq!(
            connections.cwd_or(Path::new("/caller")),
            PathBuf::from("/caller")
        );

        connections.set_cwd(Path::new("/session"));

        assert_eq!(
            connections.cwd_or(Path::new("/other")),
            PathBuf::from("/session")
        );
    }

    #[tokio::test]
    async fn warming_starts_every_server_in_the_background_in_the_given_directory() {
        let fake = Arc::new(Fake::serving());
        let connections = connections(&["alpha", "beta"], &fake);

        connections.warm(Path::new("/session"));

        eventually("both servers were started", || async { fake.open() == 2 }).await;
        assert_eq!(fake.attempts(), 2);
        assert_eq!(
            fake.cwds(),
            [
                PathBuf::from("/home/me/.servo"),
                PathBuf::from("/home/me/.servo")
            ],
            "user-scope servers warm in their neutral directory, not the session directory"
        );
    }

    #[tokio::test]
    async fn warming_does_not_fail_when_a_server_will_not_start() {
        let fake = Arc::new(Fake::serving().with_server("beta", Step::Refuse { retry: false }));
        let connections = connections(&["alpha", "beta"], &fake);

        connections.warm(cwd());

        eventually("both servers were tried", || async { fake.attempts() == 2 }).await;
        eventually("the healthy server is up", || async { fake.open() == 1 }).await;
    }

    #[tokio::test]
    async fn warming_skips_unapproved_project_servers() {
        let fake = Arc::new(Fake::serving());
        let mut resolved = resolved(&["alpha", "beta"]);
        resolved.servers.get_mut("alpha").expect("alpha").approved = false;
        let connections = Connections::new(resolved, &SecretsHandle::new(), fake.clone());

        connections.warm(cwd());

        eventually("the approved server was started", || async {
            fake.open() == 1
        })
        .await;
        assert_eq!(fake.attempts(), 1, "only the approved server was attempted");
        let statuses: Vec<Status> =
            futures::future::join_all(connections.servers().map(|server| server.status(cwd())))
                .await;
        assert!(statuses.contains(&Status::NeedsApproval));
    }

    #[tokio::test]
    async fn warming_with_no_servers_does_nothing() {
        let fake = Arc::new(Fake::serving());
        let connections = connections(&[], &fake);

        connections.warm(cwd());

        assert_eq!(fake.attempts(), 0);
    }

    #[tokio::test]
    async fn shutting_down_closes_every_server_at_once() {
        let fake = Arc::new(Fake::serving());
        let connections = connections(&["alpha", "beta", "gamma"], &fake);
        connections.warm(cwd());
        eventually("all three are up", || async { fake.open() == 3 }).await;

        connections.shutdown().await;

        eventually("all three were closed", || async { fake.open() == 0 }).await;
    }

    #[tokio::test(start_paused = true)]
    async fn shutting_down_every_server_does_not_hang_on_one_that_is_still_connecting() {
        let fake = Arc::new(Fake::serving().with_server("beta", Step::Hang));
        let connections = connections(&["alpha", "beta"], &fake);
        connections.warm(cwd());
        eventually("both were started", || async { fake.attempts() == 2 }).await;
        let started = Instant::now();

        connections.shutdown().await;

        assert!(
            started.elapsed() <= Duration::from_secs(4),
            "took {:?}",
            started.elapsed()
        );
        eventually("the healthy server was closed", || async {
            fake.open() == 0
        })
        .await;
    }

    fn with_configured_cwd(mut entry: Entry, cwd: Option<&str>) -> Entry {
        let Transport::Stdio { cwd: slot, .. } = &mut entry.def.transport else {
            panic!("the fixture entry is stdio");
        };
        *slot = cwd.map(PathBuf::from);
        entry
    }

    #[tokio::test]
    async fn a_configured_cwd_wins_absolute_as_written_and_relative_to_the_caller() {
        let fake = Arc::new(Fake::serving());
        let absolute = Server::new(
            with_configured_cwd(
                entry("fixture", ConfigScope::User, USER_FILE),
                Some("/configured/work"),
            ),
            SecretsHandle::new(),
            fake.clone(),
        );
        absolute.tools(cwd()).await.expect("lists");
        assert_eq!(fake.cwds(), [PathBuf::from("/configured/work")]);

        let relative = Server::new(
            with_configured_cwd(
                entry("fixture", ConfigScope::User, USER_FILE),
                Some("relative/work"),
            ),
            SecretsHandle::new(),
            fake.clone(),
        );
        relative.tools(cwd()).await.expect("lists");
        assert_eq!(
            fake.cwds()[1],
            PathBuf::from("/work/relative/work"),
            "a relative cwd joins the session/caller directory, not the neutral one"
        );
    }

    #[tokio::test]
    async fn user_scope_ignores_the_session_and_caller_directory_and_uses_the_neutral_one() {
        let fake = Arc::new(Fake::serving());
        let connections =
            Connections::new(resolved(&["fixture"]), &SecretsHandle::new(), fake.clone());
        connections.set_cwd(Path::new("/session"));
        let server = connections.get("fixture").expect("configured");
        server.tools(Path::new("/caller")).await.expect("lists");
        assert_eq!(fake.cwds(), [PathBuf::from("/home/me/.servo")]);
    }

    #[tokio::test]
    async fn a_user_scope_server_without_a_neutral_directory_fails_without_starting() {
        let fake = Arc::new(Fake::serving());
        let mut entry = entry("fixture", ConfigScope::User, USER_FILE);
        entry.default_cwd = None;
        let server = Server::new(entry, SecretsHandle::new(), fake.clone());
        let error = server.tools(cwd()).await.expect_err("refused");
        assert_eq!(
            fake.attempts(),
            0,
            "no process was started in the caller's directory"
        );
        assert!(
            error.problem().contains("no neutral working directory"),
            "{}",
            error.problem()
        );
        assert!(error.hint().contains("SERVO_HOME"), "{}", error.hint());
    }

    #[tokio::test]
    async fn project_scope_uses_the_session_or_caller_directory() {
        let fake = Arc::new(Fake::serving());
        let mut resolved = resolved(&[]);
        resolved.servers.insert(
            "fixture".into(),
            entry("fixture", ConfigScope::Project, "/repo/.servo.json"),
        );
        resolved.project_root = Some("/repo".into());
        let caller = Connections::new(resolved.clone(), &SecretsHandle::new(), fake.clone());
        let caller_cwd = caller.cwd_or(Path::new("/caller"));
        caller
            .get("fixture")
            .expect("configured")
            .tools(&caller_cwd)
            .await
            .expect("lists");
        let session = Connections::new(resolved, &SecretsHandle::new(), fake.clone());
        session.set_cwd(Path::new("/session"));
        let session_cwd = session.cwd_or(Path::new("/other-caller"));
        session
            .get("fixture")
            .expect("configured")
            .tools(&session_cwd)
            .await
            .expect("lists");

        assert_eq!(
            fake.cwds(),
            [PathBuf::from("/caller"), PathBuf::from("/session")]
        );
        assert_eq!(
            fake.project_roots(),
            [Some(PathBuf::from("/repo")), Some(PathBuf::from("/repo"))]
        );
    }
}
