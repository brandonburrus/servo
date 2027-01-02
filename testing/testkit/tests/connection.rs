//! A session driven over a connection, with both ends in this process.
//!
//! What a surface in another process can see and do is exactly what crosses the
//! stream, so these tests hold the client's end and assert only on that. The session
//! behind the host's end is a real one with a scripted model.

#[path = "connection/agent_questions.rs"]
mod agent_questions;
#[path = "connection/agents.rs"]
mod agents;
#[path = "connection/attendance.rs"]
mod attendance;
#[path = "connection/browsing.rs"]
mod browsing;
#[path = "connection/changes.rs"]
mod changes;
#[path = "connection/commands.rs"]
mod commands;
#[path = "connection/completing.rs"]
mod completing;
#[path = "connection/ending.rs"]
mod ending;
#[path = "connection/environment.rs"]
mod environment;
#[path = "connection/giving.rs"]
mod giving;
#[path = "connection/names.rs"]
mod names;
#[path = "connection/permissions.rs"]
mod permissions;
#[path = "connection/placing.rs"]
mod placing;
#[path = "connection/repeating.rs"]
mod repeating;
#[path = "connection/spending.rs"]
mod spending;
#[path = "connection/surroundings.rs"]
mod surroundings;
#[path = "connection/unattended.rs"]
mod unattended;
#[path = "connection/widgets.rs"]
mod widgets;
#[path = "connection/workflows.rs"]
mod workflows;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures::channel::mpsc::{UnboundedReceiver, UnboundedSender, unbounded};
use futures::{FutureExt as _, StreamExt as _};
use servo_agent_core::connection::{
    Client, Connected, FromHost, HostSaid, Left, Server, socket_path,
};
use servo_agent_core::{
    Children, Closer, DiscardEvents, Emitter, EventSink, FANOUT_CAPACITY, Fanout, LocalExecutor,
    Permissions, PermissionsConfig, Prompt, ResumeFindings, RetryPolicy, SYSTEM_PROMPT_WARN_LIMIT,
    Session, SessionSettings, Shell, ShellSettings, StoredLog, Strangers, render,
};
use servo_agent_plugin_sdk::protocol::connection::{
    ActivityState, Answer, Attach, AttachmentId, CancelSlash, ClientKind, CloseAside, Data,
    DeliveryKind, FindInPage, Hello, History, Interrupt, Leave, ModelPicked, Open, Phase,
    ProviderChosen, ReadData, ReadDetail, ReleaseAttachment, Reload, RunShell, RunSlash, SendInput,
    Set, ShownContent, SlashOutcome, State, SteerInput, Stop, TakeQueued, Welcome,
};
use servo_agent_plugin_sdk::{
    AgentInfo, ApprovalDecision, ApprovalId, ApprovalPolicy, ApprovalReport, AskResult, AutoMerge,
    AutoMergeStarted, AutoMergeStatus, BackgroundProcesses, BackgroundStatus, BackgroundUnverified,
    BackgroundWake, BackgroundWakeListener, BoxStream, Browser, BrowserCell, BrowserRow,
    BrowserSource, BrowserView, ChildSpec, CommandActivity, ConfigAdmin, ContextEntry, ContextInfo,
    ContinueAutoMerge, CreateOpts, EndReason, Error, Event, EventPayload, ForkOpts, Forked,
    FrontendHost, FrontendServices, JobInfo, JobList, JobLog, JobState, ListFilter, Listing,
    MergePull, ModelDelta, ModelOffers, ModelPick, ModelRequest, Moment, NewSession, NoticeKind,
    OpenOwnPull, Opened, Page, PagePart, PageRow, PickItem, PickResult, Presentation,
    PromptAdornment, PromptAdornmentEnv, PromptAdornmentSlot, PromptAdornmentSpan, PromptEnv,
    Provider, QuestionId, QuestionReply, QueueId, QueuedInput, ReadJobLog, ReasoningInfo,
    RegisteredHook, Result, ResumeOpts, Role, SessionCtx, SessionEndAnswer, SessionEndHook,
    SessionEndInput, SessionHandle, SessionId, SessionJobs, SessionOps, SessionRef,
    SessionSurfaces, Sessions, SetAutoMerge, Sheet, SlashCommand, SlashCommandEntry, Spawned,
    StartAutoMerge, StatusContribution, StopAutoMerge, StopJob, StreamItem, SwitchTo, Switched,
    TextDelta, TransientPayload, TurnReason, Warning, WatchFrom, WireRequest,
};
use servo_agent_testkit::{MemoryBlobs, RecordingSink, text_reply, tool_call_reply};
use tokio::io::{
    AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _, BufReader, DuplexStream,
};
use tokio::net::{UnixListener, UnixStream};
use tokio::task::JoinHandle;

#[path = "connection/limits.rs"]
mod limits;
#[path = "connection/remote.rs"]
mod remote;
#[path = "connection/remote_agents.rs"]
mod remote_agents;
#[path = "connection/remote_commands.rs"]
mod remote_commands;
#[path = "connection/remote_interrupts.rs"]
mod remote_interrupts;
#[path = "connection/remote_order.rs"]
mod remote_order;
#[path = "connection/remote_permissions.rs"]
mod remote_permissions;
#[path = "connection/scripted.rs"]
mod scripted;

/// How long to wait for what should happen at once.
const PATIENCE: Duration = Duration::from_secs(20);

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n";

/// A model whose replies the test writes as they are read.
#[derive(Default)]
struct Model {
    asked: Mutex<Vec<UnboundedSender<Result<ModelDelta>>>>,
    seen: Mutex<Vec<ModelRequest>>,
    called: tokio::sync::Notify,
    /// Held by a test for as long as nobody has unlocked the model's key.
    key: tokio::sync::Mutex<()>,
}

impl Model {
    /// The reply to the `n`th request, once the session has made it.
    async fn reply(&self, n: usize) -> UnboundedSender<Result<ModelDelta>> {
        soon("the model is asked", async {
            loop {
                let called = self.called.notified();
                if let Some(reply) = self.asked.lock().unwrap().get(n) {
                    return reply.clone();
                }
                called.await;
            }
        })
        .await
    }

    /// Answer the `n`th request with `text` and end the reply.
    async fn say(&self, n: usize, text: &str) {
        let reply = self.reply(n).await;
        for delta in text_reply(text) {
            reply.unbounded_send(Ok(delta)).expect("the reply is read");
        }
        self.end(n);
    }

    /// Answer the `n`th request with a call that runs `command`.
    async fn run(&self, n: usize, command: &str) {
        let reply = self.reply(n).await;
        let arguments = serde_json::json!({"command": command, "description": "Do it"});
        for delta in tool_call_reply(&format!("call_{n}"), "bash", &arguments.to_string()) {
            reply.unbounded_send(Ok(delta)).expect("the reply is read");
        }
        self.end(n);
    }

    fn end(&self, n: usize) {
        self.asked.lock().unwrap()[n].close_channel();
    }

    /// Stream `pieces` of 16 KiB each into the `n`th reply, which goes on.
    async fn flood(&self, n: usize, pieces: u64) {
        let reply = self.reply(n).await;
        let piece = "x".repeat(16 * 1024);
        for _ in 0..pieces {
            reply
                .unbounded_send(Ok(ModelDelta::Text(TextDelta::new(piece.clone()))))
                .unwrap();
            tokio::task::yield_now().await;
        }
    }
}

#[async_trait]
impl Provider for Model {
    fn id(&self) -> &str {
        "test"
    }

    fn encode(&self, request: &ModelRequest) -> Result<WireRequest> {
        self.seen.lock().unwrap().push(request.clone());
        Ok(WireRequest::new(Vec::new()))
    }

    fn encoder_version(&self) -> u32 {
        1
    }

    async fn prepare(&self) -> Result<()> {
        drop(self.key.lock().await);
        Ok(())
    }

    async fn send(
        &self,
        _: WireRequest,
        _: tokio_util::sync::CancellationToken,
    ) -> Result<BoxStream<'static, Result<ModelDelta>>> {
        let (reply, read): (_, UnboundedReceiver<Result<ModelDelta>>) = unbounded();
        self.asked.lock().unwrap().push(reply);
        self.called.notify_waiters();
        Ok(read.boxed())
    }
}

/// What the host of the session knows about it besides its conversation.
struct Hosted {
    id: SessionId,
    cwd: PathBuf,
    jobs: Arc<Jobs>,
    names: Arc<Mutex<Vec<String>>>,
    /// The efforts its first model takes.
    efforts: Vec<String>,
    /// What says which model and effort it is on now.
    log: Arc<RecordingSink>,
    listing: Arc<tokio::sync::Mutex<()>>,
}

impl Hosted {
    fn newest<T>(&self, read: impl FnMut(EventPayload) -> Option<T>) -> Option<T> {
        self.log.payloads().into_iter().rev().find_map(read)
    }
}

impl SessionRef for Hosted {
    fn id(&self) -> SessionId {
        self.id.clone()
    }

    fn depth(&self) -> u8 {
        0
    }

    fn model(&self) -> String {
        self.newest(|payload| match payload {
            EventPayload::ModelChanged {
                provider, model, ..
            } => Some(format!("{provider}/{model}")),
            _ => None,
        })
        .unwrap_or_else(|| "test/test-model".to_owned())
    }

    fn reasoning(&self) -> ReasoningInfo {
        let effort = self.newest(|payload| match payload {
            EventPayload::ReasoningChanged { reasoning_effort } => Some(reasoning_effort),
            _ => None,
        });
        ReasoningInfo::default()
            .with_effort(effort.flatten().map(|effort| effort.to_string()))
            .with_supported(self.efforts.clone())
    }

    fn cwd(&self) -> Option<PathBuf> {
        Some(self.cwd.clone())
    }

    fn read_denied(&self) -> Option<Vec<PathBuf>> {
        Some(vec![self.cwd.join("secrets")])
    }

    fn sandbox(&self) -> Option<servo_agent_plugin_sdk::SandboxPosture> {
        Some(servo_agent_plugin_sdk::posture_of(
            &LocalExecutor::new(),
            true,
        ))
    }

    fn background(&self) -> Option<Arc<dyn BackgroundProcesses>> {
        Some(Arc::clone(&self.jobs) as Arc<dyn BackgroundProcesses>)
    }
}

#[async_trait]
impl SessionOps for Hosted {
    async fn spawn(&self, _: ChildSpec) -> Result<Spawned> {
        not_here()
    }

    async fn context(&self) -> Result<ContextInfo> {
        Ok(ContextInfo::default()
            .with_entries(vec![
                ContextEntry::new("msg_1", "assistant", 45)
                    .with_output_bytes(60)
                    .with_mcp_bytes(20),
            ])
            .with_last_input_tokens(Some(1234))
            .with_limit(Some(200_000)))
    }

    async fn rename(&self, title: &str) -> Result<()> {
        if title.is_empty() {
            return Err(Error::Invalid("a name has something in it".to_owned()));
        }
        self.names.lock().unwrap().push(title.to_owned());
        Ok(())
    }

    async fn agents(&self) -> Result<Vec<AgentInfo>> {
        let _held = self.listing.lock().await;
        Ok(Vec::new())
    }
}

/// Background jobs that are only names, which stopping them takes away.
#[derive(Default)]
struct Jobs(Mutex<Vec<String>>);

impl Jobs {
    fn run(&self, id: &str) {
        self.0.lock().unwrap().push(id.to_owned());
    }
}

#[async_trait]
impl BackgroundProcesses for Jobs {
    async fn start(&self, _: &str, _: &[String], _: &Path) -> Result<BackgroundStatus> {
        not_here()
    }

    async fn status(&self, _: &str) -> Option<BackgroundStatus> {
        None
    }

    async fn wait(&self, _: &str, _: Option<Duration>) -> Result<BackgroundStatus> {
        not_here()
    }

    async fn wake(&self, _: BackgroundWake) -> Result<()> {
        not_here()
    }

    fn set_wake_listener(&self, _: Option<BackgroundWakeListener>) {}

    async fn kill(&self, _: &str) -> Result<BackgroundStatus> {
        not_here()
    }

    async fn retry_reap(&self, _: &str) -> Result<BackgroundStatus> {
        not_here()
    }

    fn active_ids(&self) -> Vec<String> {
        self.0.lock().unwrap().clone()
    }

    fn unverified(&self) -> Vec<BackgroundUnverified> {
        Vec::new()
    }

    async fn stop_all(&self) -> Result<()> {
        self.0.lock().unwrap().clear();
        Ok(())
    }

    fn set_log_cap(&self, _: u64) {}
}

/// What a host knows about the one session it opened.
struct Owner {
    closer: Closer,
    /// A session that loads its plugins again can have others.
    commands: Mutex<Vec<Arc<SlashCommandEntry>>>,
    adornments: Vec<Arc<dyn PromptAdornment>>,
    statuses: Vec<Arc<dyn StatusContribution>>,
    auto_merge: Option<Arc<dyn AutoMerge>>,
    known_jobs: Option<Arc<dyn SessionJobs>>,
    known_workflows: Option<Arc<dyn servo_agent_plugin_sdk::SessionWorkflows>>,
    widgets: Option<Arc<dyn servo_agent_plugin_sdk::Widgets>>,
}

impl Owner {
    fn frontend(self: &Arc<Self>) -> FrontendHost {
        FrontendHost::new(Arc::clone(self) as Arc<dyn Sessions>)
            .with_surfaces(Arc::clone(self) as Arc<dyn SessionSurfaces>)
    }
}

fn not_here<T>() -> Result<T> {
    Err(Error::Invalid("this host has one session".to_owned()))
}

#[async_trait]
impl Sessions for Owner {
    async fn create(&self, _: CreateOpts) -> Result<Opened> {
        not_here()
    }

    async fn resume(&self, _: ResumeOpts) -> Result<Opened> {
        not_here()
    }

    async fn list(&self, _: ListFilter) -> Result<Listing> {
        not_here()
    }

    async fn fork(&self, _: ForkOpts) -> Result<Forked> {
        not_here()
    }

