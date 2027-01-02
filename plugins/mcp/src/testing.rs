//! Test support: a real MCP server served in-process, and the `Starter` that connects to it.
//!
//! The server is the same `Fixture` the `mcp_fixture` example serves over stdio, so a
//! unit test talks the real protocol through the real client, with no process and no
//! socket. `Fake` stands where `Transports` stands in a running plugin, and can also
//! be told to fail, to hang, or to ask for a login.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll};
use std::time::Duration;

use async_trait::async_trait;
use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, ProtocolVersion, ToolAnnotations};
use servo_agent_plugin_sdk::ConfigScope;
use tokio::io::{AsyncRead, ReadBuf};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use crate::client::{self, Client, ElicitationBridge, Stale};
use crate::config::{Entry, Resolved, ServerDef, Shadowed, Transport, ValueSource};
use crate::connection::{StartContext, StartFailure, Starter, failed, resolve};
use crate::error::McpError;
use crate::stdio::StderrTail;

#[path = "../tests/fixture/capture.rs"]
pub(crate) mod capture;
#[path = "../tests/fixture/server.rs"]
pub(crate) mod server;
#[path = "../tests/fixture/store.rs"]
pub(crate) mod store;

/// What one start does.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Step {
    /// Serve the fixture and hand back a connected client.
    Serve,
    /// Fail, saying whether starting again could help.
    Refuse { retry: bool },
    /// Fail as a server does that never ends its handshake: after this long, for good.
    TimeOut(Duration),
    /// Fail as a server that wants a login does.
    NeedsLogin,
    /// Never finish starting.
    Hang,
}

/// A `Starter` that serves the fixture over an in-process pipe.
///
/// It counts and remembers what it was asked, so a test reads outcomes (how many
/// starts, in which directory, with which environment) rather than call sequences
/// inside the code under test.
#[derive(Default)]
pub(crate) struct Fake {
    /// What the next starts do, in order. Once it is empty, a start serves.
    script: Mutex<VecDeque<Step>>,
    /// A server's own behavior, which beats the script.
    fixed: Mutex<HashMap<String, Step>>,
    attempts: AtomicUsize,
    started_at: Mutex<Vec<Instant>>,
    cwds: Mutex<Vec<PathBuf>>,
    project_roots: Mutex<Vec<Option<PathBuf>>>,
    resolved: Mutex<Vec<Vec<(String, String)>>>,
    hangups: Mutex<Vec<CancellationToken>>,
    /// How many served connections have not ended on the server side.
    open: Arc<AtomicUsize>,
    /// How many times a client called `die`.
    dies: Arc<AtomicUsize>,
    grown: Arc<AtomicBool>,
    stall: Arc<AtomicBool>,
    hang: Arc<AtomicBool>,
    tags: server::Tags,
    offers: bool,
    ttl_ms: Option<u64>,
    instructions: Mutex<Option<String>>,
    views: bool,
}

impl Fake {
    /// Every start serves.
    pub(crate) fn serving() -> Self {
        Self::default()
    }

    /// Every start serves, with prompts and resources too.
    pub(crate) fn offering() -> Self {
        Self {
            offers: true,
            ..Self::default()
        }
    }

    /// Every start serves, with tools that hold for `ttl_ms` and no word of a change to them.
    pub(crate) fn holding(ttl_ms: u64) -> Self {
        Self {
            ttl_ms: Some(ttl_ms),
            ..Self::default()
        }
    }

    /// Every start serves, with tools that bring pages.
    pub(crate) fn viewing() -> Self {
        Self {
            views: true,
            offers: true,
            ..Self::default()
        }
    }

    /// The servers started from now on say this about how to use them.
    pub(crate) fn instruct(&self, text: &str) {
        *lock(&self.instructions) = Some(text.to_owned());
    }

    /// The starts do `steps` in order, then serve.
    pub(crate) fn scripted(steps: impl IntoIterator<Item = Step>) -> Self {
        Self {
            script: Mutex::new(steps.into_iter().collect()),
            ..Self::default()
        }
    }

    /// Every start of the server called `name` does `step`.
    pub(crate) fn with_server(self, name: &str, step: Step) -> Self {
        lock(&self.fixed).insert(name.to_owned(), step);
        self
    }

    /// How many starts were asked for.
    pub(crate) fn attempts(&self) -> usize {
        self.attempts.load(Ordering::SeqCst)
    }

    /// When each start was asked for, on the (possibly paused) test clock.
    pub(crate) fn started_at(&self) -> Vec<Instant> {
        lock(&self.started_at).clone()
    }

    /// The directory each start was told to run in.
    pub(crate) fn cwds(&self) -> Vec<PathBuf> {
        lock(&self.cwds).clone()
    }

