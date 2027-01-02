//! One connection per configured server: started on demand, kept for the session.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use async_trait::async_trait;
use rmcp::RoleClient;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ClientRequest,
    DEFAULT_MRTR_MAX_ROUNDS, GetPromptRequestParams, GetPromptResponse, GetPromptResult,
    InputRequest, InputRequests, InputRequiredResult, InputResponses, PingRequest,
    ReadResourceRequestParams, ReadResourceResponse, ReadResourceResult, Task, TaskStatus, Tool,
};
use rmcp::service::{Peer, ServiceError};
use servo_agent_plugin_sdk::helpers::groups;
use servo_agent_plugin_sdk::{ConfigScope, Confinement, GivenServers, SecretsHandle};
use tokio::sync::{Mutex as AsyncMutex, watch};
use tokio::task::JoinSet;
use tokio::time::Instant;

use crate::client::{self, Client, ElicitationBridge, Stale, StartError, is_stream_closed};
use crate::config::{Entry, Resolved, ServerDef, Transport, ValueSource};
use crate::confined::Place;
use crate::error::{Kind, McpError};
use crate::http::scope_of_challenge;
use crate::offers::{Offers, Shelf, ToolInfo};
use crate::packaged::Ready;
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
/// each pay for the same attempt.
const FAILURE_CACHE: Duration = Duration::from_secs(5);

/// How long an attempt has to take for its failure to be remembered even where another
/// attempt could not have helped, such as a handshake that never ends.
const COSTLY: Duration = Duration::from_secs(5);

/// How long listing a server's tools may take before it is reported as stuck.
const LIST_TIMEOUT: Duration = Duration::from_secs(60);

/// The first wait before a server that only wants to be asked again is asked again. Each
/// wait doubles.
const ASK_AGAIN: Duration = Duration::from_millis(100);

/// How often a request whose time is up is looked at again while the owner still has a
/// question of its server.
const WHILE_ASKED: Duration = Duration::from_millis(100);

/// How long a server has to answer a ping after a call to it was given up. A command that is
/// cancelled has three seconds to leave.
const PING_TIMEOUT: Duration = Duration::from_secs(2);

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
    /// How many requests are out on it.
    busy: Arc<AtomicUsize>,
    /// Its tools, once it has listed them. What they are tagged as holds for this connection
    /// only.
    tools: Option<Kept>,
    /// The program's last words, for stdio servers.
    stderr: Option<Arc<StderrTail>>,
    /// Keeps the shelf as the server lists it, and ends with the connection.
    following: JoinSet<()>,
}

/// The tools of a connection, as it listed them last.
struct Kept {
    tools: Arc<Vec<Tool>>,
    /// How long the server says that they hold, where it says so.
    until: Option<Instant>,
}

/// What a request came to that a server may answer with questions of its own.
enum Reply<T> {
    Done(T),
    Asks(InputRequiredResult),
}

/// What goes with a request that is sent again: the answers, and the server's own state.
#[derive(Clone, Default)]
struct Round {
    responses: Option<InputResponses>,
    state: Option<String>,
}

/// A connection that is up, as whoever makes a request on it holds it.
#[derive(Clone)]
struct Line {
    peer: Peer<RoleClient>,
    generation: u64,
    stale: Arc<Stale>,
    busy: Arc<AtomicUsize>,
}

/// One request that is out, until it is answered or given up.
struct Out(Arc<AtomicUsize>);

impl Line {
    fn out(&self) -> Out {
        self.busy.fetch_add(1, Ordering::AcqRel);
        Out(Arc::clone(&self.busy))
    }
}