    async fn close(&self, _: Arc<dyn SessionHandle>, reason: EndReason) -> Result<()> {
        self.closer.close(reason).await
    }
}

impl SessionSurfaces for Owner {
    fn presentation(&self, _: &Path) -> Presentation {
        Presentation::default()
    }

    fn slash_commands(&self, _: &Arc<dyn SessionHandle>) -> Option<Vec<Arc<SlashCommandEntry>>> {
        Some(self.commands.lock().unwrap().clone())
    }

    fn prompt_adornments(
        &self,
        _: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<dyn PromptAdornment>>> {
        Some(self.adornments.clone())
    }

    fn statuses(&self, _: &Arc<dyn SessionHandle>) -> Option<Vec<Arc<dyn StatusContribution>>> {
        Some(self.statuses.clone())
    }

    fn auto_merge(&self, _: &Arc<dyn SessionHandle>) -> Option<Arc<dyn AutoMerge>> {
        self.auto_merge.clone()
    }

    fn jobs(&self, _: &Arc<dyn SessionHandle>) -> Option<Arc<dyn SessionJobs>> {
        self.known_jobs.clone()
    }

    fn workflows(
        &self,
        _: &Arc<dyn SessionHandle>,
    ) -> Option<Arc<dyn servo_agent_plugin_sdk::SessionWorkflows>> {
        self.known_workflows.clone()
    }

    fn widgets(
        &self,
        _: &Arc<dyn SessionHandle>,
    ) -> Option<Arc<dyn servo_agent_plugin_sdk::Widgets>> {
        self.widgets.clone()
    }
}

/// The log of a session on a disk that a test can fill.
struct Disk {
    log: Arc<RecordingSink>,
    full: Arc<AtomicBool>,
}

impl EventSink for Disk {
    fn write(&self, event: Event) -> std::io::Result<()> {
        if self.full.load(Ordering::SeqCst) {
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        self.log.write(event)
    }
}

/// A session, and the host's end of any number of connections to it.
#[derive(Clone)]
struct Host {
    cwd: Folder,
    server: Server,
    model: Arc<Model>,
    sink: Arc<RecordingSink>,
    /// Set by a test when nothing more fits in the log.
    disk_full: Arc<AtomicBool>,
    session: Arc<dyn SessionHandle>,
    blobs: Arc<MemoryBlobs>,
    jobs: Arc<Jobs>,
    /// What it was called, one after the other.
    names: Arc<Mutex<Vec<String>>>,
    /// Held by a test for as long as the agents cannot be listed.
    listing: Arc<tokio::sync::Mutex<()>>,
    owner: Arc<Owner>,
    tree: servo_agent_core::Tree,
}

#[derive(Default)]
struct Contributed {
    /// What the session is called, when a test has two.
    id: Option<&'static str>,
    /// The session it takes the place of.
    first: Option<servo_agent_core::FirstNames>,
    /// The log to open the session from, and the files it cites.
    stored: (Vec<Event>, Arc<MemoryBlobs>),
    reasoning: servo_agent_core::ReasoningProfile,
    providers: Option<Arc<dyn servo_agent_core::Providers>>,
    hooks: Vec<RegisteredHook>,
    commands: Vec<Arc<SlashCommandEntry>>,
    adornments: Vec<Arc<dyn PromptAdornment>>,
    statuses: Vec<Arc<dyn StatusContribution>>,
    name_sources: Vec<Arc<dyn servo_agent_plugin_sdk::NameSource>>,
    /// What decides the commands, for a session whose owner is asked.
    permissions: Option<PermissionsConfig>,
    config: Option<Arc<dyn ConfigAdmin>>,
    /// Who compares the files.
    changes: servo_agent_core::ChangeSources,
    accounts: servo_agent_core::SpendingSources,
    /// The MCP servers of its clients, for a host that takes any.
    given: Option<servo_agent_plugin_sdk::GivenServers>,
    /// The browser that a client can offer, for a host that takes one.
    browser: Option<servo_agent_plugin_sdk::BrowserLink>,
    /// What looks after its pull requests.
    auto_merge: Option<Arc<dyn AutoMerge>>,
    /// What knows its background jobs.
    known_jobs: Option<Arc<dyn SessionJobs>>,
    known_workflows: Option<Arc<dyn servo_agent_plugin_sdk::SessionWorkflows>>,
    /// What runs the owner's widgets.
    widgets: Option<Arc<dyn servo_agent_plugin_sdk::Widgets>>,
}

impl Host {
    fn start() -> Self {
        Self::with(Contributed::default())
    }

    /// A host whose one slash command does `run`.
    fn doing(command: Doing) -> Self {
        Self::with(Contributed {
            commands: vec![Arc::new(SlashCommandEntry::ordinary(Arc::new(command)))],
            ..Contributed::default()
        })
    }

    fn with(contributed: Contributed) -> Self {
        let cwd = tempdir();
        let sink = RecordingSink::new();
        let model = Arc::new(Model::default());
        let (log, blobs) = contributed.stored;
        let mut settings = settings(&cwd);
        settings.blobs = Some(Arc::clone(&blobs) as _);
        if let Some(id) = contributed.id {
            settings.session_id = id.into();
        }
        let efforts = contributed.reasoning.supported.clone();
        settings.reasoning = contributed.reasoning;
        settings.providers = contributed.providers;
        settings.hooks = contributed.hooks;
        let patient = ("slow".to_owned(), Duration::from_secs(60));
        settings.hook_timeouts = [patient].into();
        let disk_full = Arc::<AtomicBool>::default();
        let disk = Disk {
            log: Arc::clone(&sink),
            full: Arc::clone(&disk_full),
        };
        let fanout = Fanout::new(
            Arc::new(disk),
            Arc::new(DiscardEvents),
            FANOUT_CAPACITY,
            log.clone(),
        );
        let prompt = prompt(&cwd);
        let provider = Arc::clone(&model) as Arc<dyn Provider>;
        let shell = shell(&cwd);
        let emitter = Emitter::with_clock(Arc::clone(&fanout) as Arc<dyn EventSink>, || {
            "1970-01-01T00:00:00.000Z".to_owned()
        });
        let id = settings.session_id.clone();
        let mut session = if log.is_empty() {
            Session::start(settings, prompt, provider, shell, emitter)
        } else {
            let stored = StoredLog::from_slice(&log);
            let found = ResumeFindings::default();
            Session::resume(settings, prompt, provider, shell, emitter, &stored, found)
        };
        let mut place = servo_agent_core::Place::default();
        place.tree = servo_agent_core::Tree::new();
        let tree = place.tree.clone();
        session.join(place);
        let jobs = Arc::new(Jobs::default());
        let names = Arc::<Mutex<Vec<String>>>::default();
        let listing = Arc::<tokio::sync::Mutex<()>>::default();
        let hosted = Arc::new(Hosted {
            id,
            cwd: cwd.to_path_buf(),
            jobs: Arc::clone(&jobs),
            names: Arc::clone(&names),
            efforts: efforts.iter().map(ToString::to_string).collect(),
            log: Arc::clone(&sink),
            listing: Arc::clone(&listing),
        });
        session.share_context(&servo_agent_core::SharedContext::default());
        session.share_change_sources(&contributed.changes);
        session.share_spending_sources(&contributed.accounts);
        session.set_slash_commands(contributed.commands.clone());
        session.set_name_sources(contributed.name_sources);
        if let Some(first) = contributed.first {
            session.set_first_names(first);
        }
        if let Some(permissions) = &contributed.permissions {
            session.set_permissions(Arc::new(Permissions::new(permissions)));
            session.set_approvals(ApprovalReport::new(ApprovalPolicy::Never).with_asks(true));
        }
        let started = servo_agent_core::start(session, hosted, Children::new(), fanout);
        let attached = started.closer.attached_env();
        let owner = Arc::new(Owner {
            closer: started.closer,
            commands: Mutex::new(contributed.commands),
            adornments: contributed.adornments,
            statuses: contributed.statuses,
            auto_merge: contributed.auto_merge,
            known_jobs: contributed.known_jobs,
            known_workflows: contributed.known_workflows,
            widgets: contributed.widgets,
        });
        let mut frontend = owner.frontend();
        if let Some(config) = contributed.config {
            frontend = frontend.with_config(config);
        }
        if let Some(given) = contributed.given {
            frontend = frontend.with_given_servers(given);
        }
        if let Some(browser) = contributed.browser {
            frontend = frontend.with_browser(browser);
        }
        Self {
            cwd,
            server: Server::new(Arc::clone(&started.session), frontend, "1.2.3")
                .lending(attached)
                .closed_by(owner.closer.clone()),
            model,
            sink,
            disk_full,
            session: started.session,
            blobs,
            jobs,
            names,
            listing,
            owner,
            tree,
        }
    }

    /// Have something here that keeps the session to its limits.
    fn kept_to_limits(&self) {
        let (cap, prices) = (
            servo_agent_plugin_sdk::SpendCap::default(),
            servo_agent_plugin_sdk::PriceTable::new(),
        );
        self.tree.configure(&self.session.id(), cap, prices);
    }

    /// The host's end of a new connection, and the stream a client holds.
    fn accept(&self) -> (DuplexStream, JoinHandle<Left>) {
        let (near, far) = tokio::io::duplex(64 * 1024);
        let server = self.server.clone();
        (near, tokio::spawn(async move { server.attach(far).await }))
    }

    async fn join(&self) -> Surface {
        let (stream, left) = self.accept();
        let hello = Hello::new(ClientKind::Surface, "1.2.3");
        let connected = Client::over(stream, hello).await.expect("it is greeted");
        let Connected::Ready {
            client,
            welcome,
            from_host,
        } = connected
        else {
            panic!("both ends are this build");
        };
        Surface {
            client,
            welcome,
            from_host,
            left,
            state: State::default(),
        }
    }

    /// The committed events the log holds, by `seq`.
    fn logged(&self) -> Vec<u64> {
        self.sink
            .committed()
            .iter()
            .filter_map(Event::seq)
            .collect()
    }
}

/// One client, with what it was told so far.
struct Surface {
    client: Client,
    welcome: Welcome,
    from_host: FromHost,
    left: JoinHandle<Left>,
    state: State,
}

impl Surface {
    /// The next thing the host says that is not only about what surrounds the
    /// conversation, which is kept in `state`.
    async fn next(&mut self) -> Option<HostSaid> {
        soon("the host says something", async {
            loop {
                match self.from_host.next().await {
                    Some(HostSaid::State(change)) => self.state.merge(*change),
                    said => return said,
                }
            }
        })
        .await
    }

    async fn event(&mut self) -> Event {
        match self.next().await {
            Some(HostSaid::Event(StreamItem::Event { event, .. })) => *event,
            other => panic!("not an event: {other:?}"),
        }
    }

    /// Read events up to the end of a turn.
    async fn turn(&mut self) -> Vec<Event> {
        let mut seen = Vec::new();
        loop {
            let event = self.event().await;
            let over = matches!(event.payload, EventPayload::TurnFinished { .. });
            seen.push(event);
            if over {
                return seen;
            }
        }
    }

    /// Read what the host says until its state is as `wanted`.
    async fn until(&mut self, wanted: impl Fn(&State) -> bool) {
        soon("the state is told", async {
            while !wanted(&self.state) {
                match self.from_host.next().await {
                    Some(HostSaid::State(change)) => self.state.merge(*change),
                    Some(_) => {}
                    None => panic!("the host is gone: {:?}", self.state),
                }
            }
        })
        .await;
    }

    fn phase(state: &State) -> Option<Phase> {
        state.activity.as_ref().map(|told| told.phase)
    }

    async fn open(&self) -> Moment {
        self.client.call(Open::default()).await.expect("it opens")
    }

    async fn send(&self, text: &str) {
        self.client
            .call(SendInput::new(text))
            .await
            .expect("the message is taken");
    }

    /// Start `/do`, and leave its ending to be awaited.
    fn run(&self) -> JoinHandle<Result<SlashOutcome>> {
        let client = self.client.clone();
        tokio::spawn(async move {
            let ended = client.call(RunSlash::new("do", "it well")).await?;
            Ok(ended.outcome)
        })
    }
}

async fn soon<T>(what: &str, work: impl Future<Output = T>) -> T {
    tokio::time::timeout(PATIENCE, work)
        .await
        .unwrap_or_else(|_| panic!("{what}: nothing happened"))
}

/// A folder of a test's own, which goes with the last that holds it.
#[derive(Clone, Debug)]
struct Folder(Arc<Made>);

#[derive(Debug)]
struct Made(PathBuf);

impl std::ops::Deref for Folder {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0.0
    }
}

impl Drop for Made {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn tempdir() -> Folder {
    static NAMED: AtomicU32 = AtomicU32::new(0);
    loop {
        let path = std::env::temp_dir().join(format!(
            "servo-connection-{}-{}",
            std::process::id(),
            NAMED.fetch_add(1, Ordering::Relaxed)
        ));
        // An earlier process can have had this number, and its files are still there.
        match std::fs::create_dir(&path) {
            Ok(()) => return Folder(Arc::new(Made(path))),
            Err(error) => assert_eq!(error.kind(), std::io::ErrorKind::AlreadyExists, "{path:?}"),
        }
    }
}

/// Runs commands in `cwd` on the screen of the host's process, for want of another.
fn shell(cwd: &Path) -> Shell {
    let mut settings = ShellSettings::new(cwd);
    settings.env_allow.push("DISPLAY".to_owned());
    let own = std::env::vars_os()
        .filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)))
        .filter(|(name, _)| name != "DISPLAY");
    let own = own.chain([("DISPLAY".to_owned(), "the host's".to_owned())]);
    Shell::with_env(Arc::new(LocalExecutor::new()), settings, own)
}

