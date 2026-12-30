//! One connection per configured server: started on demand, kept for the session.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use rmcp::RoleClient;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, CompletionContext,
    DEFAULT_MRTR_MAX_ROUNDS, ErrorCode, ErrorData, GetPromptRequestParams, GetPromptResult,
    InputRequest, InputRequests, InputRequiredResult, InputResponses, ReadResourceRequestParams,
    ReadResourceResult, Task, TaskStatus, Tool,
};
use rmcp::service::{Peer, ServiceError};
use servo_agent_sdk::{ConfigScope, Confinement, GivenServers, SecretsHandle};
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::client::{Client, ElicitationBridge, Stale, StartError};
use crate::config::{Entry, Resolved, ServerDef, Transport, ValueSource};
use crate::confined::Place;
use crate::error::{Kind, McpError};
use crate::offers::{Offers, Shelf};
use crate::packaged::Ready;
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

/// How long a server may take to suggest what finishes an address.
const SUGGESTING: Duration = Duration::from_secs(5);

/// How many questions about addresses are remembered with their answers.
const SUGGESTED: usize = 200;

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
    /// Told by the handler when the server says that a list changed.
    stale: Arc<Stale>,
    /// The program's last words, for stdio servers.
    stderr: Option<Arc<StderrTail>>,
    /// Keeps the shelf as the server lists it, and ends with the connection.
    following: JoinSet<()>,
}

/// Everything a start needs. `cwd` is where a stdio server runs.
pub(crate) struct StartContext<'a> {
    pub def: &'a ServerDef,
    pub cwd: &'a Path,
    pub project_root: Option<&'a Path>,
    pub lock_dir: Option<&'a Path>,
    pub pid_dir: Option<&'a Path>,
    pub secrets: &'a SecretsHandle,
    pub stale: Arc<Stale>,
    /// Where the client asks the session's owner for elicitation input.
    pub elicitation: Arc<ElicitationBridge>,
    /// Whether a stdio server may do what any program of the owner's may.
    pub outside: bool,
    /// What a server that may not runs in.
    pub confinement: Option<Confinement>,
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
            elicitation,
            outside,
            confinement,
        }: StartContext<'_>,
    ) -> Result<(Client, Option<Arc<StderrTail>>), StartFailure> {
        // What a failure names the program by.
        let shown = match &def.transport {
            Transport::Stdio { command, .. } => command.as_str(),
            _ => "",
        };
        let def = def.filled().map_err(permanent)?;
        let name = def.name.as_str();
        let remote = |url, headers, oauth| RemoteRequest {
            server: name,
            call_timeout: def.call_timeout(),
            url,
            headers,
            oauth,
            secrets,
            project_root,
            lock_dir,
            stale: Arc::clone(&stale),
            elicitation: Arc::clone(&elicitation),
        };
        if let Some(packaged) = &def.packaged {
            let started = match packaged.ready(name, secrets).await.map_err(permanent)? {
                Ready::Stdio {
                    program,
                    args,
                    env,
                    cwd,
                } => {
                    let start = stdio::Start {
                        server: name,
                        program: &program,
                        shown: &program,
                        args: &args,
                        env: &env,
                        only_base_env: true,
                        cwd: &cwd,
                        pid_dir,
                        confinement: None,
                    };
                    stdio::start(start, project_root, stale, elicitation)
                        .await
                        .map(|(client, tail)| (client, Some(tail)))
                }
                Ready::Http { url, headers, sse } => {
                    let request = remote(&url, headers, None);
                    let client = match sse {
                        true => remote::start_sse(request).await,
                        false => remote::start_http(request).await,
                    };
                    client.map(|client| (client, None))
                }
            };
            return started.map_err(|error| failed(name, error));
        }
        let started = match &def.transport {
            Transport::Stdio {
                command,
                args,
                env,
                cwd: _,
            } => {
                let env = resolve(name, env, secrets).await.map_err(permanent)?;
                if !outside && confinement.is_none() {
                    let detail = "there is nothing to run a project's server in";
                    return Err(permanent(McpError::connect(name, detail)));
                }
                stdio::start(
                    stdio::Start {
                        server: name,
                        program: command,
                        shown,
                        args,
                        env: &env,
                        only_base_env: false,
                        cwd,
                        pid_dir,
                        confinement: confinement.filter(|_| !outside),
                    },
                    project_root,
                    stale,
                    elicitation,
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
                let url = url.ready(name).map_err(permanent)?;
                remote::start_http(remote(url, headers, oauth.as_ref()))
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
                let url = url.ready(name).map_err(permanent)?;
                remote::start_sse(remote(url, headers, oauth.as_ref()))
                    .await
                    .map(|client| (client, None))
            }
        };
        started.map_err(|error| failed(name, error))
    }
}