    /// The project root each start was told about.
    pub(crate) fn project_roots(&self) -> Vec<Option<PathBuf>> {
        lock(&self.project_roots).clone()
    }

    /// The environment each serving start resolved, secrets included.
    pub(crate) fn resolved_envs(&self) -> Vec<Vec<(String, String)>> {
        lock(&self.resolved).clone()
    }

    /// How many served connections are still open on the server side.
    pub(crate) fn open(&self) -> usize {
        self.open.load(Ordering::SeqCst)
    }

    /// How many times a client called `die`.
    pub(crate) fn dies(&self) -> usize {
        self.dies.load(Ordering::SeqCst)
    }

    /// List the tool called `name` with these tags from now on, without announcing it.
    pub(crate) fn tag(&self, name: &str, read_only: Option<bool>, destructive: Option<bool>) {
        let mut tags = ToolAnnotations::new();
        tags.read_only_hint = read_only;
        tags.destructive_hint = destructive;
        lock(&self.tags).insert(name.to_owned(), tags);
    }

    /// Make every served connection stop answering `tools/list`, or answer it again.
    pub(crate) fn stall_listing(&self, stalled: bool) {
        self.stall.store(stalled, Ordering::SeqCst);
    }

    /// Make every served connection stop reading, as a program that hangs does.
    pub(crate) fn hang(&self, hangs: bool) {
        self.hang.store(hangs, Ordering::SeqCst);
    }

    /// End every served connection from the server's side, as a crashed program does.
    pub(crate) fn hang_up(&self) {
        for hangup in lock(&self.hangups).iter() {
            hangup.cancel();
        }
    }

    fn next_step(&self, name: &str) -> Step {
        if let Some(step) = lock(&self.fixed).get(name) {
            return *step;
        }
        lock(&self.script).pop_front().unwrap_or(Step::Serve)
    }

    pub(crate) async fn serve(
        &self,
        name: &str,
        stale: Arc<Stale>,
        elicitation: Arc<ElicitationBridge>,
    ) -> Result<(Client, Option<Arc<StderrTail>>), StartFailure> {
        let (server_io, client_io) = tokio::io::duplex(64 * 1024);
        let (reads, writes) = tokio::io::split(server_io);
        let reads = Hangs {
            reads,
            hang: Arc::clone(&self.hang),
        };
        let hangup = CancellationToken::new();
        lock(&self.hangups).push(hangup.clone());
        let dies = Arc::clone(&self.dies);
        let die_hangup = hangup.clone();
        let fixture = server::Fixture::sharing(
            Arc::clone(&self.grown),
            Arc::new(move || {
                dies.fetch_add(1, Ordering::SeqCst);
                die_hangup.cancel();
            }),
        )
        .stalling(Arc::clone(&self.stall))
        .tagging(Arc::clone(&self.tags))
        .offering(self.offers)
        .viewing(self.views)
        .holding(self.ttl_ms)
        .instructing(lock(&self.instructions).clone());
        let open = Arc::clone(&self.open);
        open.fetch_add(1, Ordering::SeqCst);
        tokio::spawn(async move {
            if let Ok(running) = fixture.serve_with_ct((reads, writes), hangup).await {
                let _ = running.waiting().await;
            }
            open.fetch_sub(1, Ordering::SeqCst);
        });
        match client::serve(client_io, name, stale, None, elicitation).await {
            Ok(client) => Ok((client, None)),
            Err(error) => Err(failed(name, error)),
        }
    }
}

#[async_trait]
impl Starter for Fake {
    async fn start(
        &self,
        StartContext {
            def,
            cwd,
            project_root,
            lock_dir: _,
            pid_dir: _,
            secrets,
            stale,
            elicitation,
            outside: _,
            confinement: _,
        }: StartContext<'_>,
    ) -> Result<(Client, Option<Arc<StderrTail>>), StartFailure> {
        self.attempts.fetch_add(1, Ordering::SeqCst);
        lock(&self.started_at).push(Instant::now());
        lock(&self.cwds).push(cwd.to_path_buf());
        lock(&self.project_roots).push(project_root.map(Path::to_path_buf));
        let name = def.name.as_str();
        match self.next_step(name) {
            Step::Hang => std::future::pending().await,
            Step::Refuse { retry } => Err(StartFailure {
                error: McpError::connect(name, "the fixture refused to start"),
                retry,
            }),
            Step::TimeOut(limit) => {
                tokio::time::sleep(limit).await;
                Err(StartFailure {
                    error: McpError::connect(name, "the handshake took too long"),
                    retry: false,
                })
            }
            Step::NeedsLogin => Err(StartFailure {
                error: McpError::needs_login(name),
                retry: false,
            }),
            Step::Serve => {
                // The environment is resolved as a running plugin resolves it, so a
                // test sees what a child process would have been given.
                if let Transport::Stdio { env, .. } = &def.transport {
                    let env = resolve(name, env, secrets)
                        .await
                        .map_err(|error| StartFailure {
                            error,
                            retry: false,
                        })?;
                    lock(&self.resolved).push(env);
                }
                self.serve(name, stale, elicitation).await
            }
        }
    }
}