fn settings(cwd: &Path) -> SessionSettings {
    SessionSettings {
        session_id: "sess_connection".into(),
        parent_id: None,
        depth: 0,
        automation: None,
        purpose: None,
        handed_off_from: None,
        source: None,
        cwd: cwd.display().to_string(),
        model: "test-model".to_owned(),
        provider: "test".to_owned(),
        api: "chat_completions".to_owned(),
        executor: "none".to_owned(),
        servo_version: "0.0.0".to_owned(),
        plugins: Vec::new(),
        params: serde_json::Map::new(),
        reasoning: servo_agent_core::ReasoningProfile::default(),
        reasoning_effort: None,
        providers: None,
        retry: RetryPolicy::immediate(),
        blobs: Some(Arc::new(MemoryBlobs::default())),
        dispatcher: None,
        hooks: Vec::new(),
        hook_timeouts: std::collections::BTreeMap::new(),
        session_dir: None,
    }
}

fn prompt(cwd: &Path) -> Prompt {
    futures::FutureExt::now_or_never(render(
        &PromptEnv::new("linux", "x86_64", cwd.display().to_string()),
        &servo_agent_plugin_sdk::Contributions::default(),
        &[],
        SYSTEM_PROMPT_WARN_LIMIT,
    ))
    .expect("a prompt with nothing to wait for renders at once")
}

fn seqs(events: &[Event]) -> Vec<u64> {
    events.iter().filter_map(Event::seq).collect()
}

/// The reply text the pieces in `events` add up to.
fn pieces(events: &[Event]) -> String {
    events
        .iter()
        .filter_map(|event| match &event.payload {
            EventPayload::Transient(TransientPayload::ModelDelta { text, .. }) => text.as_deref(),
            _ => None,
        })
        .collect()
}

fn queue(event: &Event) -> Option<Vec<String>> {
    match &event.payload {
        EventPayload::Transient(TransientPayload::QueueChanged { queue, .. }) => Some(texts(queue)),
        _ => None,
    }
}

fn texts(queue: &[QueuedInput]) -> Vec<String> {
    queue.iter().map(|waits| waits.text.clone()).collect()
}

fn invalid<T: std::fmt::Debug>(answer: Result<T>, says: &str) {
    match answer {
        Err(Error::Invalid(problem)) => assert!(problem.contains(says), "{problem}"),
        other => panic!("expected a refusal that says {says:?}: {other:?}"),
    }
}

// Driving a session.

#[tokio::test]
async fn a_whole_session_runs_over_the_connection() {
    let host = Host::start();
    let mut surface = host.join().await;
    assert_eq!(surface.welcome.version, "1.2.3");
    assert_eq!(surface.welcome.session_id, host.session.id());
    assert!(!surface.welcome.running.turn);

    let moment = surface.open().await;
    assert_eq!(moment, Moment::default(), "nothing has happened yet");
    surface.until(|state| state.session.is_some()).await;
    let first = surface.state.clone();
    assert_eq!(first.model.expect("told").name, host.session.model());
    assert_eq!(Surface::phase(&surface.state), Some(Phase::Idle));

    surface.send("hello").await;
    host.model.say(0, "hello yourself").await;
    let turn = surface.turn().await;
    assert_eq!(seqs(&turn), host.logged(), "every committed event, once");
    assert_eq!(pieces(&turn), "hello yourself");
    surface
        .until(|state| {
            matches!(
                &state.activity,
                Some(ActivityState { phase: Phase::Idle, last_turn: Some(last), .. })
                    if last.reason == TurnReason::Completed
            )
        })
        .await;
    let title = surface
        .state
        .session
        .as_ref()
        .and_then(|told| told.title.clone());
    assert_eq!(title.as_deref(), Some("hello"));

    let shell = surface
        .client
        .call(RunShell::new("printf mine"))
        .await
        .expect("the session is idle");
    loop {
        if let EventPayload::ShellFinished {
            shell_id, outcome, ..
        } = surface.event().await.payload
        {
            assert_eq!(
                (shell_id, outcome.output_inline.as_str()),
                (shell.shell_id, "mine")
            );
            break;
        }
    }

    surface
        .client
        .call(Stop::default())
        .await
        .expect("it stops");
    surface
        .until(|state| Surface::phase(state) == Some(Phase::Ended))
        .await;
    assert!(surface.next().await.is_none(), "and nothing follows");
    assert_eq!(surface.left.await.unwrap(), Left::Ended);
    assert!(host.session.activity().ended);
}

#[tokio::test]
async fn a_client_that_leaves_ends_nothing_and_finds_the_session_where_it_is() {
    let host = Host::start();
    let mut surface = host.join().await;
    surface.open().await;
    surface.send("go").await;
    let reply = host.model.reply(0).await;
    reply
        .unbounded_send(Ok(ModelDelta::Text(TextDelta::new("one "))))
        .unwrap();
    let mut seen = Vec::new();
    while pieces(&seen) != "one " {
        seen.push(surface.event().await);
    }
    let position = *seqs(&seen).last().expect("the turn started");
    surface
        .client
        .call(Leave::default())
        .await
        .expect("it leaves");
    assert_eq!(surface.left.await.unwrap(), Left::Deliberately);

    // What the session says while nobody is there.
    reply
        .unbounded_send(Ok(ModelDelta::Text(TextDelta::new("two "))))
        .unwrap();
    let mut back = host.join().await;
    assert!(back.welcome.running.turn);
    let moment = back
        .client
        .call(Open::default().with_after(Some(position)))
        .await
        .expect("the session goes on");
    assert_eq!(moment.page.events, [], "nothing was committed meanwhile");
    assert_eq!(moment.position, position);
    // The piece may still be on its way from the model when the client joins.
    let mut so_far = moment.live;
    while pieces(&so_far) != "one two " {
        so_far.push(back.event().await);
    }
    for delta in text_reply("three") {
        reply.unbounded_send(Ok(delta)).unwrap();
    }
    host.model.end(0);
    so_far.extend(back.turn().await);
    assert_eq!(pieces(&so_far), "one two three");
    seen.extend(so_far.into_iter().filter(|event| event.seq().is_some()));
    assert_eq!(seqs(&seen), host.logged(), "no gap, and nothing twice");
}

#[tokio::test]
async fn a_connection_that_drops_is_a_lost_client() {
    let host = Host::start();
    let surface = host.join().await;
    let Surface {
        client,
        from_host,
        left,
        ..
    } = surface;
    drop((client, from_host));
    assert_eq!(left.await.unwrap(), Left::Lost);
    assert!(!host.session.activity().ended);
}

#[tokio::test]
async fn a_host_that_is_lost_never_says_the_session_ended() {
    let host = Host::start();
    let mut surface = host.join().await;
    surface.open().await;
    surface.left.abort();
    assert!(surface.next().await.is_none());
    assert_ne!(Surface::phase(&surface.state), Some(Phase::Ended));
    let refused = surface.client.call(Open::default()).await;
    assert!(matches!(refused, Err(Error::Other(_))), "{refused:?}");
}

#[tokio::test]
async fn an_interrupt_stops_the_turn_and_an_idle_session_is_unchanged() {
    let host = Host::start();
    let mut surface = host.join().await;
    surface.open().await;
    let interrupt = || surface.client.call(Interrupt::default().with_jobs(true));
    interrupt().await.expect("idle is no error");
    assert!(host.logged().is_empty());
    surface.send("go").await;
    host.model.reply(0).await;
    interrupt().await.expect("it stops");
    let turn = surface.turn().await;
    assert!(matches!(
        turn.last().unwrap().payload,
        EventPayload::TurnFinished {
            reason: TurnReason::Interrupted,
            ..
        }
    ));
}

#[tokio::test]
async fn older_pages_are_read_back_to_the_start() {
    let host = Host::start();
    let mut surface = host.join().await;
    surface.open().await;
    for turn in 0..4 {
        surface.send("again").await;
        host.model.say(turn, "yes").await;
        surface.turn().await;
    }
    let newest = surface
        .client
        .call(Open::default().with_limit(Some(3)))
        .await
        .expect("it opens again")
        .page;
    let mut pages = vec![seqs(&newest.events)];
    let mut more = newest.more;
    while more {
        let page = surface
            .client
            .call(History::new(pages.last().unwrap()[0]).with_limit(Some(3)))
            .await
            .expect("a page");
        more = page.more;
        pages.push(seqs(&page.events));
    }
    assert!(pages.len() > 2, "each page is part of the log: {pages:?}");
    pages.reverse();
    assert_eq!(pages.concat(), host.logged());
}

#[tokio::test]
async fn a_position_the_session_never_had_is_refused() {
    let host = Host::start();
    let mut surface = host.join().await;
    surface.open().await;
    let open = Open::default().with_after(Some(9));
    invalid(surface.client.call(open).await, "last event");
    surface.send("go").await;
    assert!(
        surface.event().await.seq().is_some(),
        "the events it already had go on"
    );
}

#[tokio::test]
async fn opening_again_starts_over_from_the_new_moment() {
    let host = Host::start();
    let mut surface = host.join().await;
    surface.open().await;
    surface.send("one").await;
    host.model.say(0, "yes").await;
    soon("the turn ends", host.session.wait_idle())
        .await
        .unwrap();
    let again = surface.open().await;
    assert_eq!(seqs(&again.page.events), host.logged());
    // What the first one gave is still to be read, and then only what is new.
    while surface.event().await.seq() != Some(again.position) {}
    surface.send("two").await;
    host.model.say(1, "yes").await;
    assert_eq!(seqs(&surface.turn().await)[0], again.position + 1);
}

#[tokio::test]
async fn the_session_refuses_over_the_connection_what_it_refuses_in_process() {
    let host = Host::with(Contributed {
        reasoning: servo_agent_core::ReasoningProfile {
            efforts_source: Some(servo_agent_core::FactSource::Declared),
            ..Default::default()
        },
        ..Contributed::default()
    });
    let surface = host.join().await;
    let client = &surface.client;
    invalid(client.call(RunShell::new("  ")).await, "no command");
    let stale = Answer::Approval {
        approval_id: ApprovalId::new("apr_9"),
        decision: ApprovalDecision::AllowOnce,
    };
    invalid(client.call(stale).await, "no approval apr_9 is pending");
    let stale = Answer::Question {
        question_id: QuestionId::new("q_9"),
        reply: QuestionReply::Declined,
    };
    invalid(client.call(stale).await, "no question q_9 is pending");
    let effort = client.call(Set::Effort(Some("high".to_owned()))).await;
    invalid(effort, "declares no reasoning levels");
    assert!(client.call(Set::Model("no/such".to_owned())).await.is_err());
    assert!(client.call(Set::Name(String::new())).await.is_err());
    assert!(client.call(Reload::default()).await.is_err());
    client
        .call(Set::Effort(None))
        .await
        .expect("the default is always there");
    let unlogged = client.call(ReadData::Request { seq: 1 }).await;
    invalid(unlogged, "keeps no log");
}

#[tokio::test]
async fn the_prompt_is_read_with_the_tools_that_go_with_it() {
    let host = Host::start();
    let surface = host.join().await;
    let answer = surface.client.call(ReadData::Prompt).await.expect("told");
    let Data::Prompt { report } = answer else {
        panic!("the prompt was asked for: {answer:?}");
    };
    assert_eq!(report, host.session.system_prompt().await.unwrap());
    assert_eq!(report.definitions[0].function.name, "bash");
    assert!(!report.contributions.is_empty() && !report.text.is_empty());
}

// Messages, their files, and the queue.

#[tokio::test]
async fn one_client_takes_back_what_another_queued() {
    let host = Host::start();
    let (mut one, mut two) = (host.join().await, host.join().await);
    one.open().await;
    two.open().await;
    one.send("first").await;
    host.model.reply(0).await;
    let file = one
        .client
        .call(Attach::new("a.png", STANDARD.encode(PNG)))
        .await
        .expect("a picture");
    let queued = one
        .client
        .call(SendInput::new("second").with_attachments(vec![file.attachment_id.clone()]))
        .await
        .expect("it is queued");
    for surface in [&mut one, &mut two] {
        let listed = loop {
            if let EventPayload::Transient(TransientPayload::QueueChanged { queue, .. }) =
                surface.event().await.payload
            {
                break queue;
            }
        };
        assert_eq!(texts(&listed), ["second"]);
        assert_eq!(listed[0].turn_id, queued.turn_id);
        assert_eq!(listed[0].attachments, ["a.png"]);
        assert_eq!(listed[0].id, QueueId::new("queue_2"));
    }
    let taken = two
        .client
        .call(TakeQueued::new(QueueId::new("queue_2")))
        .await
        .expect("nobody read it");
    assert_eq!(taken.message.text, "second");
    assert_eq!(taken.attachments[0].name, "a.png");
    for surface in [&mut one, &mut two] {
        loop {
            if let Some(listed) = queue(&surface.event().await) {
                assert!(listed.is_empty());
                break;
            }
        }
    }
    let again = one
        .client
        .call(TakeQueued::new(QueueId::new("queue_2")))
        .await;
    invalid(again, "no longer waiting");

    // The file is the second client's now, and goes out with what it sends next.
    let edited = SteerInput::new("edited")
        .with_attachments(vec![taken.attachments[0].attachment_id.clone()]);
    let steered = two.client.call(edited).await.expect("the turn takes it");
    assert_eq!(steered.delivery, DeliveryKind::Steered);
}

/// A host whose session was left with two messages that waited, `queue_2` with a picture
/// and `queue_3`: the host before it was killed.
async fn left_with_messages() -> Host {
    let host = Host::start();
    let surface = host.join().await;
    surface.send("first").await;
    host.model.reply(0).await;
    let file = surface
        .client
        .call(Attach::new("a.png", STANDARD.encode(PNG)))
        .await
        .expect("a picture");
    let second = SendInput::new("second").with_attachments(vec![file.attachment_id]);
    surface.client.call(second).await.expect("it is queued");
    surface.send("third").await;

    Host::with(Contributed {
        stored: (host.sink.committed(), Arc::clone(&host.blobs)),
        ..Contributed::default()
    })
}