fn failed(name: &str, error: StartError) -> StartFailure {
    match error {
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
    }
}

fn permanent(error: McpError) -> StartFailure {
    StartFailure {
        error,
        retry: false,
    }
}

/// The secret stored under `name`, for the server called `server`.
///
/// A keychain read can block (and prompt), so it runs off the async threads.
pub(crate) async fn stored_secret(
    server: &str,
    name: &str,
    secrets: &SecretsHandle,
) -> Result<String, McpError> {
    let store = secrets
        .store()
        .ok_or_else(|| McpError::no_secret_store(server, name))?;
    let lookup = name.to_owned();
    let found = tokio::task::spawn_blocking(move || store.get(&lookup))
        .await
        .map_err(|error| McpError::connect(server, error))?
        .map_err(|error| McpError::connect(server, error))?;
    let found = found.ok_or_else(|| McpError::missing_secret(server, name))?;
    Ok(found.expose_secret().to_owned())
}

/// The values a config entry names, with each secret reference read from the store.
pub(crate) async fn resolve(
    server: &str,
    sources: &BTreeMap<String, ValueSource>,
    secrets: &SecretsHandle,
) -> Result<Vec<(String, String)>, McpError> {
    let mut resolved = Vec::with_capacity(sources.len());
    for (key, source) in sources {
        let value = match source {
            ValueSource::Plain(value) => value.clone(),
            ValueSource::Secret(name) => stored_secret(server, name, secrets).await?,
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
    elicitation: Arc<ElicitationBridge>,
    /// Where it learns what the session's commands run in.
    place: Arc<Place>,
    /// What an editor gives the session now.
    given: GivenServers,
    shelf: Arc<Shelf>,
    /// What the server suggested for each place of an address that was asked about.
    suggested: Mutex<BTreeMap<String, Vec<String>>>,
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
                "calling tool {tool} returned a result type this client does not recognize; the call was not sent again"
            ),
        )),
    }
}

/// Whether every input the server wants is one the owner can be asked.
fn only_elicitations(result: &InputRequiredResult) -> bool {
    result.input_requests.as_ref().is_some_and(|requests| {
        !requests.is_empty()
            && requests
                .values()
                .all(|request| matches!(request, InputRequest::Elicitation(_)))
    })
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
        "the server requires more input before tool {tool} can complete ({asks}); Servo answers only elicitation requests from a tool call, so the call did not complete; retry with an operation that does not need this input"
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
        "the server returned an asynchronous task for tool {tool} (task {}, {status}); Servo does not poll MCP tasks, so the call produced no result here; the task may still be running, do not retry the call automatically, and check it through the server or an operation that returns a result synchronously",
        task.task_id
    )
}

impl Server {
    pub(crate) fn new(entry: Entry, secrets: SecretsHandle, starter: Arc<dyn Starter>) -> Self {
        Self {
            shelf: Arc::new(Shelf::new(None, &entry.def)),
            suggested: Mutex::default(),
            entry,
            secrets,
            starter,
            project_root: None,
            lock_dir: None,
            pid_dir: None,
            elicitation: Arc::new(ElicitationBridge::default()),
            place: Arc::default(),
            given: GivenServers::default(),
            delays: RETRY_DELAYS.to_vec(),
            failure_cache: FAILURE_CACHE,
            state: AsyncMutex::new(State::default()),
            connecting: AsyncMutex::new(()),
            listing: AsyncMutex::new(()),
            shutdown: watch::channel(0).0,
        }
    }