impl Drop for Out {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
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

pub(crate) fn failed(name: &str, error: StartError) -> StartFailure {
    match error {
        StartError::AuthRequired => StartFailure {
            error: McpError::needs_login(name),
            retry: false,
        },
        StartError::Failed(detail) | StartError::Ended(detail) => StartFailure {
            error: McpError::connect(name, detail),
            retry: true,
        },
        StartError::Permanent(detail) => permanent(McpError::connect(name, detail)),
        StartError::Program(program) => {
            let error = McpError::connect(name, program.detail);
            let error = error.with_wrote(program.wrote, program.ended);
            permanent(error.with_advice(program.advice))
        }
        StartError::Known(error) => permanent(error),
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
    link: Link,
    /// What the server runs in, or is being started in, when it is confined.
    within: Option<Confinement>,
    /// Whether it was started while the project was held, so that it can never change it.
    held: bool,
    next_generation: u64,
}

/// How a server stands between two requests.
#[derive(Default)]
enum Link {
    /// Not started yet, or stopped.
    #[default]
    Down,
    /// The last attempt failed.
    Failed(CachedFailure),
    /// Started. Whether it still answers is known by asking it: see [`State::line`].
    Up(Live),
}

impl State {
    /// The connection that is up as `generation`, unless a newer one took its place.
    fn live(&mut self, generation: u64) -> Option<&mut Live> {
        match &mut self.link {
            Link::Up(live) if live.generation == generation => Some(live),
            _ => None,
        }
    }

    /// The connection, when it can take a request.
    fn line(&self) -> Option<Line> {
        // `is_closed` stays false after the transport ends (the server exited while
        // idle), so the transport is asked as well.
        let Link::Up(live) = &self.link else {
            return None;
        };
        if live.client.is_closed() || live.client.peer().is_transport_closed() {
            return None;
        }
        Some(Line {
            peer: live.client.peer().clone(),
            generation: live.generation,
            stale: Arc::clone(&live.stale),
            busy: Arc::clone(&live.busy),
        })
    }

    /// What stands in place of an attempt: a connection, or a failure that is recent.
    /// Whatever else there was is dropped, so a program that died is not left running
    /// half-way when the next one starts.
    fn settled(&mut self) -> Option<Result<Line, McpError>> {
        if let Some(line) = self.line() {
            return Some(Ok(line));
        }
        if let Link::Failed(failure) = &self.link
            && Instant::now() < failure.until
        {
            return Some(Err(failure.error.clone()));
        }
        self.link = Link::Down;
        None
    }

    /// What the program on `generation` wrote to its standard error, if anything.
    fn said(&mut self, generation: u64) -> Option<String> {
        let tail = self.live(generation)?.stderr.as_ref()?;
        Some(tail.text()).filter(|text| !text.is_empty())
    }

    /// Drop a connection only when it is still the one the failed request used.
    fn drop_generation(&mut self, generation: u64) {
        if self.live(generation).is_some() {
            self.link = Link::Down;
        }
    }
}

/// A failed connection attempt, with whether remembering it can spare queued
/// callers another like it.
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

fn incomplete_input_message(doing: &str, result: &InputRequiredResult) -> String {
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
        "the server requires more input for {doing} ({asks}), which Servo did not give, so it did not complete; retry with an operation that does not need this input"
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

    /// A connection that is up, which is made first when there is none.
    ///
    /// The state lock is only held while inspecting or installing the connection;
    /// one caller performs the attempt and the others wait to share its result.
    async fn ready(&self) -> Result<Line, McpError> {
        if let Some(server) = &self.entry.given
            && !self.given.has(server)
        {
            return Err(McpError::connect(
                self.name(),
                "the editor that it came from has closed the session",
            ));
        }
        self.leave_hold().await;
        let mut shutdown = self.shutdown.subscribe();
        let epoch = *shutdown.borrow();
        if let Some(settled) = self.state.lock().await.settled() {
            return settled;
        }

        let _connecting = tokio::select! {
            connecting = self.connecting.lock() => connecting,
            _ = cancel_shutdown(&mut shutdown, epoch) => return Err(self.cancelled()),
        };
        if *shutdown.borrow() != epoch {
            return Err(self.cancelled());
        }
        let generation = {
            let mut state = self.state.lock().await;
            if let Some(settled) = state.settled() {
                return settled;
            }
            state.within = self.confinement();
            state.held = state.within.as_ref().is_some_and(Confinement::is_held);
            state.next_generation = state.next_generation.wrapping_add(1).max(1);
            state.next_generation
        };

        let attempt = tokio::select! {
            result = tokio::time::timeout(CONNECT_BUDGET, self.connect(generation)) => match result {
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
                let line = Line {
                    peer: live.client.peer().clone(),
                    generation,
                    stale: Arc::clone(&live.stale),
                    busy: Arc::clone(&live.busy),
                };
                live.following.spawn(client::listen(
                    line.peer.clone(),
                    Arc::clone(&live.stale),
                    self.name().to_owned(),
                ));
                live.following.spawn(Arc::clone(&self.shelf).follow(
                    line.peer.clone(),
                    Arc::clone(&live.stale),
                    self.name().to_owned(),
                ));
                state.link = Link::Up(live);
                Ok(line)
            }
            Err(failure) => {
                if failure.remember && failure.error.kind() == Kind::Connect {
                    state.link = Link::Failed(CachedFailure {
                        error: failure.error.clone(),
                        until: Instant::now() + self.failure_cache,
                    });
                }
                Err(failure.error)
            }
        }
    }

    /// What it is to run in now, for a program that may not do what the owner's may.
    fn confinement(&self) -> Option<Confinement> {
        let confined = !self.entry.outside
            && self.entry.def.packaged.is_none()
            && matches!(self.entry.def.transport, Transport::Stdio { .. });
        self.place.now().filter(|_| confined)
    }

    /// Stop it when it was started while the project was held, and that is over. One that ran
    /// before keeps what it may do, and so its state.
    async fn leave_hold(&self) {
        let was_held = {
            let state = self.state.lock().await;
            state.held
                && state
                    .within
                    .as_ref()
                    .is_some_and(|within| !within.is_held())
        };
        if was_held {
            self.shutdown().await;
        }
    }

    /// Stop it when it runs in something else than it is to run in now. The next request
    /// starts it again.
    async fn leave_old_confinement(&self) {
        let within = self.state.lock().await.within.clone();
        let Some(within) = within else {
            return;
        };
        if !self.confinement().is_some_and(|now| now.is_like(&within)) {
            self.shutdown().await;
        }
    }

    fn cancelled(&self) -> McpError {
        McpError::connect(
            self.name(),
            "the connection attempt was cancelled by shutdown",
        )
    }

    async fn connect(&self, generation: u64) -> Result<Live, ConnectFailure> {
        if !self.entry.approved {
            return Err(ConnectFailure {
                error: McpError::needs_approval(self.name()),
                remember: false,
            });
        }
        let cwd = stdio_cwd(&self.entry, &self.place.folder()).map_err(|error| ConnectFailure {
            error,
            remember: false,
        })?;
        let begun = Instant::now();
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
                    confinement: self.confinement(),
                })
                .await
            {
                Ok((client, stderr)) => {
                    return Ok(Live {
                        generation,
                        client,
                        stale,
                        busy: Arc::default(),
                        tools: None,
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
                        remember: failure.retry || begun.elapsed() >= COSTLY,
                    });
                }
            }
        }
    }

    /// The server's tools, fetched on first use and again after it says they changed.
    pub(crate) async fn tools(&self) -> Result<Arc<Vec<Tool>>, McpError> {
        let _listing = self.listing.lock().await;
        self.list(false).await.map(|(tools, _)| tools)
    }

    /// The names of its tools as it listed them last, without starting it.
    pub(crate) fn kept_tools(&self) -> Vec<ToolInfo> {
        self.shelf.tools()
    }

    /// The tools, when the server is up and has listed them.
    pub(crate) fn known_tools(&self) -> Option<Arc<Vec<Tool>>> {
        let state = self.state.try_lock().ok()?;
        state.line()?;
        match &state.link {
            Link::Up(live) => live.tools.as_ref().map(|kept| Arc::clone(&kept.tools)),
            Link::Down | Link::Failed(_) => None,
        }
    }

    /// Whether it is neither up nor being started.
    pub(crate) fn is_down(&self) -> bool {
        let down = self
            .state
            .try_lock()
            .is_ok_and(|state| state.line().is_none());
        down && self.connecting.try_lock().is_ok()
    }

    /// The server's tools as it lists them now, and the connection that listed them. A
    /// server need not say that a tool's tags changed, so what decides on them cannot
    /// use the kept list, and holds for that connection only: see
    /// [`call_checked`](Self::call_checked).
    pub(crate) async fn current_tools(&self) -> Result<(Arc<Vec<Tool>>, u64), McpError> {
        let _listing = self.listing.lock().await;
        self.list(true).await
    }

    /// Run with `listing` held. The kept list will not do when it has to be `fresh`.
    async fn list(&self, fresh: bool) -> Result<(Arc<Vec<Tool>>, u64), McpError> {
        loop {
            let line = self.ready().await?;
            let generation = line.generation;
            {
                let mut state = self.state.lock().await;
                let Some(live) = state.live(generation) else {
                    continue;
                };
                if line.stale.tools.swap(false, Ordering::SeqCst) || fresh {
                    live.tools = None;
                }
                let told = line.stale.tells_of_tools.load(Ordering::SeqCst);
                let now = Instant::now();
                if let Some(kept) = &live.tools
                    && (told || kept.until.is_none_or(|until| now < until))
                {
                    return Ok((Arc::clone(&kept.tools), generation));
                }
            }
            let out = line.out();
            let asked = Instant::now();
            let listing = line.peer.list_all_tools_with_cache_hint();
            let listed = tokio::time::timeout(LIST_TIMEOUT, listing).await;
            drop(out);
            match listed {
                Ok(Ok(listed)) => {
                    let holds = listed.ttl_ms.map(Duration::from_millis);
                    let until = holds.and_then(|holds| asked.checked_add(holds));
                    let tools = Arc::new(listed.items);
                    self.shelf.put_tools(&tools);
                    if let Some(live) = self.state.lock().await.live(generation) {
                        live.tools = Some(Kept {
                            tools: Arc::clone(&tools),
                            until,
                        });
                        return Ok((tools, generation));
                    }
                }
                Ok(Err(error)) => return Err(self.broken(generation, error).await),
                Err(_) => {
                    let detail = format!(
                        "listing its tools took too long ({} seconds); the connection was dropped; run the command again to reconnect",
                        LIST_TIMEOUT.as_secs()
                    );
                    return Err(self.stuck(generation, detail).await);
                }
            }
        }
    }

    /// Call one tool. The connection's lock is not held while the call runs, so
    /// calls to one server overlap.
    pub(crate) async fn call(
        &self,
        tool: &str,
        arguments: serde_json::Map<String, serde_json::Value>,
    ) -> Result<CallToolResult, McpError> {
        let line = self.ready().await?;
        self.call_on(&line, tool, arguments).await
    }

    /// Call one tool on the connection `generation`, whose list allowed it, and on no
    /// other: a server that was started again may list the tool with other tags.
    pub(crate) async fn call_checked(
        &self,
        generation: u64,
        tool: &str,
        arguments: serde_json::Map<String, serde_json::Value>,
    ) -> Result<CallToolResult, McpError> {
        let line = self.state.lock().await.line();
        match line {
            Some(line) if line.generation == generation => {
                self.call_on(&line, tool, arguments).await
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
        line: &Line,
        tool: &str,
        arguments: serde_json::Map<String, serde_json::Value>,
    ) -> Result<CallToolResult, McpError> {
        let params = CallToolRequestParams::new(tool.to_owned()).with_arguments(arguments);
        let doing = format!("calling tool {tool}");
        let response = self
            .settle(line, &doing, |round| {
                let mut params = params.clone();
                params.input_responses = round.responses;
                params.request_state = round.state;
                async move {
                    Ok(match line.peer.call_tool_once(params).await? {
                        CallToolResponse::InputRequired(asks) => Reply::Asks(asks),
                        response => Reply::Done(response),
                    })
                }
            })
            .await?;
        interpret_call_response(self.name(), tool, response)
    }

    /// Make one request under the time a tool call has, and answer what the server asks before
    /// it can finish. Each round carries the answers and the server's state.
    async fn settle<T, F>(
        &self,
        line: &Line,
        doing: &str,
        request: impl Fn(Round) -> F,
    ) -> Result<T, McpError>
    where
        F: std::future::Future<Output = Result<Reply<T>, ServiceError>>,
    {
        let mut round = Round::default();
        for rounds in 0..=DEFAULT_MRTR_MAX_ROUNDS {
            let asks = match self.within_budget(line, request(round)).await {
                Some(Ok(Reply::Done(answer))) => return Ok(answer),
                Some(Ok(Reply::Asks(asks))) => asks,
                Some(Err(error)) => return Err(self.broken(line.generation, error).await),
                None => {
                    let detail = format!(
                        "{doing} took longer than {} seconds; the connection was dropped; run the command again to reconnect",
                        self.entry.def.call_timeout().as_secs()
                    );
                    return Err(self.stuck(line.generation, detail).await);
                }
            };
            if rounds == DEFAULT_MRTR_MAX_ROUNDS || !self.can_answer(&asks) {
                let problem = incomplete_input_message(doing, &asks);
                return Err(McpError::request(self.name(), problem));
            }
            let requests = asks.input_requests.unwrap_or_default();
            let responses = if requests.is_empty() {
                // It only wants to be asked again, which is not to be done at once every time.
                tokio::time::sleep(ASK_AGAIN * 2_u32.pow(rounds.min(5) as u32)).await;
                None
            } else {
                Some(self.answer_inputs(requests).await)
            };
            round = Round {
                responses,
                state: asks.request_state,
            };
        }
        unreachable!("the last round returns")
    }

    /// Whether Servo told the server that it answers all that `asks` wants.
    fn can_answer(&self, asks: &InputRequiredResult) -> bool {
        let requests = asks.input_requests.as_ref();
        if requests.is_none_or(|requests| requests.is_empty()) {
            return asks.request_state.is_some();
        }
        requests
            .into_iter()
            .flat_map(|requests| requests.values())
            .all(|request| match request {
                InputRequest::Elicitation(_) => true,
                InputRequest::ListRoots(_) => self.project_root.is_some(),
                _ => false,
            })
    }

    /// What the server says about how to use it, from the connection that is up.
    pub(crate) async fn instructions(&self) -> Option<String> {
        let line = self.state.lock().await.line()?;
        let info = line.peer.peer_info()?;
        let text = info.instructions.as_deref()?.trim();
        (!text.is_empty()).then(|| text.to_owned())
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
    pub(crate) async fn current_offers(&self) -> Result<Arc<Offers>, McpError> {
        let line = self.ready().await?;
        if let Err(problem) = self.shelf.fill(&line.peer).await {
            let said = self.state.lock().await.said(line.generation);
            let detail = format!("could not list what it offers: {problem}");
            return Err(self.request_error(detail, said));
        }
        Ok(self.shelf.offers())
    }

    /// The message that a prompt makes of `arguments`.
    pub(crate) async fn prompt(
        &self,
        name: &str,
        arguments: serde_json::Map<String, serde_json::Value>,
    ) -> Result<GetPromptResult, McpError> {
        let mut params = GetPromptRequestParams::new(name);
        params.arguments = Some(arguments);
        let line = self.ready().await?;
        let peer = &line.peer;
        self.settle(&line, &format!("getting the prompt {name}"), |round| {
            let mut params = params.clone();
            params.input_responses = round.responses;
            params.request_state = round.state;
            async move {
                Ok(match peer.get_prompt_once(params).await? {
                    GetPromptResponse::Complete(prompt) => Reply::Done(prompt),
                    GetPromptResponse::InputRequired(asks) => Reply::Asks(asks),
                    _ => return Err(ServiceError::UnexpectedResponse),
                })
            }
        })
        .await
    }

    /// What the resource at `uri` holds.
    pub(crate) async fn read(&self, uri: &str) -> Result<ReadResourceResult, McpError> {
        let params = ReadResourceRequestParams::new(uri);
        let line = self.ready().await?;
        let peer = &line.peer;
        self.settle(&line, &format!("reading {uri}"), |round| {
            let mut params = params.clone();
            params.input_responses = round.responses;
            params.request_state = round.state;
            async move {
                Ok(match peer.read_resource_once(params).await? {
                    ReadResourceResponse::Complete(contents) => Reply::Done(contents),
                    ReadResourceResponse::InputRequired(asks) => Reply::Asks(asks),
                    _ => return Err(ServiceError::UnexpectedResponse),
                })
            }
        })
        .await
    }

    /// `request` on `line`, under the server's call timeout. The time in which the owner has
    /// a question of that connection to answer is not counted. `None` is a request that ran
    /// out of time.
    async fn within_budget<F: std::future::Future>(
        &self,
        line: &Line,
        request: F,
    ) -> Option<F::Output> {
        let _out = line.out();
        let budget = self.entry.def.call_timeout();
        let begun = Instant::now();
        let (_, waited_before) = line.stale.asked.waited();
        tokio::pin!(request);
        loop {
            let (asked, waited) = line.stale.asked.waited();
            let spent = begun.elapsed().saturating_sub(waited - waited_before);
            let left = match budget.saturating_sub(spent) {
                Duration::ZERO if !asked => return None,
                left if asked => left.max(WHILE_ASKED),
                left => left,
            };
            if let Ok(output) = tokio::time::timeout(left, &mut request).await {
                return Some(output);
            }
        }
    }

    /// Whoever made a request gave it up before it was answered. When the server does not
    /// answer a ping either it is stuck, and the next request gets a new connection. While
    /// other requests are out, theirs is the time limit that finds out.
    pub(crate) async fn abandoned(&self) {
        let Some(line) = self.state.lock().await.line() else {
            return;
        };
        let idle = || line.busy.load(Ordering::Acquire) == 0;
        if !idle() {
            return;
        }
        let ping = ClientRequest::PingRequest(PingRequest::default());
        // A server that does not know the request says so, which is an answer too.
        let answered = tokio::time::timeout(PING_TIMEOUT, line.peer.send_request(ping)).await;
        if answered.is_err() && idle() {
            tracing::info!(target: "servo_mcp", server = self.name(), "dropped a stuck connection");
            self.state.lock().await.drop_generation(line.generation);
        }
    }

    /// The answer to each request, keyed as the server asked: the owner's to a question, and
    /// the project's folder to one for the roots.
    async fn answer_inputs(&self, requests: InputRequests) -> InputResponses {
        let mut answers = InputResponses::new();
        for (key, request) in requests {
            let request = match request {
                InputRequest::Elicitation(request) => request,
                InputRequest::ListRoots(_) => {
                    let roots = client::roots(self.project_root.as_deref());
                    if let Ok(roots) = serde_json::to_value(roots) {
                        answers.insert(key, roots);
                    }
                    continue;
                }
                _ => continue,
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
    async fn broken(&self, generation: u64, error: ServiceError) -> McpError {
        let mut state = self.state.lock().await;
        let closed = match &error {
            ServiceError::TransportClosed | ServiceError::Timeout { .. } => true,
            ServiceError::McpError(data) => is_stream_closed(data),
            _ => false,
        } || (state.live(generation).is_some() && state.line().is_none());
        if closed {
            // What the program wrote on its way out is usually why it went.
            let said = state.said(generation);
            state.drop_generation(generation);
            let detail =
                "the connection closed during the request; run the command again to reconnect";
            return self.request_error(detail.to_owned(), said);
        }
        if error.is_authorization_required() {
            return McpError::needs_login(self.name());
        }
        if let Some(scopes) = error.auth_challenge().and_then(scope_of_challenge) {
            return McpError::needs_scopes(self.name(), &scopes);
        }
        match error {
            ServiceError::McpError(data) => McpError::request(self.name(), data.message),
            other => McpError::request(self.name(), other),
        }
    }

    /// Drop the connection that a request ran out of time on, and say `detail` of it.
    async fn stuck(&self, generation: u64, detail: String) -> McpError {
        let mut state = self.state.lock().await;
        let said = state.said(generation);
        state.drop_generation(generation);
        self.request_error(detail, said)
    }

    fn request_error(&self, detail: String, said: Option<String>) -> McpError {
        McpError::request(self.name(), detail).with_wrote(said, false)
    }

    /// Connect if needed and report how the server stands.
    pub(crate) async fn status(&self) -> Status {
        if !self.entry.approved {
            return Status::NeedsApproval;
        }
        match self.tools().await {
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
            // Not even a failure is kept: whoever starts it again after this wants it tried.
            std::mem::take(&mut state.link)
        };
        if let Link::Up(mut live) = live {
            // `close` waits for the whole sequence, including the signals to the
            // group; a shorter wait would return at the moment they are due and leave
            // a grandchild running if the process exits right after.
            let _ = tokio::time::timeout(CLOSE_WAIT, live.client.close()).await;
        }
    }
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
        }
    }

    /// Stop the servers that `after`, which the session goes by now, does not have, and those
    /// of a project that would run in something else if they started now.
    pub(crate) async fn retire(&self, after: &Self) {
        let closing = self.servers.iter().map(|(name, server)| async {
            match after.servers.get(name) {
                Some(kept) if Arc::ptr_eq(kept, server) => server.leave_old_confinement().await,
                _ => server.shutdown().await,
            }
        });
        let closing = futures::future::join_all(closing);
        let _ = tokio::time::timeout(SHUTDOWN_BUDGET, closing).await;
    }

    /// Reap stdio server groups left behind by a `servo` process that was killed.
    pub(crate) async fn reap_stale_pids(&self) {
        let Some(dir) = self.pid_dir.clone() else {
            return;
        };
        match tokio::task::spawn_blocking(move || groups::reap_stale(&dir)).await {
            Ok(Ok(0)) => {}
            Ok(Ok(count)) => tracing::info!(
                target: "servo_mcp",
                count,
                "reaped stale MCP server process groups"
            ),
            Ok(Err(error)) => {
                tracing::warn!(target: "servo_mcp", "could not reap stale MCP servers: {error}");
            }
            Err(error) => {
                tracing::warn!(target: "servo_mcp", "could not reap stale MCP servers: {error}");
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
        self.place.set_session_folder(cwd);
    }

    /// Say what the servers of a project run in, whenever one starts.
    pub(crate) fn confine(&self, now: impl Fn() -> Option<Confinement> + Send + Sync + 'static) {
        self.place.set(Arc::new(now));
    }

    /// Whether the directory that servers start in is settled. A check that is not told where
    /// its call would run must not settle it with a guess.
    pub(crate) fn knows_cwd(&self) -> bool {
        self.place.known_folder().is_some()
    }

    /// Start servers where this caller runs, when no session announced its directory.
    pub(crate) fn called_from(&self, caller: &Path) {
        self.place.called_from(caller);
    }

    /// Start each approved server whose config asks for an eager start, in the
    /// background, so the first command finds it up. Lazy servers wait for a
    /// command, listing, or status check to need them.
    pub(crate) fn warm(&self) {
        for server in self.servers.values().filter(|server| {
            server.entry().approved && server.entry().def.start == crate::config::Start::Eager
        }) {
            let server = Arc::clone(server);
            tokio::spawn(async move {
                let _ = server.status().await;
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