#[tokio::test]
async fn a_client_finds_what_was_not_sent_and_takes_it_back_with_its_file() {
    let host = left_with_messages().await;
    let (mut one, two) = (host.join().await, host.join().await);
    two.open().await;
    let moment = one.open().await;
    let unsent = moment.unsent.iter();
    let unsent = unsent.map(|left| (left.id.as_str(), left.text.as_str(), left.attachments.len()));
    assert_eq!(
        unsent.collect::<Vec<_>>(),
        [("queue_2", "second", 1), ("queue_3", "third", 0)]
    );
    assert_eq!(moment.unsent[0].attachments, ["a.png"]);
    assert!(moment.queue.is_empty(), "it is not going to be sent");

    let take = || TakeQueued::new(QueueId::new("queue_2"));
    let mut taken = two.client.call(take()).await.expect("nobody decided");
    assert_eq!(taken.message.text, "second");
    let file = taken.attachments.remove(0);
    assert_eq!(file.name, "a.png");
    let left = loop {
        if let EventPayload::Transient(TransientPayload::QueueChanged { queue, unsent }) =
            one.event().await.payload
        {
            assert!(queue.is_empty());
            break unsent;
        }
    };
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].text, "third");
    invalid(one.client.call(take()).await, "no longer waiting");

    // The file goes out with what that client sends next, which is all that is sent.
    let edited = SendInput::new("edited").with_attachments(vec![file.attachment_id]);
    two.client.call(edited).await.expect("it is taken");
    host.model.reply(0).await;
    let asked = format!("{:?}", host.model.seen.lock().unwrap()[0].messages);
    assert!(
        asked.contains("edited") && asked.contains("a.png"),
        "{asked}"
    );
    assert!(
        !asked.contains("second") && !asked.contains("third"),
        "{asked}"
    );
}

/// The client is told that its message is safe, so the log has it before its turn does,
/// even with nothing in its way. It does not wait, so it is not listed.
#[tokio::test]
async fn a_message_from_a_client_is_in_the_log_before_its_turn_starts() {
    let host = Host::start();
    let mut surface = host.join().await;
    surface.open().await;
    surface.send("first").await;
    host.model.say(0, "one").await;
    let mut events = surface.turn().await;
    host.session.wait_idle().await.expect("the turn is over");
    let steer = SteerInput::new("second");
    surface.client.call(steer).await.expect("it is taken");
    host.model.say(1, "two").await;
    events.extend(surface.turn().await);
    let asked = events.iter().filter_map(|event| match &event.payload {
        EventPayload::MessageQueued {
            queue_id,
            text,
            steering,
            ..
        } => {
            assert!(!steering, "there was no turn to steer");
            Some(format!("{queue_id} queued: {text}"))
        }
        EventPayload::UserMessage { queue_id, .. } => {
            let id = queue_id.as_ref().expect("the queued message is named");
            Some(format!("{id} read"))
        }
        _ => None,
    });
    assert_eq!(
        asked.collect::<Vec<_>>(),
        [
            "queue_1 queued: first",
            "queue_1 read",
            "queue_2 queued: second",
            "queue_2 read",
        ]
    );
    assert_eq!(events.iter().find_map(queue), None);
}

/// The keychain can stand at its prompt for minutes. The session answers everything else
/// meanwhile, and an interrupt reaches every message that was sent before it.
#[tokio::test]
async fn messages_that_wait_for_the_key_hold_up_nothing_and_are_given_back() {
    let host = Host::start();
    let mut surface = host.join().await;
    surface.open().await;
    let client = surface.client.clone();
    let look = async || {
        let file = client.call(Attach::new("a.png", STANDARD.encode(PNG)));
        let file = file.await.expect("a picture").attachment_id;
        SendInput::new("look at this").with_attachments(vec![file])
    };
    let locked = host.model.key.lock().await;
    let first = {
        let (client, look) = (client.clone(), look().await);
        tokio::spawn(async move { client.call(look).await.map(drop) })
    };
    surface
        .until(|state| Surface::phase(state) == Some(Phase::Working))
        .await;
    let second = {
        let client = client.clone();
        tokio::spawn(async move { client.call(SteerInput::new("fix it")).await.map(drop) })
    };
    let asked = async {
        let page = client.call(History::new(1)).await.expect("it is read");
        assert!(page.events.is_empty(), "nothing is written down yet");
        let gone = TakeQueued::new(QueueId::new("queue_9"));
        invalid(client.call(gone).await, "no longer waiting");
        let stale = Answer::Question {
            question_id: QuestionId::new("q_9"),
            reply: QuestionReply::Declined,
        };
        invalid(client.call(stale).await, "no question q_9 is pending");
        invalid(client.call(RunShell::new("true")).await, "busy");
        client.call(Interrupt::default()).await.expect("it stops");
    };
    soon("the session answers", asked).await;
    for sent in [first, second] {
        let given_back = soon("the message is given back", sent).await.unwrap();
        let why = given_back.expect_err("it is not sent").to_string();
        assert!(why.contains("not sent"), "{why}");
    }
    surface
        .until(|state| Surface::phase(state) == Some(Phase::Idle))
        .await;
    assert!(host.logged().is_empty());

    drop(locked);
    client.call(look().await).await.expect("it is sent again");
    host.model.say(0, "nice").await;
    surface.turn().await;
    assert_eq!(host.model.seen.lock().unwrap().len(), 1);
}

/// Keeping a file takes a moment, which does not let the next message past it.
#[tokio::test]
async fn messages_are_taken_in_the_order_they_are_sent_whatever_goes_with_them() {
    let host = Host::start();
    let mut surface = host.join().await;
    surface.open().await;
    surface.send("go").await;
    host.model.reply(0).await;
    let mut picture = PNG.to_vec();
    picture.resize(4 * 1024 * 1024, 0);
    let file = surface
        .client
        .call(Attach::new("a.png", STANDARD.encode(picture)))
        .await
        .expect("a picture");
    let look = SteerInput::new("look at this").with_attachments(vec![file.attachment_id]);
    let (first, second, third) = tokio::join!(
        surface.client.call(look),
        surface.client.call(SteerInput::new("now fix it")),
        surface.client.call(SendInput::new("and later")),
    );
    first.expect("it is taken");
    second.expect("so is this");
    third.expect("and this");
    let listed = loop {
        if let Some(listed) = queue(&surface.event().await)
            && listed.len() == 3
        {
            break listed;
        }
    };
    assert_eq!(listed, ["look at this", "now fix it", "and later"]);
}

#[tokio::test]
async fn a_file_is_refused_when_it_is_uploaded() {
    let host = Host::start();
    let surface = host.join().await;
    let client = &surface.client;
    invalid(
        client
            .call(Attach::new("a.txt", STANDARD.encode("words")))
            .await,
        "a.txt is not",
    );
    invalid(client.call(Attach::new("a.png", "%%")).await, "base64");
    let unknown = SendInput::new("look").with_attachments(vec![AttachmentId::new("file_7")]);
    invalid(client.call(unknown).await, "no file file_7");
    assert!(host.logged().is_empty(), "a refused message starts nothing");
}

/// Give the host a picture, and say what it is called there.
async fn uploaded(surface: &Surface) -> AttachmentId {
    let file = Attach::new("a.png", STANDARD.encode(PNG));
    let staged = surface.client.call(file).await;
    staged.expect("a picture").attachment_id
}

#[tokio::test]
async fn a_file_is_kept_until_a_message_names_it() {
    let host = Host::start();
    let mut surface = host.join().await;
    surface.open().await;
    let (file, other) = (uploaded(&surface).await, uploaded(&surface).await);
    let look = |file: &AttachmentId| SendInput::new("look").with_attachments(vec![file.clone()]);
    surface.client.call(look(&file)).await.expect("it is taken");
    host.model.say(0, "nice").await;
    surface.turn().await;
    let content = host.model.seen.lock().unwrap()[0].messages[0].clone();
    assert!(format!("{content:?}").contains("a.png"), "{content:?}");
    invalid(surface.client.call(look(&file)).await, file.as_str());
    let taken = surface.client.call(look(&other)).await;
    taken.expect("the other one is still there");
}

/// A client learns what the host made of a file, and can have it let go of. Doing so again, or
/// for one that a message took, is no error: the client cannot know which was first.
#[tokio::test]
async fn a_file_is_described_and_let_go_of_when_it_is_not_wanted() {
    let host = Host::start();
    let surface = host.join().await;
    let file = Attach::new("a.png", STANDARD.encode(PNG));
    let staged = surface.client.call(file).await.expect("a picture");
    assert_eq!(staged.kind, "image/png");
    assert_eq!(staged.bytes, PNG.len() as u64);
    assert_eq!(staged.sha256.len(), 64);
    for _ in 0..2 {
        let release = ReleaseAttachment::new(staged.attachment_id.clone());
        surface.client.call(release).await.expect("it is gone");
    }
    let look = SendInput::new("look").with_attachments(vec![staged.attachment_id.clone()]);
    invalid(
        surface.client.call(look).await,
        staged.attachment_id.as_str(),
    );
}

/// Naming one twice would have the host copy one large file many times over for a small
/// message.
#[tokio::test]
async fn a_message_that_names_no_file_or_one_twice_is_refused_with_its_files() {
    let host = Host::start();
    let surface = host.join().await;
    let client = &surface.client;
    let wrong = |file: &AttachmentId| {
        let missing = AttachmentId::new("file_7");
        [
            (vec![file.clone(), missing], "file_7"),
            (vec![file.clone(), file.clone()], "twice"),
        ]
    };
    for at in 0..2 {
        let sent = uploaded(&surface).await;
        let (files, says) = wrong(&sent)[at].clone();
        let send = SendInput::new("look").with_attachments(files);
        invalid(client.call(send).await, says);
        let again = SendInput::new("look").with_attachments(vec![sent.clone()]);
        invalid(client.call(again).await, sent.as_str());

        let steered = uploaded(&surface).await;
        let (files, says) = wrong(&steered)[at].clone();
        let steer = SteerInput::new("look").with_attachments(files);
        invalid(client.call(steer).await, says);
        let again = SteerInput::new("look").with_attachments(vec![steered.clone()]);
        invalid(client.call(again).await, steered.as_str());
    }
    assert!(host.logged().is_empty(), "a refused message starts nothing");
}

/// The person still has the message with its files, and sends them again with it. What stayed
/// here would only take up the room of what they send next.
#[tokio::test]
async fn a_message_that_the_session_refuses_leaves_no_file_behind() {
    let host = Host::with(Contributed {
        reasoning: servo_agent_core::ReasoningProfile {
            parts: Some(Default::default()),
            ..Default::default()
        },
        ..Contributed::default()
    });
    let surface = host.join().await;
    surface.send("go").await;
    host.model.reply(0).await;
    let client = &surface.client;
    let (sent, steered) = (uploaded(&surface).await, uploaded(&surface).await);
    let look = SendInput::new("look").with_attachments(vec![sent.clone()]);
    invalid(client.call(look.clone()).await, "image");
    invalid(client.call(look).await, sent.as_str());
    let look = SteerInput::new("look").with_attachments(vec![steered.clone()]);
    invalid(client.call(look.clone()).await, "image");
    invalid(client.call(look).await, steered.as_str());
    assert!(surface.open().await.queue.is_empty());
}

#[tokio::test]
async fn an_interrupt_does_not_wait_behind_a_file() {
    let host = Host::start();
    let mut surface = host.join().await;
    surface.open().await;
    surface.send("go").await;
    host.model.reply(0).await;
    let mut file = PNG.to_vec();
    file.resize(32 * 1024 * 1024, 0);
    let upload = {
        let client = surface.client.clone();
        let data = STANDARD.encode(file);
        tokio::spawn(async move { client.call(Attach::new("big.png", data)).await })
    };
    // The upload is on its way, and far longer than what fits between the two ends.
    tokio::task::yield_now().await;
    surface
        .client
        .call(Interrupt::default())
        .await
        .expect("it stops");
    assert!(!upload.is_finished(), "the interrupt went first");
    surface.turn().await;
    let staged = soon("the file arrives", upload).await.unwrap();
    assert_eq!(staged.expect("it is whole").name, "big.png");
}

#[tokio::test]
async fn a_very_long_message_arrives_whole() {
    let host = Host::start();
    let mut surface = host.join().await;
    surface.open().await;
    let long = "a \"quoted\" line with a €\n".repeat(120_000);
    assert!(long.len() > 3_000_000);
    surface.send("go").await;
    host.model.say(0, &long).await;
    let turn = surface.turn().await;
    assert!(pieces(&turn) == long, "the reply is not what was said");
    let mut late = host.join().await;
    let moment = late.open().await;
    assert_eq!(seqs(&moment.page.events), host.logged());
    let recorded = moment
        .page
        .events
        .iter()
        .find_map(|event| match &event.payload {
            EventPayload::ModelResponse { blocks, .. } => Some(format!("{blocks:?}").len()),
            _ => None,
        });
    assert!(recorded.expect("the reply is in the page") > long.len());
    assert!(
        late.state.session.is_none(),
        "nothing was read but the answer"
    );
    late.until(|state| state.session.is_some()).await;
}

// A client that does not keep up, or does not keep to the protocol.

/// A connection the test speaks by hand.
struct Raw {
    stream: BufReader<DuplexStream>,
    left: JoinHandle<Left>,
}

impl Raw {
    fn over((stream, left): (DuplexStream, JoinHandle<Left>)) -> Self {
        Self {
            stream: BufReader::new(stream),
            left,
        }
    }

    async fn write(&mut self, line: &str) {
        self.stream.write_all(line.as_bytes()).await.unwrap();
        self.stream.write_all(b"\n").await.unwrap();
    }

    async fn read(&mut self) -> Option<serde_json::Value> {
        let mut line = String::new();
        soon("a line", self.stream.read_line(&mut line))
            .await
            .unwrap();
        (!line.is_empty()).then(|| serde_json::from_str(&line).expect("a line is JSON"))
    }

    /// The next message, whole if it came in pieces.
    async fn message(&mut self) -> Option<serde_json::Value> {
        let mut parts = String::new();
        loop {
            let said = self.read().await?;
            if said["method"] != "piece" {
                assert!(parts.is_empty(), "only one is long: {said}");
                return Some(said);
            }
            parts.push_str(said["params"]["data"].as_str().unwrap());
            if said["params"]["last"] == true {
                return Some(serde_json::from_str(&parts).expect("a message is JSON"));
            }
        }
    }