    pub(crate) fn with_elicitation(mut self, elicitation: Arc<ElicitationBridge>) -> Self {
        self.elicitation = elicitation;
        self
    }

    fn with_place(mut self, place: Arc<Place>) -> Self {
        self.place = place;
        self
    }

    fn with_given(mut self, given: GivenServers) -> Self {
        self.given = given;
        self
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

    fn with_cache_dir(mut self, cache_dir: Option<&Path>) -> Self {
        // Nothing of what an editor gives is written to a file.
        let cache_dir = cache_dir.filter(|_| self.entry.given.is_none());
        self.shelf = Arc::new(Shelf::new(cache_dir, &self.entry.def));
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
        if let Some(server) = &self.entry.given
            && !self.given.has(server)
        {
            return Err(McpError::connect(
                self.name(),
                "the editor that it came from has closed the session",
            ));
        }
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
                live.following.spawn(Arc::clone(&self.shelf).follow(
                    peer.clone(),
                    Arc::clone(&live.stale),
                    self.name().to_owned(),
                ));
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
            let stale = Arc::<Stale>::default();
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
                    elicitation: Arc::clone(&self.elicitation),
                    outside: self.entry.outside,
                    confinement: self.place.now(),
                })
                .await
            {
                Ok((client, stderr)) => {
                    return Ok(Live {
                        generation: 0,
                        client,
                        stale,
                        stderr,
                        following: JoinSet::new(),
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
        self.list(cwd).await.map(|(tools, _)| tools)
    }

    /// The tools, when the server is up and has listed them.
    pub(crate) fn known_tools(&self) -> Option<Arc<Vec<Tool>>> {
        let state = self.state.try_lock().ok()?;
        live_peer(&state)?;
        state.tools.clone()
    }

    /// The server's tools as it lists them now, and the connection that listed them. A
    /// server need not say that a tool's tags changed, so what decides on them cannot
    /// use the kept list, and holds for that connection only: see
    /// [`call_checked`](Self::call_checked).
    pub(crate) async fn current_tools(
        &self,
        cwd: &Path,
    ) -> Result<(Arc<Vec<Tool>>, u64), McpError> {
        let _listing = self.listing.lock().await;
        self.state.lock().await.tools = None;
        self.list(cwd).await
    }

    /// Run with `listing` held.
    async fn list(&self, cwd: &Path) -> Result<(Arc<Vec<Tool>>, u64), McpError> {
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
                .is_some_and(|live| live.stale.tools.swap(false, Ordering::SeqCst))
            {
                state.tools = None;
            }
            if let Some(tools) = &state.tools {
                return Ok((Arc::clone(tools), generation));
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
                        return Ok((tools, generation));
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
        self.call_on(peer, generation, tool, arguments).await
    }

    /// Call one tool on the connection `generation`, whose list allowed it, and on no
    /// other: a server that was started again may list the tool with other tags.
    pub(crate) async fn call_checked(
        &self,
        generation: u64,
        tool: &str,
        arguments: serde_json::Map<String, serde_json::Value>,
    ) -> Result<CallToolResult, McpError> {
        let live = live_peer(&*self.state.lock().await);
        match live {
            Some((peer, live)) if live == generation => {
                self.call_on(peer, generation, tool, arguments).await
            }
            _ => Err(self.request_error(
                format!(
                    "the connection closed after the tags of {tool} were checked, so it was not called; run the command again to reconnect"
                ),
                None,
            )),
        }
    }

    async fn call_on(
        &self,
        peer: Peer<RoleClient>,
        generation: u64,
        tool: &str,
        arguments: serde_json::Map<String, serde_json::Value>,
    ) -> Result<CallToolResult, McpError> {
        let mut params = CallToolRequestParams::new(tool.to_owned()).with_arguments(arguments);
        let mut rounds = 0;
        let outcome = loop {
            match self
                .within_budget(peer.call_tool_once(params.clone()))
                .await
            {
                // The server asks the owner something before it can finish: answer
                // and send the next round, which carries the answers and the
                // server's state rather than repeating the first request.
                Some(Ok(CallToolResponse::InputRequired(required)))
                    if rounds < DEFAULT_MRTR_MAX_ROUNDS && only_elicitations(&required) =>
                {
                    rounds += 1;
                    params.input_responses =
                        Some(self.answer_inputs(required.input_requests).await);
                    params.request_state = required.request_state;
                }
                outcome => break outcome,
            }
        };
        match outcome {
            Some(Ok(response)) => interpret_call_response(self.name(), tool, response),
            Some(Err(error)) => {
                let mut state = self.state.lock().await;
                Err(self.broken(&mut state, generation, error))
            }
            None => {
                let mut state = self.state.lock().await;
                let said = stderr_for(&state, generation);
                drop_generation(&mut state, generation);
                let detail = format!(
                    "calling tool {tool} took longer than {} seconds; the connection was dropped; run the command again to reconnect",
                    self.entry.def.call_timeout().as_secs()
                );
                Err(self.request_error(detail, said))
            }
        }
    }

    /// What the server offers besides its tools, as far as is known without asking it.
    pub(crate) fn offers(&self) -> Arc<Offers> {
        self.shelf.offers()
    }

    /// Whether the server was never asked what it offers.
    pub(crate) fn unknown(&self) -> bool {
        self.shelf.unknown()
    }

    /// The same, as the server lists it now.
    pub(crate) async fn current_offers(&self, cwd: &Path) -> Result<Arc<Offers>, McpError> {
        let (peer, generation) = self.ready(cwd).await?;
        if let Err(problem) = self.shelf.fill(&peer).await {
            let said = stderr_for(&*self.state.lock().await, generation);
            let detail = format!("could not list what it offers: {problem}");
            return Err(self.request_error(detail, said));
        }
        Ok(self.shelf.offers())
    }

    /// The message that a prompt makes of `arguments`.
    pub(crate) async fn prompt(
        &self,
        cwd: &Path,
        name: &str,
        arguments: serde_json::Map<String, serde_json::Value>,
    ) -> Result<GetPromptResult, McpError> {
        let mut params = GetPromptRequestParams::new(name);
        params.arguments = Some(arguments);
        self.ask(
            cwd,
            &format!("getting the prompt {name}"),
            |peer| async move { peer.get_prompt(params).await },
        )
        .await
    }

    /// What the resource at `uri` holds.
    pub(crate) async fn read(&self, cwd: &Path, uri: &str) -> Result<ReadResourceResult, McpError> {
        let params = ReadResourceRequestParams::new(uri);
        self.ask(cwd, &format!("reading {uri}"), |peer| async move {
            peer.read_resource(params).await
        })
        .await
    }

    /// Make one request that changes nothing, under the time a tool call has.
    async fn ask<T, F>(
        &self,
        cwd: &Path,
        doing: &str,
        request: impl FnOnce(Peer<RoleClient>) -> F,
    ) -> Result<T, McpError>
    where
        F: std::future::Future<Output = Result<T, ServiceError>>,
    {
        let (peer, generation) = self.ready(cwd).await?;
        match self.within_budget(request(peer)).await {
            Some(Ok(answer)) => Ok(answer),
            Some(Err(error)) => {
                let mut state = self.state.lock().await;
                Err(self.broken(&mut state, generation, error))
            }
            None => {
                let mut state = self.state.lock().await;
                let said = stderr_for(&state, generation);
                drop_generation(&mut state, generation);
                let detail = format!(
                    "{doing} took longer than {} seconds; the connection was dropped; try again to reconnect",
                    self.entry.def.call_timeout().as_secs()
                );
                Err(self.request_error(detail, said))
            }
        }
    }

    /// Start the server in the background, for a person who is typing its name.
    pub(crate) fn wake(self: &Arc<Self>, cwd: PathBuf) {
        let server = Arc::clone(self);
        tokio::spawn(async move {
            let _ = server.ready(&cwd).await;
        });
    }

    /// What the server suggests for the place `argument` of the address `template`, of which
    /// `value` is typed, or `None` while it is being asked.
    pub(crate) fn suggestions(
        self: &Arc<Self>,
        cwd: PathBuf,
        template: &str,
        argument: &str,
        value: &str,
        before: HashMap<String, String>,
    ) -> Option<Vec<String>> {
        let key = format!("{template}\n{argument}\n{value}\n{before:?}");
        let mut suggested = self
            .suggested
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(known) = suggested.get(&key) {
            return Some(known.clone());
        }
        if suggested.len() >= SUGGESTED {
            suggested.clear();
        }
        // An empty answer stands in, so that each is asked for once.
        suggested.insert(key.clone(), Vec::new());
        drop(suggested);
        let server = Arc::clone(self);
        let (template, argument, value) =
            (template.to_owned(), argument.to_owned(), value.to_owned());
        tokio::spawn(async move {
            let context = CompletionContext::with_arguments(before);
            let asked = async {
                let (peer, _) = server.ready(&cwd).await.ok()?;
                peer.peer_info()?.capabilities.completions.as_ref()?;
                let asked =
                    peer.complete_resource_argument(template, argument, value, Some(context));
                tokio::time::timeout(SUGGESTING, asked).await.ok()?.ok()
            };
            let found = asked.await;
            let mut suggested = server
                .suggested
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            match found {
                Some(found) => drop(suggested.insert(key, found.values)),
                None => drop(suggested.remove(&key)),
            }
        });
        None
    }

    /// `request` under the server's call timeout, not counting the time the owner takes to
    /// answer a question the server asked: a budget that runs out while one is
    /// waiting starts again. `None` is a request that ran out of time.
    async fn within_budget<F: std::future::Future>(&self, request: F) -> Option<F::Output> {
        tokio::pin!(request);
        loop {
            match tokio::time::timeout(self.entry.def.call_timeout(), &mut request).await {
                Ok(output) => return Some(output),
                Err(_) if self.elicitation.waiting() => {}
                Err(_) => return None,
            }
        }
    }

    /// The owner's answer to each elicitation, keyed as the server asked.
    async fn answer_inputs(&self, requests: Option<InputRequests>) -> InputResponses {
        let mut answers = InputResponses::new();
        for (key, request) in requests.unwrap_or_default() {
            let InputRequest::Elicitation(request) = request else {
                continue;
            };
            let answer = self
                .elicitation
                .answer(
                    self.name(),
                    key.clone(),
                    request.params,
                    std::future::pending(),
                )
                .await;
            if let Ok(answer) = serde_json::to_value(answer) {
                answers.insert(key, answer);
            }
        }
        answers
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
            // Whoever starts it again after this wants it tried.
            state.failure = None;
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
    if entry.scope == ConfigScope::User || entry.given.is_some() {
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
    elicitation: Arc<ElicitationBridge>,
    place: Arc<Place>,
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
        Self::asking(resolved, secrets, starter, Arc::default(), Arc::default())
    }

    /// The connections of a session after `before`, its connections until now: they start in
    /// the same place and ask the same session. With `keep` a server whose entry is as it was
    /// goes on running.
    pub(crate) fn after(
        before: &Self,
        keep: bool,
        resolved: Resolved,
        secrets: &SecretsHandle,
        starter: Arc<dyn Starter>,
    ) -> Self {
        let elicitation = Arc::clone(&before.elicitation);
        let place = Arc::clone(&before.place);
        let mut after = Self::asking(resolved, secrets, starter, elicitation, place);
        after.cwd.clone_from(&before.cwd);
        let fallback = before
            .fallback
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        after.fallback = Mutex::new(fallback.clone());
        for (name, server) in after.servers.iter_mut().filter(|_| keep) {
            if let Some(running) = before.servers.get(name)
                && running.entry == server.entry
            {
                *server = Arc::clone(running);
            }
        }
        after
    }

    fn asking(
        resolved: Resolved,
        secrets: &SecretsHandle,
        starter: Arc<dyn Starter>,
        elicitation: Arc<ElicitationBridge>,
        place: Arc<Place>,
    ) -> Self {
        let given = resolved.given;
        let project_root = resolved.project_root;
        let lock_dir = resolved.lock_dir;
        let pid_dir = resolved.pid_dir;
        let cache_dir = resolved.cache_dir;
        // A disabled server has no connection, so nothing can start or probe it.
        let servers = resolved
            .servers
            .into_iter()
            .filter(|(_, entry)| !entry.def.disabled)
            .map(|(name, entry)| {
                let server = Server::new(entry, secrets.clone(), Arc::clone(&starter))
                    .with_given(given.clone())
                    .with_project_root(project_root.clone())
                    .with_lock_dir(lock_dir.clone())
                    .with_pid_dir(pid_dir.clone())
                    .with_cache_dir(cache_dir.as_deref())
                    .with_elicitation(Arc::clone(&elicitation))
                    .with_place(Arc::clone(&place));
                (name, Arc::new(server))
            })
            .collect();
        Self {
            servers,
            pid_dir,
            elicitation,
            place,
            cwd: OnceLock::new(),
            fallback: Mutex::new(None),
        }
    }

    /// Stop the servers that `after` no longer has.
    pub(crate) async fn retire(&self, after: &Self) {
        let gone = self.servers.iter().filter(|(name, server)| {
            after
                .servers
                .get(*name)
                .is_none_or(|kept| !Arc::ptr_eq(kept, server))
        });
        let closing = futures::future::join_all(gone.map(|(_, server)| server.shutdown()));
        let _ = tokio::time::timeout(SHUTDOWN_BUDGET, closing).await;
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

    /// The bridge every connection asks for elicitation input through.
    pub(crate) fn elicitation(&self) -> Arc<ElicitationBridge> {
        Arc::clone(&self.elicitation)
    }

    /// Every server, by name.
    pub(crate) fn servers(&self) -> impl Iterator<Item = &Arc<Server>> {
        self.servers.values()
    }

    /// The servers a session may use, by name.
    pub(crate) fn approved(&self) -> impl Iterator<Item = &Arc<Server>> {
        self.servers().filter(|server| server.entry().approved)
    }

    /// Record the directory the session runs in, where stdio servers start.
    pub(crate) fn set_cwd(&self, cwd: &Path) {
        let _ = self.cwd.set(cwd.to_path_buf());
    }

    /// Say what the servers of a project run in, whenever one starts.
    pub(crate) fn confine(&self, now: impl Fn() -> Option<Confinement> + Send + Sync + 'static) {
        self.place.set(Arc::new(now));
    }

    /// The directory servers start in, once something has settled it. A check that
    /// is not told where its call would run must not settle it with a guess.
    pub(crate) fn known_cwd(&self) -> Option<PathBuf> {
        self.cwd.get().cloned().or_else(|| {
            self.fallback
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone()
        })
    }

    /// The session's directory, or the caller's when no session announced one.
    pub(crate) fn cwd_or(&self, caller: &Path) -> PathBuf {
        if let Some(cwd) = self.cwd.get() {
            return cwd.clone();
        }
        let mut fallback = self.fallback.lock().unwrap_or_else(PoisonError::into_inner);
        fallback.get_or_insert_with(|| caller.to_path_buf()).clone()
    }

    /// Start each approved server whose config asks for an eager start, in the
    /// background, so the first command finds it up. Lazy servers wait for a
    /// command, listing, or status check to need them.
    pub(crate) fn warm(&self, cwd: &Path) {
        for server in self.servers.values().filter(|server| {
            server.entry().approved && server.entry().def.start == crate::config::Start::Eager
        }) {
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
mod tests;
