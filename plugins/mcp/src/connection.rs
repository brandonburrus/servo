//! One connection per configured server: started on demand, kept for the session.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use async_trait::async_trait;
use rmcp::model::{CallToolRequestParams, CallToolResult, Tool};
use rmcp::service::ServiceError;
use servo_agent_sdk::SecretsHandle;
use tokio::sync::Mutex as AsyncMutex;

use crate::client::{Client, ElicitationBridge, StartError};
use crate::config::{Entry, Resolved, ServerDef, Transport, ValueSource};
use crate::error::McpError;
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

/// How long listing a server's tools may take before it is reported as stuck.
const LIST_TIMEOUT: Duration = Duration::from_secs(60);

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
    client: Arc<Client>,
    /// Set by the handler when the server says its tool list changed.
    stale: Arc<AtomicBool>,
    /// The program's last words, for stdio servers.
    stderr: Option<Arc<StderrTail>>,
}

/// Brings a connection up. The seam tests replace, so a connection's behavior can
/// be exercised without starting a real program or opening a real socket.
#[async_trait]
pub(crate) trait Starter: Send + Sync {
    /// Start `def` and run the handshake. `cwd` is where a stdio server runs.
    async fn start(
        &self,
        def: &ServerDef,
        cwd: &Path,
        secrets: &SecretsHandle,
        stale: Arc<AtomicBool>,
        elicitation: Arc<ElicitationBridge>,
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
        def: &ServerDef,
        cwd: &Path,
        secrets: &SecretsHandle,
        stale: Arc<AtomicBool>,
        elicitation: Arc<ElicitationBridge>,
    ) -> Result<(Client, Option<Arc<StderrTail>>), StartFailure> {
        let name = def.name.as_str();
        let started = match &def.transport {
            Transport::Stdio { command, args, env } => {
                let env = resolve(name, env, secrets).await.map_err(permanent)?;
                stdio::start(name, command, args, &env, cwd, stale, elicitation)
                    .await
                    .map(|(client, tail)| (client, Some(tail)))
            }
            Transport::Http {
                url,
                headers,
                oauth,
            } => {
                let headers = resolve(name, headers, secrets).await.map_err(permanent)?;
                remote::start_http(RemoteRequest {
                    server: name,
                    url,
                    headers,
                    oauth: oauth.as_ref(),
                    secrets,
                    stale,
                    elicitation: Arc::clone(&elicitation),
                })
                .await
                .map(|client| (client, None))
            }
            Transport::Sse {
                url,
                headers,
                oauth,
            } => {
                let headers = resolve(name, headers, secrets).await.map_err(permanent)?;
                remote::start_sse(RemoteRequest {
                    server: name,
                    url,
                    headers,
                    oauth: oauth.as_ref(),
                    secrets,
                    stale,
                    elicitation,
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
    /// It could not be reached or started.
    Failed(String),
}

#[derive(Default)]
struct State {
    live: Option<Live>,
    tools: Option<Arc<Vec<Tool>>>,
}

/// One configured server and its connection.
pub(crate) struct Server {
    entry: Entry,
    secrets: SecretsHandle,
    starter: Arc<dyn Starter>,
    elicitation: Arc<ElicitationBridge>,
    delays: Vec<Duration>,
    state: AsyncMutex<State>,
}

impl Server {
    pub(crate) fn new(entry: Entry, secrets: SecretsHandle, starter: Arc<dyn Starter>) -> Self {
        Self {
            entry,
            secrets,
            starter,
            elicitation: Arc::new(ElicitationBridge::default()),
            delays: RETRY_DELAYS.to_vec(),
            state: AsyncMutex::new(State::default()),
        }
    }

    pub(crate) fn with_elicitation(mut self, elicitation: Arc<ElicitationBridge>) -> Self {
        self.elicitation = elicitation;
        self
    }

    #[cfg(test)]
    pub(crate) fn with_delays(mut self, delays: Vec<Duration>) -> Self {
        self.delays = delays;
        self
    }

    /// The configured entry and where it came from.
    pub(crate) fn entry(&self) -> &Entry {
        &self.entry
    }

    pub(crate) fn name(&self) -> &str {
        &self.entry.def.name
    }

    /// A live client, connecting first when there is none.
    async fn ready(&self, state: &mut State, cwd: &Path) -> Result<Arc<Client>, McpError> {
        // `is_closed` stays false after the transport ends (the server exited while
        // idle), so the transport is asked as well.
        if let Some(live) = &state.live
            && !live.client.is_closed()
            && !live.client.peer().is_transport_closed()
        {
            return Ok(Arc::clone(&live.client));
        }
        // A closed connection is dropped before the next is made, so a program
        // that died is not left running half-way.
        state.live = None;
        state.tools = None;
        let live = self.connect(cwd).await?;
        let client = Arc::clone(&live.client);
        state.live = Some(live);
        Ok(client)
    }

    async fn connect(&self, cwd: &Path) -> Result<Live, McpError> {
        let mut attempt = 0;
        loop {
            let stale = Arc::new(AtomicBool::new(false));
            match self
                .starter
                .start(
                    &self.entry.def,
                    cwd,
                    &self.secrets,
                    Arc::clone(&stale),
                    Arc::clone(&self.elicitation),
                )
                .await
            {
                Ok((client, stderr)) => {
                    return Ok(Live {
                        client: Arc::new(client),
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
                Err(failure) => return Err(failure.error),
            }
        }
    }

    /// The server's tools, fetched on first use and again after it says they changed.
    pub(crate) async fn tools(&self, cwd: &Path) -> Result<Arc<Vec<Tool>>, McpError> {
        let mut state = self.state.lock().await;
        let client = self.ready(&mut state, cwd).await?;
        let changed = state
            .live
            .as_ref()
            .is_some_and(|live| live.stale.swap(false, Ordering::SeqCst));
        if changed {
            state.tools = None;
        }
        if let Some(tools) = &state.tools {
            return Ok(Arc::clone(tools));
        }
        let listed = tokio::time::timeout(LIST_TIMEOUT, client.peer().list_all_tools())
            .await
            .map_err(|_| McpError::request(self.name(), "listing its tools took too long"))?;
        match listed {
            Ok(tools) => {
                let tools = Arc::new(tools);
                state.tools = Some(Arc::clone(&tools));
                Ok(tools)
            }
            Err(error) => Err(self.broken(&mut state, error)),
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
        let client = {
            let mut state = self.state.lock().await;
            self.ready(&mut state, cwd).await?
        };
        let params = CallToolRequestParams::new(tool.to_owned()).with_arguments(arguments);
        // `RunningService::call_tool` drives any input-required rounds the server
        // asks for, so elicitation requests reach the handler while the call waits.
        match client.call_tool(params).await {
            Ok(result) => Ok(result),
            Err(ServiceError::McpError(data)) => Err(McpError::request(self.name(), data.message)),
            Err(error) => {
                let mut state = self.state.lock().await;
                Err(self.broken(&mut state, error))
            }
        }
    }

    /// Note that a request failed at the connection rather than at the tool, and
    /// say so. A closed connection is dropped so the next request makes a new one;
    /// the failed request itself is not repeated, because a tool call may already
    /// have taken effect.
    fn broken(&self, state: &mut State, error: ServiceError) -> McpError {
        let closed = matches!(error, ServiceError::TransportClosed)
            || state.live.as_ref().is_some_and(|live| {
                live.client.is_closed() || live.client.peer().is_transport_closed()
            });
        if closed {
            // What the program wrote on its way out is usually why it went.
            let said = state
                .live
                .as_ref()
                .and_then(|live| live.stderr.as_ref())
                .map(|tail| tail.text())
                .filter(|text| !text.is_empty());
            state.live = None;
            state.tools = None;
            let detail =
                "the connection closed during the request; run the command again to reconnect";
            return McpError::request(
                self.name(),
                match said {
                    Some(said) => format!("{detail}. The server wrote:\n{said}"),
                    None => detail.to_owned(),
                },
            );
        }
        McpError::request(self.name(), error)
    }

    /// Connect if needed and report how the server stands.
    pub(crate) async fn status(&self, cwd: &Path) -> Status {
        match self.tools(cwd).await {
            Ok(tools) => Status::Ready { tools: tools.len() },
            Err(error) if error.kind() == crate::error::Kind::NeedsLogin => Status::NeedsLogin,
            Err(error) => Status::Failed(error.problem().to_owned()),
        }
    }

    /// Close the connection, stopping a stdio server's whole process group.
    pub(crate) async fn shutdown(&self) {
        let live = {
            // A connection attempt in progress holds the lock; do not wait it out.
            let Ok(mut state) =
                tokio::time::timeout(Duration::from_secs(1), self.state.lock()).await
            else {
                return;
            };
            state.tools = None;
            state.live.take()
        };
        if let Some(live) = live {
            let mut client = live.client;
            let deadline = tokio::time::Instant::now() + CLOSE_WAIT;
            // A tool call still in flight holds a clone; cancelling stops the
            // service and its transport, and the call gives its clone back shortly.
            if Arc::get_mut(&mut client).is_none() {
                client.cancellation_token().cancel();
                while Arc::get_mut(&mut client).is_none() {
                    if tokio::time::Instant::now() >= deadline {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            }
            // `close` waits for the whole sequence, including the signals to the
            // group; a shorter wait would return at the moment they are due and leave
            // a grandchild running if the process exits right after.
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if !remaining.is_zero()
                && let Some(client) = Arc::get_mut(&mut client)
            {
                let _ = tokio::time::timeout(remaining, client.close()).await;
            }
        }
    }
}

/// Every server in effect for a session.
pub(crate) struct Connections {
    servers: BTreeMap<String, Arc<Server>>,
    elicitation: Arc<ElicitationBridge>,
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
        let elicitation = Arc::new(ElicitationBridge::default());
        let servers = resolved
            .servers
            .into_iter()
            .map(|(name, entry)| {
                let server = Server::new(entry, secrets.clone(), Arc::clone(&starter))
                    .with_elicitation(Arc::clone(&elicitation));
                (name, Arc::new(server))
            })
            .collect();
        Self {
            servers,
            elicitation,
            cwd: OnceLock::new(),
            fallback: Mutex::new(None),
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
    use rmcp::model::ContentBlock;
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
    async fn every_server_shares_the_connections_elicitation_bridge() {
        let fake = Arc::new(Fake::serving());
        let connections = connections(&["alpha", "beta"], &fake);

        let bridge = connections.elicitation();

        for server in connections.servers() {
            assert!(Arc::ptr_eq(&server.elicitation, &bridge));
        }
        assert!(Arc::ptr_eq(&connections.elicitation(), &bridge));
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

    async fn start_every_server(connections: &Connections, directory: &Path) {
        for server in connections.servers() {
            let server = Arc::clone(server);
            let directory = directory.to_path_buf();
            tokio::spawn(async move {
                let _ = server.tools(&directory).await;
            });
        }
    }

    #[tokio::test]
    async fn shutting_down_closes_every_server_at_once() {
        let fake = Arc::new(Fake::serving());
        let connections = connections(&["alpha", "beta", "gamma"], &fake);
        start_every_server(&connections, cwd()).await;
        eventually("all three are up", || async { fake.open() == 3 }).await;

        connections.shutdown().await;

        eventually("all three were closed", || async { fake.open() == 0 }).await;
    }

    #[tokio::test(start_paused = true)]
    async fn shutting_down_every_server_does_not_hang_on_one_that_is_still_connecting() {
        let fake = Arc::new(Fake::serving().with_server("beta", Step::Hang));
        let connections = connections(&["alpha", "beta"], &fake);
        start_every_server(&connections, cwd()).await;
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
}