/// What the server reads, which has nothing more to say once `hang` is set.
struct Hangs<R> {
    reads: R,
    hang: Arc<AtomicBool>,
}

impl<R: AsyncRead + Unpin> AsyncRead for Hangs<R> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.hang.load(Ordering::SeqCst) {
            return Poll::Pending;
        }
        Pin::new(&mut self.reads).poll_read(cx, buf)
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A stdio server called `name`, defined in `file` of `scope`.
pub(crate) fn entry(name: &str, scope: ConfigScope, file: &str) -> Entry {
    entry_with_env(name, scope, file, BTreeMap::new())
}

/// [`entry`] with environment variables, plain or secret references.
pub(crate) fn entry_with_env(
    name: &str,
    scope: ConfigScope,
    file: &str,
    env: BTreeMap<String, ValueSource>,
) -> Entry {
    Entry {
        given: None,
        def: ServerDef {
            start: crate::config::Start::Lazy,
            name: name.to_owned(),
            transport: Transport::Stdio {
                command: "fixture".to_owned(),
                args: Vec::new(),
                env,
                cwd: None,
            },
            description: None,
            timeout_s: None,
            disabled: false,
            packaged: None,
            template: None,
        },
        scope,
        file: PathBuf::from(file),
        default_cwd: (scope == ConfigScope::User).then(|| PathBuf::from("/home/me/.servo")),
        approved: true,
        fixed: false,
        outside: true,
    }
}

/// A set of user-scope servers called `names`, none shadowed.
pub(crate) fn resolved(names: &[&str]) -> Resolved {
    Resolved {
        given: Default::default(),
        servers: names
            .iter()
            .map(|name| {
                (
                    (*name).to_owned(),
                    entry(name, ConfigScope::User, "/home/me/.servo/config.json"),
                )
            })
            .collect(),
        shadowed: Vec::new(),
        left_out: Vec::new(),
        project_file: Default::default(),
        project_root: None,
        lock_dir: None,
        pid_dir: None,
        cache_dir: None,
    }
}

/// A definition of `name` in `file` that lost to the one in `by`.
pub(crate) fn shadowed(name: &str, scope: ConfigScope, file: &str, by: &str) -> Shadowed {
    Shadowed {
        name: name.to_owned(),
        scope,
        file: PathBuf::from(file),
        by: PathBuf::from(by),
        disabled: false,
        fixed: false,
    }
}

/// Wait, on the test clock, until `check` holds; fail the test when it never does.
///
/// For effects that happen on another task, such as a notification the client has
/// not handled yet. On a paused clock the waits cost nothing; on a real one they
/// are ten milliseconds each, for at most ten seconds.
pub(crate) async fn eventually<Fut>(what: &str, mut check: impl FnMut() -> Fut)
where
    Fut: std::future::Future<Output = bool>,
{
    for _ in 0..1000 {
        if check().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("gave up waiting until {what}");
}

/// A server that is as old as `version`, and has instructions.
pub(crate) fn knows_only(version: &ProtocolVersion) -> server::Fixture {
    server::Fixture::new(Arc::new(|| {}))
        .speaking(version.clone())
        .instructing(Some("Call echo first.".to_owned()))
}

/// What holds for every protocol version on a connection to [`knows_only`]: the version and the
/// instructions, the tools, a call, and the news of a change, which the last version tells of
/// in another way than those before it.
pub(crate) async fn used_to_the_full(
    client: &Client,
    stale: &Arc<Stale>,
    version: &ProtocolVersion,
) {
    let peer = client.peer();
    let info = peer.peer_info().expect("knows the server");
    assert_eq!(info.protocol_version, *version);
    assert_eq!(info.instructions.as_deref(), Some("Call echo first."));
    assert!(!peer.list_all_tools().await.expect("lists").is_empty());

    let listening = tokio::spawn(crate::client::listen(
        peer.clone(),
        Arc::clone(stale),
        "fixture".to_owned(),
    ));
    eventually("the server tells of changes", || async {
        stale.tells_of_tools.load(Ordering::SeqCst)
    })
    .await;
    stale.tools.store(false, Ordering::SeqCst);
    peer.call_tool(CallToolRequestParams::new("grow"))
        .await
        .expect("grows");
    eventually("the client noted the change", || async {
        stale.tools.load(Ordering::SeqCst)
    })
    .await;
    listening.abort();
}