    /// The answer to call `id`, past what else the host says.
    async fn answer(&mut self, id: u64) -> serde_json::Value {
        loop {
            let said = self.read().await.expect("the host answers");
            if said["id"] == id {
                return said;
            }
        }
    }

    async fn call(
        &mut self,
        id: u64,
        method: &str,
        params: serde_json::Value,
    ) -> serde_json::Value {
        let call = serde_json::json!({
            "jsonrpc": "2.0", "id": id, "method": method, "params": params,
        });
        self.write(&call.to_string()).await;
        self.answer(id).await
    }

    async fn greet(&mut self) {
        let hello = serde_json::json!({"protocol": 10, "version": "x", "client": "script"});
        let welcome = self.call(1, "hello", hello).await;
        assert_eq!(welcome["result"]["protocol"], 10, "{welcome}");
    }
}

#[tokio::test]
async fn a_client_that_does_not_read_holds_nothing_up_and_loses_only_pieces() {
    let host = Host::start();
    let mut raw = Raw::over(host.accept());
    raw.greet().await;
    raw.call(2, "open", serde_json::json!({})).await;
    // From here on nothing is read, the answer to this included.
    raw.write(r#"{"jsonrpc":"2.0","id":3,"method":"send","params":{"text":"go"}}"#)
        .await;
    // More than the host keeps for one client: 8 MiB, and 1,024 events behind it.
    const PIECES: u64 = 1_800;
    host.model.flood(0, PIECES).await;
    host.model.say(0, "").await;
    let outcome = soon("the turn ends", host.session.wait_idle()).await;
    assert_eq!(outcome.unwrap().reason, TurnReason::Completed);

    let (mut committed, mut arrived, mut lost) = (Vec::new(), 0, 0);
    loop {
        let said = raw.message().await.expect("the host goes on");
        if said["method"] != "event" {
            continue;
        }
        let item = &said["params"];
        if item["type"] == "lagged" {
            lost += item["dropped"].as_u64().unwrap();
            continue;
        }
        let event = &item["event"];
        match event["seq"].as_u64() {
            Some(seq) => committed.push(seq),
            None => arrived += 1,
        }
        if event["type"] == "turn.finished" {
            break;
        }
    }
    assert_eq!(committed, host.logged());
    assert!(lost > 0, "the host did not keep all of it for one client");
    assert!(
        arrived > 0 && arrived + lost >= PIECES,
        "{arrived} + {lost}"
    );
}

/// The list each `queue.changed` told, as the texts on it.
fn listed(said: &serde_json::Value) -> Option<Vec<String>> {
    let event = &said["params"]["event"];
    (event["type"] == "queue.changed").then(|| {
        let queue = event["queue"].as_array().expect("a list");
        let text = |waits: &serde_json::Value| waits["text"].as_str().unwrap().to_owned();
        queue.iter().map(text).collect()
    })
}

/// Read up to the answer to call `id`, and give the last list told before it.
async fn listed_before(raw: &mut Raw, id: u64) -> Option<Vec<String>> {
    let mut last = None;
    loop {
        let said = raw.message().await.expect("the host answers");
        if said["id"] == id {
            assert!(said["error"].is_null(), "{said}");
            return last;
        }
        last = listed(&said).or(last);
    }
}

/// A client that was told its message is its own again must not read after that that
/// it still waits.
#[tokio::test]
async fn what_a_call_changed_is_told_before_its_answer() {
    let host = Host::start();
    let mut raw = Raw::over(host.accept());
    raw.greet().await;
    raw.call(2, "open", serde_json::json!({})).await;
    raw.call(3, "send", serde_json::json!({"text": "go"})).await;
    host.model.reply(0).await;
    for n in 1..=50 {
        let (send, take) = (10 * n, 10 * n + 1);
        let named = n + 1; // The one that started the turn was the first.
        raw.write(&format!(
            r#"{{"jsonrpc":"2.0","id":{send},"method":"send","params":{{"text":"later"}}}}"#
        ))
        .await;
        assert_eq!(listed_before(&mut raw, send).await.unwrap(), ["later"]);
        raw.write(&format!(
            r#"{{"jsonrpc":"2.0","id":{take},"method":"queue.take","params":{{"queue_id":"queue_{named}"}}}}"#
        ))
        .await;
        let left = listed_before(&mut raw, take).await.expect("it is told");
        assert!(left.is_empty(), "{left:?}");
    }
}

/// The events that follow the moment go out after the answer, and what is read later than
/// the moment can be ahead of them.
#[tokio::test(start_paused = true)]
async fn what_changed_since_is_told_after_the_answer_that_opens_a_session() {
    let host = Host::start();
    let mut raw = Raw::over(host.accept());
    raw.greet().await;
    let state = raw.message().await.expect("it says what surrounds it");
    assert_eq!(state["method"], "state", "{state}");
    let agents = raw.message().await.expect("it lists the agents next");
    assert!(agents["params"]["agents"].is_object(), "{agents}");
    host.jobs.run("4");
    raw.write(r#"{"jsonrpc":"2.0","id":2,"method":"open","params":{}}"#)
        .await;
    let answer = raw.message().await.expect("the host answers");
    assert_eq!(answer["id"], 2, "{answer}");
    let state = raw.message().await.expect("the host goes on");
    assert_eq!(state["params"]["jobs"], serde_json::json!(["4"]), "{state}");
}

/// The answer waits with the events that go before it, for as long as the client does
/// not read them.
#[tokio::test]
async fn an_answer_does_not_overtake_events_held_back_for_a_slow_client() {
    let host = Host::start();
    let mut raw = Raw::over(host.accept());
    raw.greet().await;
    raw.call(2, "open", serde_json::json!({})).await;
    raw.call(3, "send", serde_json::json!({"text": "go"})).await;
    host.model.flood(0, 1_800).await;
    raw.write(r#"{"jsonrpc":"2.0","id":4,"method":"send","params":{"text":"later"}}"#)
        .await;
    soon("it is queued", async {
        let waiting = || host.session.watch(WatchFrom::Newest(1));
        while waiting().await.unwrap().moment.queue.is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert_eq!(listed_before(&mut raw, 4).await.unwrap(), ["later"]);
}

/// The answer could not reach a client that is far behind, and the message would then
/// be nowhere.
#[tokio::test]
async fn a_message_is_not_taken_back_for_a_client_that_does_not_read() {
    let host = Host::start();
    let mut raw = Raw::over(host.accept());
    raw.greet().await;
    raw.call(2, "open", serde_json::json!({})).await;
    raw.call(3, "send", serde_json::json!({"text": "go"})).await;
    raw.call(4, "send", serde_json::json!({"text": "later"}))
        .await;
    host.model.flood(0, 1_800).await;
    raw.write(r#"{"jsonrpc":"2.0","id":5,"method":"queue.take","params":{"queue_id":"queue_1"}}"#)
        .await;
    // Not held up by the call before it, and lets the message's turn come up.
    raw.write(r#"{"jsonrpc":"2.0","id":6,"method":"interrupt","params":{}}"#)
        .await;
    host.model.say(1, "it ran").await;
    let outcome = soon("the turns end", host.session.wait_idle()).await;
    assert_eq!(outcome.unwrap().text, "it ran");
}

/// A client stops reading once it is told the session has ended, so that comes last.
#[tokio::test]
async fn a_slow_client_is_told_the_ending_after_everything_before_it() {
    let host = Host::start();
    let mut raw = Raw::over(host.accept());
    raw.greet().await;
    raw.call(2, "open", serde_json::json!({})).await;
    raw.call(3, "send", serde_json::json!({"text": "go"})).await;
    host.model.flood(0, 1_800).await;
    let stopping = host.join().await;
    stopping
        .client
        .call(Stop::default())
        .await
        .expect("it ends");
    assert!(host.session.activity().ended);
    // Answered at once, whatever is waiting.
    raw.write(r#"{"jsonrpc":"2.0","id":4,"method":"interrupt","params":{}}"#)
        .await;
    let mut finished = false;
    loop {
        let said = raw.message().await.expect("the ending is told");
        finished |= said["params"]["event"]["type"] == "turn.finished";
        if said["params"]["activity"]["phase"] == "ended" {
            break;
        }
    }
    assert!(finished, "the turn's end came before the session's");
    let after = raw.message().await;
    assert!(after.is_none(), "{after:?}");
}

/// What the surface read up to the end of a turn: the committed events, the bytes of
/// the reply that came as pieces, and how many pieces did not.
async fn caught_up(surface: &mut Surface) -> (Vec<u64>, usize, u64) {
    let (mut committed, mut bytes, mut lost) = (Vec::new(), 0, 0);
    loop {
        match surface.next().await.expect("the host goes on") {
            HostSaid::Event(StreamItem::Event { event, .. }) => {
                committed.extend(event.seq());
                bytes += pieces(std::slice::from_ref(&*event)).len();
                if matches!(event.payload, EventPayload::TurnFinished { .. }) {
                    return (committed, bytes, lost);
                }
            }
            HostSaid::Event(StreamItem::Lagged { dropped }) => lost += dropped,
            other => panic!("only the turn: {other:?}"),
        }
    }
}

/// A surface that is busy with something else is not given all of it to keep.
#[tokio::test]
async fn a_surface_that_falls_behind_loses_only_pieces_and_is_still_answered() {
    // More than both ends keep, 8 MiB each, and the 1,024 events behind them.
    const PIECES: u64 = 2_400;
    let host = Host::start();
    let mut surface = host.join().await;
    surface.open().await;
    surface.send("go").await;
    host.model.flood(0, PIECES).await;
    let page = soon("it is answered", surface.client.call(History::new(100)));
    assert_eq!(seqs(&page.await.unwrap().events), host.logged());
    host.model.say(0, "").await;
    let turn = soon("the turn ends", host.session.wait_idle()).await;
    assert_eq!(turn.unwrap().reason, TurnReason::Completed);

    let (committed, _, lost) = caught_up(&mut surface).await;
    assert_eq!(committed, host.logged());
    assert!(
        lost > 0,
        "it was all kept for a surface that was not reading"
    );
    // Once it has caught up, it misses nothing.
    surface.send("again").await;
    host.model.say(1, "all of it").await;
    assert_eq!(pieces(&surface.turn().await), "all of it");
}

/// A call without an answer keeps the connection read, and what comes with it is
/// still not kept without end.
#[tokio::test]
async fn a_surface_that_waits_for_an_answer_keeps_no_more_of_a_reply() {
    const PIECES: u64 = 1_000;
    let gate = Arc::new(tokio::sync::Notify::new());
    let go = Arc::clone(&gate);
    let host = Host::doing(Doing::new(move |_, _| {
        let go = Arc::clone(&go);
        Box::pin(async move {
            go.notified().await;
            Ok(())
        })
    }));
    let mut surface = host.join().await;
    surface.open().await;
    let ended = surface.run();
    surface.send("go").await;
    host.model.flood(0, PIECES).await;
    host.model.say(0, "").await;
    gate.notify_one();
    let ended = soon("the command ends", ended).await.unwrap();
    assert_eq!(ended, Ok(SlashOutcome::Done));

    let (committed, bytes, lost) = caught_up(&mut surface).await;
    assert_eq!(committed, host.logged());
    assert!(bytes < 10 * 1024 * 1024, "{bytes} bytes were kept");
    assert!(lost > 0);
}

#[tokio::test]
async fn a_client_is_told_the_session_works_before_its_message_is_answered() {
    let host = Host::start();
    let mut raw = Raw::over(host.accept());
    raw.greet().await;
    raw.write(r#"{"jsonrpc":"2.0","id":2,"method":"send","params":{"text":"go"}}"#)
        .await;
    let mut phase = String::new();
    loop {
        let said = raw.read().await.expect("the host answers");
        if let Some(told) = said["params"]["activity"]["phase"].as_str() {
            phase = told.to_owned();
        }
        if said["id"] == 2 {
            break;
        }
    }
    assert_eq!(phase, "working");
}

#[tokio::test]
async fn nothing_is_served_before_the_greeting() {
    let host = Host::start();
    let mut raw = Raw::over(host.accept());
    let refused = raw.call(1, "send", serde_json::json!({"text": "go"})).await;
    assert_eq!(refused["error"]["code"], -32010, "{refused}");
    raw.greet().await;
    let again = serde_json::json!({"protocol": 10, "version": "x", "client": "script"});
    let refused = raw.call(4, "hello", again).await;
    assert_eq!(refused["error"]["code"], -32010, "{refused}");
    assert!(host.logged().is_empty());
}

/// Whoever finds a host can stop it, whatever version of Servo is asking.
#[tokio::test]
async fn a_host_can_be_stopped_before_the_greeting() {
    let host = Host::start();
    let mut raw = Raw::over(host.accept());
    let refused = raw.call(1, "stop", serde_json::json!({"agent": "1"})).await;
    assert_eq!(refused["error"]["code"], -32602, "{refused}");
    assert!(!host.session.activity().ended);
    let stopped = raw.call(2, "stop", serde_json::json!({"why": "new"})).await;
    assert!(stopped["result"].is_object(), "{stopped}");
    assert!(host.session.activity().ended);
}

#[tokio::test]
async fn a_call_that_makes_no_sense_is_refused_and_the_connection_goes_on() {
    let host = Host::start();
    let mut raw = Raw::over(host.accept());
    raw.greet().await;
    let unknown = raw.call(2, "fly", serde_json::json!({})).await;
    assert_eq!(unknown["error"]["code"], -32601, "{unknown}");
    let wrong = raw.call(3, "send", serde_json::json!({"words": 1})).await;
    assert_eq!(wrong["error"]["code"], -32602, "{wrong}");
    raw.write(r#"{"jsonrpc":"2.0","id":4}"#).await;
    assert_eq!(raw.answer(4).await["error"]["code"], -32600);
    // A session's own refusal says what class it is of.
    let refused = raw
        .call(5, "shell", serde_json::json!({"command": ""}))
        .await;
    assert_eq!(refused["error"]["data"]["code"], "invalid", "{refused}");
    let params = serde_json::json!({"limit": 5});
    assert!(raw.call(6, "open", params).await["result"].is_object());
}

#[tokio::test]
async fn a_line_that_is_not_json_ends_the_connection() {
    let host = Host::start();
    let mut raw = Raw::over(host.accept());
    raw.greet().await;
    raw.write("what is this").await;
    let refused = raw.answer_without_id().await;
    assert_eq!(refused["error"]["code"], -32700, "{refused}");
    assert_eq!(raw.left.await.unwrap(), Left::Lost);
}

impl Raw {
    async fn answer_without_id(&mut self) -> serde_json::Value {
        loop {
            let said = self.read().await.expect("the host says why");
            if said.get("error").is_some() {
                assert!(said["id"].is_null());
                return said;
            }
        }
    }
}

#[tokio::test(start_paused = true)]
async fn a_client_that_never_says_hello_is_let_go() {
    let host = Host::start();
    let mut raw = Raw::over(host.accept());
    let mut rest = Vec::new();
    raw.stream.read_to_end(&mut rest).await.unwrap();
    assert_eq!(rest, b"");
    assert_eq!(raw.left.await.unwrap(), Left::Lost);
}

#[tokio::test]
async fn another_protocol_can_only_stop_the_host() {
    let host = Host::start();
    let mut watching = host.join().await;
    watching.open().await;
    watching.send("go").await;
    host.model.reply(0).await;

    let (stream, left) = host.accept();
    let hello = Hello::new(ClientKind::Surface, "9.0.0").with_protocol(1);
    let connected = Client::over(stream, hello).await.expect("it is answered");
    // The client reads its own protocol off the answer, so a host of this build looks
    // the same to it. What the host allows is what is asserted here.
    let (Connected::Ready {
        client, welcome, ..
    }
    | Connected::Incompatible { client, welcome }) = connected
    else {
        panic!("a host always says what it is");
    };
    assert!(welcome.running.turn, "what stopping it would interrupt");
    let refused = client.call(SendInput::new("hi")).await;
    assert!(
        matches!(&refused, Err(Error::Other(why)) if why.contains("protocol 10")),
        "{refused:?}"
    );
    client
        .call(Stop::default())
        .await
        .expect("any client can stop it");
    assert_eq!(left.await.unwrap(), Left::Ended);
    watching
        .until(|state| Surface::phase(state) == Some(Phase::Ended))
        .await;
}

#[tokio::test]
async fn a_client_is_told_when_its_host_speaks_another_protocol() {
    let (near, far) = tokio::io::duplex(1024);
    let host = tokio::spawn(async move {
        let mut far = BufReader::new(far);
        let mut line = String::new();
        far.read_line(&mut line).await.unwrap();
        let hello: serde_json::Value = serde_json::from_str(&line).unwrap();
        let welcome = serde_json::json!({
            "jsonrpc": "2.0", "id": hello["id"],
            "result": {
                "protocol": servo_agent_plugin_sdk::protocol::connection::PROTOCOL + 1, "version": "0.1.0", "session_id": "old",
                "running": {"turn": true, "queued": 1, "jobs": 2},
            },
        });
        far.write_all(format!("{welcome}\n").as_bytes())
            .await
            .unwrap();
        far
    });
    let hello = Hello::new(ClientKind::Surface, "1.2.3");
    let connected = Client::over(near, hello).await.expect("it is answered");
    let Connected::Incompatible { welcome, .. } = connected else {
        panic!("7 is not this build's protocol: {connected:?}");
    };
    assert_eq!(
        (welcome.version.as_str(), welcome.running.jobs),
        ("0.1.0", 2)
    );
    drop(host.await);
}

#[tokio::test(start_paused = true)]
async fn a_host_that_does_not_answer_is_given_up_on() {
    let (near, _far) = tokio::io::duplex(1024);
    let connected = Client::over(near, Hello::new(ClientKind::Script, "1")).await;
    assert!(matches!(connected, Err(Error::Timeout(_))), "{connected:?}");
}

// Slash commands.

type Work = dyn for<'a> Fn(
        &'a dyn FrontendServices,
        Arc<dyn SessionHandle>,
    ) -> futures::future::BoxFuture<'a, Result<()>>
    + Send
    + Sync;

/// `/do`, which does what the test says.
struct Doing {
    work: Box<Work>,
    cancellable: bool,
}

impl Doing {
    fn new(
        work: impl for<'a> Fn(
            &'a dyn FrontendServices,
            Arc<dyn SessionHandle>,
        ) -> futures::future::BoxFuture<'a, Result<()>>
        + Send
        + Sync
        + 'static,
    ) -> Self {
        Self {
            work: Box::new(work),
            cancellable: false,
        }
    }

    fn cancellable(mut self) -> Self {
        self.cancellable = true;
        self
    }
}

#[async_trait]
impl SlashCommand for Doing {
    fn name(&self) -> &str {
        "do"
    }

    fn aliases(&self) -> Vec<&str> {
        vec!["act"]
    }

    fn summary(&self) -> &str {
        "Does it"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Testing")
    }

    fn cancellable(&self) -> bool {
        self.cancellable
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        assert_eq!(args, "it well");
        (self.work)(services, session).await
    }
}

#[tokio::test]
async fn what_a_command_says_comes_before_its_end_and_is_no_turn() {
    let host = Host::doing(Doing::new(|services, _| {
        Box::pin(async move {
            services.print("**done**");
            services.warn(&Warning::new("careful", "look twice"));
            services.notice(NoticeKind::new("compaction"), "smaller");
            services.submit("and now this".to_owned())?;
            assert_eq!(services.slash_docs()[0].name, "do");
            Ok(())
        })
    }));
    let mut surface = host.join().await;
    let ended = surface.run();
    let Some(HostSaid::Print(print)) = surface.next().await else {
        panic!("it prints first");
    };
    assert_eq!((print.text.as_str(), print.notice), ("**done**", None));
    let Some(HostSaid::Warn(warning)) = surface.next().await else {
        panic!("then it warns");
    };
    assert_eq!(
        (warning.message.as_str(), warning.hint.as_str()),
        ("careful", "look twice")
    );
    let Some(HostSaid::Print(notice)) = surface.next().await else {
        panic!("then it notes");
    };
    assert_eq!(notice.notice, Some(NoticeKind::new("compaction")));
    let Some(HostSaid::Submit(turn)) = surface.next().await else {
        panic!("then it asks for a turn");
    };
    assert_eq!(turn.text, "and now this");
    assert_eq!(ended.await.unwrap(), Ok(SlashOutcome::Done));
    assert!(
        host.logged().is_empty(),
        "the line was never sent to the model"
    );
}

#[tokio::test]
async fn a_command_asks_the_client_that_typed_it() {
    let heard = Arc::new(Mutex::new(Vec::new()));
    let told = Arc::clone(&heard);
    let host = Host::doing(Doing::new(move |services, _| {
        let told = Arc::clone(&told);
        Box::pin(async move {
            let name = services.ask("What is it called?").await?;
            let rows = vec![PickItem::new("a"), PickItem::new("b")];
            let row = services.pick("Which?", rows).await?;
            let offers = ModelOffers::new("a/b", Vec::new());
            let pick = services.pick_model(offers.clone()).await?;
            assert_eq!(pick, Some(ModelPick::new("a/c")));
            assert_eq!(services.pick_model(offers).await?, None);
            assert_eq!(services.add_provider().await?.as_deref(), Some("acme"));
            assert_eq!(services.add_provider().await?, None);
            let to = SwitchTo::New(NewSession::default());
            let switched = services.switch_to(to).await?;
            *told.lock().unwrap() = vec![name, format!("{row:?}"), switched.id.to_string()];
            Ok(())
        })
    }));
    let mut other = host.join().await;
    other.open().await;
    let mut surface = host.join().await;
    let ended = surface.run();
    let Some(HostSaid::Ask(asked, answering)) = surface.next().await else {
        panic!("it asks");
    };
    assert_eq!(asked.question, "What is it called?");
    answering.answer(&AskResult::new("Ada"));
    let Some(HostSaid::Pick(asked, answering)) = surface.next().await else {
        panic!("it offers a list");
    };
    assert_eq!((asked.title.as_str(), asked.items.len()), ("Which?", 2));
    answering.answer(&PickResult::new(Some(1)));
    for pick in [Some(ModelPick::new("a/c")), None] {
        let Some(HostSaid::PickModel(asked, answering)) = surface.next().await else {
            panic!("it offers models");
        };
        assert_eq!(asked.offers.current, "a/b");
        answering.answer(&ModelPicked::new(pick));
    }
    for name in [Some("acme".to_owned()), None] {
        let Some(HostSaid::SetUpProvider(_, answering)) = surface.next().await else {
            panic!("it needs a provider");
        };
        answering.answer(&ProviderChosen::new(name));
    }
    let Some(HostSaid::Switch(SwitchTo::New(_), answering)) = surface.next().await else {
        panic!("it asks for another session");
    };
    answering.answer(&Switched::new("01J".into()));
    assert_eq!(ended.await.unwrap(), Ok(SlashOutcome::Done));
    assert_eq!(*heard.lock().unwrap(), ["Ada", "Some(1)", "01J"]);
    // The other client was asked nothing: the first thing it hears is the turn.
    surface.send("go").await;
    assert!(other.event().await.seq().is_some());
}

#[tokio::test]
async fn a_client_that_backs_out_is_an_answer_of_nothing() {
    let host = Host::doing(Doing::new(|services, _| {
        Box::pin(async move {
            assert_eq!(services.ask("Name?").await?, "");
            assert_eq!(
                services.pick("Which?", vec![PickItem::new("a")]).await?,
                None
            );
            assert_eq!(
                services.pick("Which?", vec![PickItem::new("a")]).await?,
                None
            );
            let refused = services
                .switch_to(SwitchTo::New(NewSession::default()))
                .await
                .expect_err("the surface could not");
            assert_eq!(refused, Error::Locked("in use".to_owned()));
            Ok(())
        })
    }));
    let mut surface = host.join().await;
    let ended = surface.run();
    let Some(HostSaid::Ask(_, answering)) = surface.next().await else {
        panic!("it asks");
    };
    drop(answering);
    let Some(HostSaid::Pick(_, answering)) = surface.next().await else {
        panic!("it offers a list");
    };
    drop(answering);
    let Some(HostSaid::Pick(_, answering)) = surface.next().await else {
        panic!("and another");
    };
    answering.answer(&PickResult::new(Some(5)));
    let Some(HostSaid::Switch(_, answering)) = surface.next().await else {
        panic!("it asks for another session");
    };
    answering.refuse(&Error::Locked("in use".to_owned()));
    assert_eq!(ended.await.unwrap(), Ok(SlashOutcome::Done));
}

#[tokio::test]
async fn a_client_that_leaves_in_the_middle_of_a_list_lets_the_command_finish() {
    let (tell, told) = tokio::sync::oneshot::channel();
    let tell = Mutex::new(Some(tell));
    let host = Host::doing(Doing::new(move |services, _| {
        let tell = tell.lock().unwrap().take().expect("it runs once");
        Box::pin(async move {
            let row = services.pick("Which?", vec![PickItem::new("a")]).await?;
            // The next one is asked of nobody.
            let name = services.ask("Name?").await?;
            services.print("to nobody");
            let _ = tell.send((row, name));
            Ok(())
        })
    }));
    let mut surface = host.join().await;
    let ended = surface.run();
    let Some(HostSaid::Pick(_, answering)) = surface.next().await else {
        panic!("it offers a list");
    };
    surface
        .client
        .call(Leave::default())
        .await
        .expect("it leaves");
    let answers = soon("the command goes on", told).await.expect("to its end");
    assert_eq!(answers, (None, String::new()));
    assert!(ended.await.unwrap().is_err(), "nobody is there to be told");
    drop(answering);
}

#[tokio::test]
async fn a_session_that_ends_does_not_wait_for_a_person_to_choose() {
    let host = Host::doing(Doing::new(|services, _| {
        Box::pin(async move {
            services.pick("Which?", vec![PickItem::new("a")]).await?;
            Ok(())
        })
    }));
    let mut surface = host.join().await;
    let _ended = surface.run();
    let Some(HostSaid::Pick(_, _answering)) = surface.next().await else {
        panic!("it offers a list");
    };
    host.join()
        .await
        .client
        .call(Stop::default())
        .await
        .expect("it stops");
    let told = surface.until(|state| Surface::phase(state) == Some(Phase::Ended));
    tokio::time::timeout(Duration::from_secs(3), told)
        .await
        .expect("at once");
}

/// A hook that holds up the session's ending until the test lets it go.
struct Slow(Arc<tokio::sync::Notify>);

#[async_trait]
impl SessionEndHook for Slow {
    async fn call(&self, _: SessionEndInput, _: &SessionCtx) -> Result<SessionEndAnswer> {
        self.0.notified().await;
        Ok(SessionEndAnswer::Continue)
    }
}

/// Ending can take as long as a hook does. Nobody is told it is over, or let go,
/// before it is.
#[tokio::test(start_paused = true)]
async fn a_slow_ending_is_waited_for() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let host = Host::with(Contributed {
        hooks: vec![RegisteredHook::session_end(
            "slow",
            Arc::new(Slow(Arc::clone(&gate))),
        )],
        ..Contributed::default()
    });
    let mut following = host.join().await;
    following.open().await;
    following.send("go").await;
    host.model.say(0, "yes").await;
    following.turn().await;
    let stopping = host.join().await;
    let mut raw = Raw::over(host.accept());
    raw.greet().await;
    let stop = {
        let client = stopping.client.clone();
        tokio::spawn(async move { client.call(Stop::default()).await })
    };
    // Past every wait the host has of its own, and short of a hook's.
    let early = following.until(|state| Surface::phase(state) == Some(Phase::Ended));
    let early = tokio::time::timeout(Duration::from_secs(18), early).await;
    assert!(
        early.is_err(),
        "it has not ended: {:?}",
        following.state.activity
    );
    assert!(!stop.is_finished(), "and nobody is told it has");
    assert_eq!(Surface::phase(&following.state), Some(Phase::Working));
    gate.notify_one();
    stop.await.unwrap().expect("now it has");
    following
        .until(|state| Surface::phase(state) == Some(Phase::Ended))
        .await;
    assert!(following.next().await.is_none(), "nothing follows it");
    assert_eq!(stopping.left.await.unwrap(), Left::Ended);
    assert_eq!(raw.left.await.unwrap(), Left::Ended, "without opening it");
}

#[tokio::test]
async fn a_page_gives_the_detail_of_a_row_when_it_is_opened() {
    let host = Host::doing(Doing::new(|services, _| {
        Box::pin(async move {
            let rows = vec![
                PageRow::new(["m1"]).with_detail_lazy(|| "the record".to_owned()),
                PageRow::new(["m2"]),
            ];
            services.page(Page::table("Messages", ["id"], rows)).await?;
            services.page(Page::text("Prompt", "words")).await
        })
    }));
    let mut surface = host.join().await;
    let ended = surface.run();
    let Some(HostSaid::Page(shown, closing)) = surface.next().await else {
        panic!("it shows a table");
    };
    let ShownContent::Table { columns, rows } = &shown.content else {
        panic!("a table: {shown:?}");
    };
    assert_eq!((columns.len(), rows.len()), (1, 2));
    assert!(rows[0].has_detail && !rows[1].has_detail);
    let detail = |page, row| surface.client.call(ReadDetail::new(page, row));
    assert_eq!(detail(shown.page_id, 0).await.unwrap().text, "the record");
    invalid(detail(shown.page_id, 1).await, "row 1 has nothing");
    invalid(detail(shown.page_id, 9).await, "row 9 has nothing");
    let table = shown.page_id;
    closing.answer(&servo_agent_plugin_sdk::EmptyResult::new());
    let Some(HostSaid::Page(text, closing)) = surface.next().await else {
        panic!("it shows text");
    };
    let detail = |page, row| surface.client.call(ReadDetail::new(page, row));
    invalid(detail(table, 0).await, "is not open");
    invalid(detail(text.page_id, 0).await, "has no rows");
    closing.answer(&servo_agent_plugin_sdk::EmptyResult::new());
    assert_eq!(ended.await.unwrap(), Ok(SlashOutcome::Done));
}

/// Two rows to look through, where the second has only its details.
fn behind() -> Browser {
    let row = |text: &str| BrowserRow::new(text, BrowserCell::default(), vec![0]);
    let rows = vec![
        row("one").with_sheets(vec![Sheet::Details, Sheet::Records]),
        row("two"),
    ];
    Browser::new(vec![BrowserView::new("All", Vec::new())], Vec::new(), rows)
}

/// Answers for the rows of [`behind`], and counts what it is asked.
#[derive(Clone, Default)]
struct Behind(Arc<AtomicU32>);

impl BrowserSource for Behind {
    fn read(&self, row: usize, sheet: Sheet) -> Vec<PagePart> {
        self.0.fetch_add(1, Ordering::Relaxed);
        vec![PagePart::text(format!("{sheet:?} of {row}"))]
    }

    fn find(&self, _text: &str) -> Vec<usize> {
        self.0.fetch_add(1, Ordering::Relaxed);
        vec![1]
    }
}

#[tokio::test]
async fn a_page_to_look_through_is_read_and_searched_while_it_is_open() {
    let host = Host::doing(Doing::new(|services, _| {
        Box::pin(async move {
            let page = Page::browser("Look", behind(), Behind::default());
            services.page(page).await?;
            services.page(Page::text("Prompt", "words")).await
        })
    }));
    let mut surface = host.join().await;
    let ended = surface.run();
    let Some(HostSaid::Page(shown, closing)) = surface.next().await else {
        panic!("it shows a page");
    };
    let look = shown.page_id;
    let ShownContent::Browser { browser } = shown.content else {
        panic!("it is one to look through");
    };
    assert_eq!(browser, behind());
    let read = |row, sheet| {
        let asked = ReadDetail::new(look, row).with_sheet(sheet);
        surface.client.call(asked)
    };
    let said = |text: &str| vec![PagePart::text(text)];
    assert_eq!(read(1, None).await.unwrap().parts, said("Details of 1"));
    let records = read(0, Some(Sheet::Records)).await.unwrap();
    assert_eq!(records.parts, said("Records of 0"));
    invalid(read(1, Some(Sheet::Records)).await, "row 1 has nothing");
    invalid(read(9, None).await, "row 9 has nothing");
    let found = surface.client.call(FindInPage::new(look, "x")).await;
    assert_eq!(found.unwrap().rows, [1]);

    closing.answer(&servo_agent_plugin_sdk::EmptyResult::new());
    let Some(HostSaid::Page(text, closing)) = surface.next().await else {
        panic!("it shows text");
    };
    let find = |page| surface.client.call(FindInPage::new(page, "x"));
    invalid(find(look).await, "is not open");
    invalid(find(text.page_id).await, "cannot be searched");
    closing.answer(&servo_agent_plugin_sdk::EmptyResult::new());
    assert_eq!(ended.await.unwrap(), Ok(SlashOutcome::Done));
}

#[tokio::test]
async fn an_aside_outlives_its_command_until_it_is_closed() {
    struct Told(Option<tokio::sync::oneshot::Sender<()>>);
    impl Drop for Told {
        fn drop(&mut self) {
            let _ = self.0.take().expect("once").send(());
        }
    }
    let (stopped, stops) = tokio::sync::oneshot::channel();
    let stopped = Mutex::new(Some(stopped));
    let host = Host::doing(Doing::new(move |services, _| {
        let told = Told(stopped.lock().unwrap().take());
        Box::pin(async move {
            let quick = Box::pin(async { Ok("the answer".to_owned()) });
            services.aside("quick", quick).await?;
            let fails = Box::pin(async { Err(Error::Other("no luck".to_owned())) });
            services.aside("fails", fails).await?;
            let slow = async move {
                let _told = told;
                std::future::pending().await
            };
            services.aside("slow", Box::pin(slow)).await
        })
    }));
    let mut surface = host.join().await;
    let ended = surface.run();
    let mut asides = Vec::new();
    while asides.len() < 5 {
        match surface.next().await {
            Some(HostSaid::Aside(aside)) => asides.push(aside),
            other => panic!("only asides: {other:?}"),
        }
    }
    assert_eq!(ended.await.unwrap(), Ok(SlashOutcome::Done));
    let last = |title: &str| {
        let aside = asides.iter().rev().find(|aside| aside.title == title);
        aside.expect("each is told").clone()
    };
    assert_eq!(last("quick").text.as_deref(), Some("the answer"));
    assert_eq!(
        last("fails").error.map(|error| error.message).as_deref(),
        Some("no luck")
    );
    let slow = last("slow");
    assert_eq!((slow.text, slow.error), (None, None), "still out");
    let close = CloseAside::new(slow.aside_id);
    surface.client.call(close).await.expect("it closes");
    soon("the work behind it stops", stops).await.unwrap();
    surface.client.call(close).await.expect("twice is no error");
}

#[tokio::test]
async fn a_command_that_fails_sends_nothing_and_says_why() {
    let host = Host::doing(Doing::new(|services, _| {
        Box::pin(async move {
            services.submit("never".to_owned())?;
            Err(Error::Invalid("no such thing".to_owned()))
        })
    }));
    let mut surface = host.join().await;
    invalid(surface.run().await.unwrap(), "no such thing");
    let unknown = surface.client.call(RunSlash::new("nope", "")).await;
    invalid(unknown, "there is no /nope");
    invalid(
        surface.client.call(CancelSlash::default()).await,
        "no command",
    );
    surface
        .client
        .call(Leave::default())
        .await
        .expect("it leaves");
    assert!(surface.next().await.is_none(), "no turn was asked for");
}

#[tokio::test]
async fn a_command_that_panics_is_a_failure_and_the_host_goes_on() {
    let host = Host::doing(Doing::new(|_, _| panic!("a bug")));
    let surface = host.join().await;
    let failed = surface.run().await.unwrap();
    assert!(
        matches!(&failed, Err(Error::Other(why)) if why.contains("/do panicked")),
        "{failed:?}"
    );
    assert_eq!(surface.open().await, Moment::default());
}

#[tokio::test]
async fn a_client_runs_one_command_at_a_time_and_can_cancel_one_that_allows_it() {
    let waits = |services: &dyn FrontendServices| {
        services.print("waiting");
        Box::pin(std::future::pending::<Result<()>>())
    };
    let host = Host::doing(Doing::new(move |services, _| waits(services)).cancellable());
    let mut surface = host.join().await;
    let ended = surface.run();
    assert!(matches!(surface.next().await, Some(HostSaid::Print(_))));
    let second = surface.client.call(RunSlash::new("act", "it well")).await;
    invalid(second, "/do is still running");
    surface
        .client
        .call(CancelSlash::default())
        .await
        .expect("it stops");
    assert_eq!(ended.await.unwrap(), Ok(SlashOutcome::Cancelled));
    // And the next one can run.
    let ended = surface.run();
    assert!(matches!(surface.next().await, Some(HostSaid::Print(_))));
    drop(ended);

    let host = Host::doing(Doing::new(move |services, _| waits(services)));
    let mut surface = host.join().await;
    let _ended = surface.run();
    assert!(matches!(surface.next().await, Some(HostSaid::Print(_))));
    let refused = surface.client.call(CancelSlash::default()).await;
    invalid(refused, "/do cannot be cancelled");
}

// What surrounds the conversation.

struct Busy;

/// Says how long the turn has run, in tens of seconds.
struct Clock;

impl PromptAdornment for Clock {
    fn id(&self) -> &str {
        "clock"
    }

    fn slot(&self) -> PromptAdornmentSlot {
        PromptAdornmentSlot::BelowLeft
    }

    fn render(&self, env: &PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>> {
        let tens = env.turn_ms? / 10_000;
        Some(vec![PromptAdornmentSpan::new(tens.to_string(), Role::Dim)])
    }
}

#[tokio::test(start_paused = true)]
async fn a_turn_is_timed_from_its_start_whoever_was_there() {
    let host = Host::with(Contributed {
        adornments: vec![Arc::new(Clock)],
        ..Contributed::default()
    });
    let shows = |state: &State| {
        let prompt = state.prompt.as_ref().expect("told");
        prompt
            .adornments
            .first()
            .map(|drawn| drawn.spans[0].text.clone())
    };
    let first = host.join().await;
    first.open().await;
    first.send("one").await;
    host.model.reply(0).await;
    first.send("two").await;
    first
        .client
        .call(Leave::default())
        .await
        .expect("it leaves");
    tokio::time::sleep(Duration::from_secs(25)).await;
    let mut late = host.join().await;
    late.until(|state| state.prompt.is_some()).await;
    assert_eq!(shows(&late.state).as_deref(), Some("2"), "from the start");
    // The next turn follows without a pause, and has a clock of its own.
    host.model.say(0, "done").await;
    host.model.reply(1).await;
    late.until(|state| shows(state).as_deref() == Some("0"))
        .await;
    host.model.say(1, "done").await;
    late.until(|state| shows(state).is_none()).await;
}

impl PromptAdornment for Busy {
    fn id(&self) -> &str {
        "busy"
    }

    fn slot(&self) -> PromptAdornmentSlot {
        PromptAdornmentSlot::BelowRight
    }

    fn render(&self, env: &PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>> {
        env.busy
            .then(|| vec![PromptAdornmentSpan::new("at work", Role::Dim)])
    }
}

struct Waiting(AtomicU32);

impl StatusContribution for Waiting {
    fn id(&self) -> &str {
        "waiting"
    }

    fn status(&self) -> Option<String> {
        (self.0.load(Ordering::Relaxed) > 0).then(|| "waiting for the keychain".to_owned())
    }
}

#[tokio::test]
async fn what_plugins_draw_is_told_when_it_changes() {
    let waiting = Arc::new(Waiting(AtomicU32::new(0)));
    let entry =
        SlashCommandEntry::ordinary(Arc::new(Doing::new(|_, _| Box::pin(async { Ok(()) }))));
    let host = Host::with(Contributed {
        commands: vec![Arc::new(entry)],
        adornments: vec![Arc::new(Busy)],
        statuses: vec![Arc::clone(&waiting) as Arc<dyn StatusContribution>],
        ..Contributed::default()
    });
    let mut surface = host.join().await;
    // The agents are the last to be told.
    surface
        .until(|state| state.prompt.is_some() && state.agents.is_some())
        .await;
    let commands = surface.state.commands.clone().expect("told once");
    assert_eq!(commands[0].doc.name, "do");
    assert_eq!(commands[0].doc.aliases, ["act"]);
    assert!(commands[0].echoed && !commands[0].cancellable);
    let prompt = surface.state.prompt.clone().unwrap();
    assert_eq!((prompt.status, prompt.adornments.len()), (None, 0));

    waiting.0.store(1, Ordering::Relaxed);
    surface.send("go").await;
    host.model.reply(0).await;
    surface
        .until(|state| {
            let prompt = state.prompt.as_ref().unwrap();
            prompt.status.as_deref() == Some("waiting for the keychain")
                && prompt.adornments.len() == 1
        })
        .await;
    let drawn = &surface.state.prompt.as_ref().unwrap().adornments[0];
    assert_eq!(
        (drawn.id.as_str(), drawn.spans[0].text.as_str()),
        ("busy", "at work")
    );
    assert_eq!(Surface::phase(&surface.state), Some(Phase::Working));

    // From here on nothing changes, so nothing is told.
    waiting.0.store(0, Ordering::Relaxed);
    surface.client.call(Interrupt::default()).await.unwrap();
    surface
        .until(|state| {
            Surface::phase(state) == Some(Phase::Idle)
                && state.prompt.as_ref().unwrap().adornments.is_empty()
        })
        .await;
    let quiet = tokio::time::timeout(Duration::from_millis(500), surface.from_host.next()).await;
    assert!(quiet.is_err(), "{quiet:?}");
}

/// Looks after pull requests that are only a number, which a merge takes away.
struct Merges(AtomicU32);

type Steered<T> = std::result::Result<T, servo_agent_plugin_sdk::RpcError>;

#[async_trait]
impl AutoMerge for Merges {
    fn known(&self, _: &Arc<dyn SessionHandle>) -> AutoMergeStatus {
        let mut status = AutoMergeStatus::default();
        let open = self.0.load(Ordering::SeqCst);
        status.pulls = vec![Default::default(); open as usize];
        status
    }

    async fn look(&self, session: Arc<dyn SessionHandle>) -> Steered<AutoMergeStatus> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(self.known(&session))
    }

    async fn start(
        &self,
        _: Arc<dyn SessionHandle>,
        _: StartAutoMerge,
    ) -> Steered<AutoMergeStarted> {
        Ok(AutoMergeStarted::new(vec!["Servo pushes".to_owned()]))
    }

    async fn set(&self, _: Arc<dyn SessionHandle>, _: SetAutoMerge) -> Steered<()> {
        Ok(())
    }

    async fn stop(&self, _: Arc<dyn SessionHandle>, _: StopAutoMerge) -> Steered<()> {
        Ok(())
    }

    async fn go_on(&self, _: Arc<dyn SessionHandle>, _: ContinueAutoMerge) -> Steered<()> {
        let error = Error::Invalid("it is not paused".to_owned());
        Err(servo_agent_plugin_sdk::RpcError::failed(&error))
    }

    async fn open(&self, _: Arc<dyn SessionHandle>, asked: OpenOwnPull) -> Steered<()> {
        assert!(asked.draft && asked.settings.is_none());
        Ok(())
    }

    async fn merge(&self, _: Arc<dyn SessionHandle>, _: MergePull) -> Steered<()> {
        self.0.fetch_sub(1, Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::test]
async fn a_client_that_read_the_pull_requests_hears_how_they_go_on() {
    let host = Host::with(Contributed {
        auto_merge: Some(Arc::new(Merges(AtomicU32::new(1)))),
        ..Contributed::default()
    });
    let mut raw = Raw::over(host.accept());
    raw.greet().await;
    let json = |text: &str| serde_json::from_str::<serde_json::Value>(text).unwrap();
    let pulls = |said: &serde_json::Value| said["pulls"].as_array().map(Vec::len);
    let known = raw.call(2, "auto_merge.status", json("{}")).await;
    assert_eq!(pulls(&known["result"]), Some(1), "{known}");
    let looked = json(r#"{"refresh":true}"#);
    let looked = raw.call(3, "auto_merge.status", looked).await;
    assert_eq!(pulls(&looked["result"]), Some(2), "{looked}");

    let started = raw
        .call(4, "auto_merge.start", json(r#"{"number":1}"#))
        .await;
    assert_eq!(started["result"], json(r#"{"asks":["Servo pushes"]}"#));
    let refused = raw
        .call(5, "auto_merge.continue", json(r#"{"number":1}"#))
        .await;
    assert_eq!(refused["error"]["data"]["code"], "invalid", "{refused}");
    let opened = raw
        .call(7, "auto_merge.open", json(r#"{"draft":true}"#))
        .await;
    assert_eq!(opened["result"], json("{}"), "{opened}");
    raw.write(
        r#"{"jsonrpc":"2.0","id":6,"method":"auto_merge.merge","params":{"number":1,"head":"a"}}"#,
    )
    .await;
    let (mut merged, mut told) = (false, None);
    while !merged || told != Some(1) {
        let said = raw.message().await.expect("the host goes on");
        merged |= said["id"] == 6 && said["result"].is_object();
        if said["method"] == "auto_merge.changed" {
            told = pulls(&said["params"]);
        }
    }
}

#[tokio::test]
async fn a_session_without_auto_merge_says_so() {
    let host = Host::start();
    let mut raw = Raw::over(host.accept());
    raw.greet().await;
    let params = serde_json::json!({"number": 1});
    for (id, method) in [(2, "auto_merge.status"), (3, "auto_merge.stop")] {
        let answer = raw.call(id, method, params.clone()).await;
        assert_eq!(answer["error"]["data"]["code"], "not_available", "{answer}");
    }
}

/// Knows one job, until it is stopped.
struct OneJob(AtomicBool);

#[async_trait]
impl SessionJobs for OneJob {
    async fn list(&self, _: Arc<dyn SessionHandle>) -> Steered<JobList> {
        let state = match self.0.load(Ordering::SeqCst) {
            true => JobState::Running,
            false => JobState::Stopped,
        };
        Ok(JobList::new(vec![JobInfo::new("4", "serve", state, 100)]))
    }

    async fn log(&self, _: Arc<dyn SessionHandle>, asked: ReadJobLog) -> Steered<JobLog> {
        Ok(JobLog::new(format!("{} {:?}", asked.id, asked.lines)))
    }

    async fn stop(&self, _: Arc<dyn SessionHandle>, asked: StopJob) -> Steered<()> {
        self.0.store(asked.id != "4", Ordering::SeqCst);
        Ok(())
    }
}

#[tokio::test]
async fn a_client_reads_the_background_jobs_and_stops_one() {
    let host = Host::with(Contributed {
        known_jobs: Some(Arc::new(OneJob(AtomicBool::new(true)))),
        ..Contributed::default()
    });
    let mut raw = Raw::over(host.accept());
    raw.greet().await;
    let known = raw.call(2, "jobs.list", serde_json::json!({})).await;
    assert_eq!(
        known["result"]["jobs"],
        serde_json::json!([{"id": "4", "command": "serve", "state": "running", "started_at_ms": 100}])
    );
    let asked = serde_json::json!({"id": "4", "lines": 7});
    let log = raw.call(3, "jobs.log", asked).await;
    assert_eq!(log["result"], serde_json::json!({"text": "4 Some(7)"}));
    let stopped = raw
        .call(4, "jobs.stop", serde_json::json!({"id": "4"}))
        .await;
    assert!(stopped["result"].is_object(), "{stopped}");
    let known = raw.call(5, "jobs.list", serde_json::json!({})).await;
    assert_eq!(known["result"]["jobs"][0]["state"], "stopped");
    let unread = raw.call(6, "jobs.log", serde_json::json!({})).await;
    assert!(unread["error"].is_object(), "{unread}");
}

#[tokio::test]
async fn a_session_without_background_jobs_says_so() {
    let host = Host::start();
    let mut raw = Raw::over(host.accept());
    raw.greet().await;
    let answer = raw.call(2, "jobs.list", serde_json::json!({})).await;
    assert_eq!(answer["error"]["data"]["code"], "not_available", "{answer}");
}

// The socket.

/// A folder of a test's own that nobody else can look into.
fn private_folder() -> Folder {
    use std::os::unix::fs::PermissionsExt as _;
    let folder = tempdir();
    std::fs::set_permissions(&*folder, std::fs::Permissions::from_mode(0o700)).unwrap();
    folder
}

#[tokio::test]
async fn clients_connect_over_a_private_socket_until_the_session_ends() {
    use std::os::unix::fs::PermissionsExt as _;
    let host = Host::start();
    let folder = private_folder();
    let path = folder.join("s.sock");
    let listener = host.server.listen(&path).expect("it listens");
    assert_eq!(listener.path(), path);
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let serving = tokio::spawn(listener.serve());

    let hello = || Hello::new(ClientKind::Surface, "1.2.3");
    let connected = Client::connect(&path, hello()).await.expect("it connects");
    let Connected::Ready { client, .. } = connected else {
        panic!("both ends are this build");
    };
    let second = Client::connect(&path, hello()).await.expect("and another");
    client.call(Stop::default()).await.expect("it stops");
    soon("the socket is taken away", serving).await.unwrap();
    assert!(!path.exists());
    drop(second);
    let gone = Client::connect(&path, hello()).await;
    assert!(matches!(&gone, Err(Error::Other(why)) if why.contains("could not be reached")));
}

/// The folder keeps other users out, but its mode can be changed under a host that runs.
#[tokio::test]
async fn a_client_of_another_user_is_not_served() {
    let host = Host::start();
    let folder = private_folder();
    let path = folder.join("s.sock");
    let listener = host.server.listen(&path).expect("it listens");
    tokio::spawn(listener.serve());
    let greeting = serde_json::json!({
        "jsonrpc": "2.0", "id": 1, "method": "hello",
        "params": Hello::new(ClientKind::Surface, "1.2.3"),
    });
    let greet = async || {
        let mut stream = BufReader::new(UnixStream::connect(&path).await.expect("it connects"));
        // It can have been let go before it has said a word.
        let _ = stream.write_all(format!("{greeting}\n").as_bytes()).await;
        let mut said = String::new();
        let _ = soon("it is answered or let go", stream.read_line(&mut said)).await;
        said
    };

    let strangers = Strangers::expected();
    assert_eq!(greet().await, "");
    drop(strangers);
    assert!(greet().await.contains("session_id"));
}

/// It would be told whatever the person types, and could show them what it likes.
#[tokio::test]
async fn a_host_of_another_user_is_told_nothing() {
    let folder = private_folder();
    let path = folder.join("s.sock");
    let listener = UnixListener::bind(&path).expect("it listens");
    let hello = Hello::new(ClientKind::Surface, "1.2.3");

    let _strangers = Strangers::expected();
    let refused = soon("it is refused", Client::connect(&path, hello)).await;
    assert!(
        matches!(&refused, Err(Error::Other(why)) if why.contains("belongs to another user")),
        "{refused:?}"
    );
    let (mut stream, _) = listener.accept().await.expect("it connected");
    let mut said = String::new();
    let _ = soon("it has left", stream.read_to_string(&mut said)).await;
    assert_eq!(said, "");
}

#[tokio::test]
async fn a_socket_is_not_opened_where_others_can_reach_it() {
    use std::os::unix::fs::PermissionsExt as _;
    let host = Host::start();
    let folder = tempdir();
    std::fs::set_permissions(&*folder, std::fs::Permissions::from_mode(0o755)).unwrap();
    let refused = host.server.listen(&folder.join("s.sock"));
    assert!(
        matches!(&refused, Err(Error::Other(why)) if why.contains("not private")),
        "{refused:?}"
    );
    assert_ne!(socket_path(), socket_path(), "each host gets its own");
}

/// A Servo home, and a way for a socket where its sessions keep theirs.
fn socket_in_home() -> (Folder, PathBuf) {
    let home = tempdir();
    let of_user = socket_path();
    let folder = of_user
        .parent()
        .and_then(Path::file_name)
        .expect("a folder");
    let socket = home.join("run").join(folder).join("s.sock");
    (home, socket)
}

/// What a listener that the test holds was sent by whoever connected, or nothing when
/// nobody did.
fn heard(listener: &std::os::unix::net::UnixListener) -> Option<Vec<u8>> {
    use std::io::Read as _;
    listener.set_nonblocking(true).unwrap();
    let (mut stream, _) = listener.accept().ok()?;
    stream.set_nonblocking(false).unwrap();
    let mut said = Vec::new();
    stream.read_to_end(&mut said).unwrap();
    Some(said)
}

#[tokio::test]
async fn a_host_is_reached_where_its_file_says_it_is() {
    let host = Host::start();
    let (home, socket) = socket_in_home();
    let listener = host.server.listen(&socket).expect("it listens");
    let serving = tokio::spawn(listener.serve());

    let dialed = Client::dial(&home, &socket, std::process::id()).await;
    let hello = Hello::new(ClientKind::Script, "1.2.3");
    let connected = Client::over(dialed.expect("it is ours"), hello).await;
    let Ok(Connected::Ready { client, .. }) = connected else {
        panic!("both ends are this build: {connected:?}");
    };
    client.call(Stop::default()).await.expect("it stops");
    soon("the socket is taken away", serving).await.unwrap();

    let gone = Client::dial(&home, &socket, std::process::id()).await;
    assert!(
        matches!(&gone, Err(Error::Other(why)) if why.contains("could not be reached")),
        "{gone:?}"
    );
}

#[tokio::test]
async fn nothing_is_said_to_another_process_than_the_host() {
    let (home, socket) = socket_in_home();
    drop(Host::start().server.listen(&socket).expect("a folder"));
    let other = std::os::unix::net::UnixListener::bind(&socket).unwrap();

    // Which one is which matters to a person who goes on to end one of them.
    let (ours, its) = (std::process::id(), std::process::id() + 1);
    let refused = Client::dial(&home, &socket, its).await.unwrap_err();
    assert_eq!(
        refused.message(),
        format!("process {ours} listens at its socket, and not its own, {its}")
    );
    assert!(matches!(refused, Error::Invalid(_)), "{refused:?}");
    assert_eq!(heard(&other).as_deref(), Some(&b""[..]));
}

/// Any program of the owner can write a host file, and name a socket of its own in it.
#[tokio::test]
async fn a_socket_that_is_not_in_servos_folder_is_not_connected_to() {
    use std::os::unix::fs::PermissionsExt as _;
    let (home, socket) = socket_in_home();
    drop(Host::start().server.listen(&socket).expect("a folder"));
    let folder = socket.parent().unwrap();
    let other = tempdir();
    let elsewhere = other.join("s.sock");
    let ours = std::process::id();

    for (named, bound) in [
        (elsewhere.clone(), elsewhere),
        (folder.join("../s.sock"), home.join("run/s.sock")),
    ] {
        let listener = std::os::unix::net::UnixListener::bind(&bound).unwrap();
        let refused = Client::dial(&home, &named, ours).await;
        assert!(
            matches!(&refused, Err(Error::Invalid(why)) if why.contains("folder")),
            "{refused:?}"
        );
        assert_eq!(heard(&listener), None, "{}", named.display());
    }

    let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
    std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o755)).unwrap();
    let refused = Client::dial(&home, &socket, ours).await;
    assert!(
        matches!(&refused, Err(Error::Invalid(why)) if why.contains("755")),
        "{refused:?}"
    );
    assert_eq!(heard(&listener), None);
}
