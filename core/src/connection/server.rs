//! The host's end: what it answers each client, and what it tells all of them.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures::future::BoxFuture;
use futures::stream::{BoxStream, Fuse, FuturesUnordered};
use futures::{FutureExt as _, StreamExt as _};
use serde_json::value::RawValue;
use servo_agent_plugin_sdk::Widgets;
use servo_agent_plugin_sdk::protocol::connection::{
    ActOnPage, AgentClosed, AgentViewed, AllowCanvasSite, AllowMcpViewSites, Answer, Apply,
    AskForBrowser, AskSession, Attach, AttachmentId, Call, CallCanvas, CallFromMcpView,
    CancelSlash, ChangeViews, CheckGlob, CheckPermissions, ClientKind, CloseAside, CloseCanvas,
    CommandChanges, Complete, Data, DeliveryKind, Departed, DropQueued, FindInPage, ForAgent,
    GiveServers, Hello, History, INVALID_PARAMS, INVALID_REQUEST, Interrupt, KeepDrawing,
    KeepForCanvas, Leave, ListCanvases, ListMcpViews, MessageBody, NOT_GREETED, OfferBrowser,
    OfferCanvases, OfferCommands, Open, OpenCanvas, PARSE_ERROR, PROTOCOL, Phase, PinMcpView,
    Place, Present, PreviewAnswer, ReadBlob, ReadCanvas, ReadChangeViews, ReadChangedContent,
    ReadChanges, ReadCommandChanges, ReadContextUse, ReadData, ReadDetail, ReadFileChanges,
    ReadForMcpView, ReadMcpView, ReadModels, ReadOutput, ReadSpending, ReadSpendingTotals,
    ReleaseAttachment, Reload, RetryTurn, RunShell, RunSlash, Running, SendInput, SendUnsent, Sent,
    Set, SetBudget, SetCanvasIcon, ShellStarted, SlashEnded, SlashOutcome, Spent, SpentTotals,
    StagedFile, State, SteerInput, Steered, Stop, StopHandoff, StoredRequest, SurfaceEnv,
    TakeQueued, Taken, TellSession, UNKNOWN_METHOD, ViewClose, ViewOpen, WaitForSession, Welcome,
    WriteHandoff,
};
use servo_agent_plugin_sdk::protocol::connection::{
    BLOB_PART_MOST, BlobPart, PressWidget, ReadWidgetPage,
};
use servo_agent_plugin_sdk::view::{BlockPage, ReadBlocks, VIEW_LIMIT, ViewChange, ViewMoment};
use servo_agent_plugin_sdk::{
    Attachment, AttachmentKind, AutoMerge, AutoMergeStatus, BlobRef, ContinueAutoMerge, Delivery,
    EmptyResult, EndReason, Error, ErrorCode, EventStream, ForkTake, FrontendHost, Input,
    MergePull, Moment, OpenOwnPull, ReadAutoMerge, ReadJobLog, ReadJobs, ReadWorkflowRun,
    ReadWorkflowStep, RepairWorkflowStep, Result, ResumeWorkflow, RpcError, SaveWorkflow,
    SessionHandle, SessionId, SessionJobs, SessionWorkflows, SetAutoMerge, StartAutoMerge,
    StopAutoMerge, StopJob, StopWorkflow, StoredSession, StreamItem, SwitchTo, ViewItem, ViewPages,
    ViewStream, Viewed, WarnParams, Warning, WatchFrom, Watched,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{OwnedMutexGuard, Semaphore, mpsc, watch};
use tokio::task::{AbortHandle, JoinSet, unconstrained};
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

use super::agents::{self, About, AgentView, Followed, Listed};
use super::attendance::{Attendance, Counted, Door, Left, Register, Screen, Shut};
use super::browsing::Offer;
use super::canvases::{Kept, Shows};
use super::commanding;
use super::completing::complete;
use super::giving::Giver;
use super::link::Link;
use super::mcp_views::Views;
use super::permission;
use super::placing::{self, Placing, Ready, Turn};
use super::services::Services;
use super::state::{Surfaces, Told, redacted};
use super::wire::{Incoming, Lane, Outbound, Reader, WireError, encode_refusal, encode_reply};
use crate::actor::{Closer, unlogged};
use crate::attached_env::{AttachedEnv, Presence};
use crate::events::unix_us;
use crate::hash::sha256_hex;
use crate::replay::{ReplayError, replay};
use crate::socket::{self, BindError};
use crate::steer::{REMOTE, Remote};
use crate::store::SessionStore;

/// About how many events the newest page holds, for a client that does not say.
const PAGE: usize = 400;
/// The most a client may ask a page to hold.
const PAGE_MOST: usize = 4_000;
/// How much may wait for a client before its events are held back, and with them what
/// comes after them. What it misses then is only pieces of a reply or of
/// output: the session's stream recovers the rest.
const UNREAD_MOST: usize = 8 * 1024 * 1024;
/// The most one message from a client may hold: the largest file, in base64, and what
/// goes around it.
const MESSAGE_MOST: usize = 64 * 1024 * 1024;
/// How much a client may upload without sending it.
pub(super) const STAGED_MOST: usize = 128 * 1024 * 1024;
/// How often what surrounds the conversation is read. Plugins say it only when asked.
pub(super) const STATE_EVERY: Duration = Duration::from_millis(100);
/// How long a client has to say hello, and to take what it is still owed at the end.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long a slash command may go on after its session has ended, which one that removes a
/// large folder does. One that hangs must not keep the process for good.
const COMMAND_PATIENCE: Duration = Duration::from_secs(5 * 60);
/// How many clients one host serves at once.
const CLIENTS_MOST: usize = 64;
/// How many calls of one client may wait for their answers.
const CALLS_MOST: usize = 256;
/// How many more may that end something, so that a client which has too many can still stop
/// what they wait for.
const ENDING_CALLS_MOST: usize = 8;

/// One session, served to any number of clients.
#[derive(Clone)]
pub struct Server {
    pub(super) shared: Arc<Shared>,
}

/// What every client of one host shares.
pub(super) struct Shared {
    pub(super) session: Arc<dyn SessionHandle>,
    pub(super) frontend: FrontendHost,
    version: String,
    pub(super) surfaces: Surfaces,
    pub(super) listed: Listed,
    /// Whether they were ever listed.
    pub(super) has_listed: watch::Sender<bool>,
    pub(super) place: placing::Place,
    attached: OnceLock<AttachedEnv>,
    /// What knows whether the session's log is whole.
    closer: OnceLock<Closer>,
    /// What there was to say of how the session started.
    startup: OnceLock<Vec<Warning>>,
    pub(super) register: Register,
}

/// Where a message went, for whoever sent it.
fn steered(delivery: Delivery) -> Result<Steered> {
    Ok(match delivery {
        Delivery::Steered(turn) => Steered::new(DeliveryKind::Steered, turn),
        Delivery::Queued(turn) => Steered::new(DeliveryKind::Queued, turn),
        _ => {
            return Err(Error::Other(
                "the message went somewhere unknown".to_owned(),
            ));
        }
    })
}

impl Shared {
    fn startup(&self) -> Vec<Warning> {
        self.startup.get().cloned().unwrap_or_default()
    }
}

impl std::fmt::Debug for Server {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Server")
            .field("session", &self.shared.session.id())
            .finish_non_exhaustive()
    }
}

impl Server {
    /// Serve `session`, which `frontend` opened, from Servo `version`.
    ///
    /// The slash commands, adornments, and statuses are the ones the frontend's
    /// [`SessionSurfaces`](servo_agent_plugin_sdk::SessionSurfaces) gives for the session.
    #[must_use]
    pub fn new(
        session: Arc<dyn SessionHandle>,
        frontend: FrontendHost,
        version: impl Into<String>,
    ) -> Self {
        let surfaces = Surfaces::default();
        surfaces.refresh(&frontend, &session);
        Self {
            shared: Arc::new(Shared {
                session,
                frontend,
                version: version.into(),
                surfaces,
                listed: Listed::default(),
                has_listed: watch::Sender::new(false),
                place: placing::Place::default(),
                attached: OnceLock::new(),
                closer: OnceLock::new(),
                startup: OnceLock::new(),
                register: Register::default(),
            }),
        }
    }

    /// Who is connected now, and whenever that changes.
    #[must_use]
    pub fn attendance(&self) -> watch::Receiver<Attendance> {
        self.shared.register.follow()
    }

    /// Have `placing` settle where the session goes on when a client asks before its first
    /// message. Without it the session stays where it is.
    #[must_use]
    pub fn placed_by(self, placing: Arc<dyn Placing>) -> Self {
        self.shared.place.settled_by(placing);
        self
    }

    /// Have the session's commands reach its person at the surface that connected last, by
    /// what [`Closer::attached_env`](crate::Closer::attached_env) gives for the session.
    /// Without it they do so where this process was started.
    #[must_use]
    pub fn lending(self, attached: AttachedEnv) -> Self {
        let _ = self.shared.attached.set(attached);
        self
    }

    /// Have the clients be told when the session ends with a log that `closer` knows is
    /// short. Without it they are told only that it ended.
    #[must_use]
    pub fn closed_by(self, closer: Closer) -> Self {
        let _ = self.shared.closer.set(closer);
        self
    }

    /// Give each client that opens the session these `warnings` about how it started. The
    /// first ones stay.
    pub fn started_with(&self, warnings: Vec<Warning>) {
        let _ = self.shared.startup.set(warnings);
    }

    /// Serve one client until it leaves or the session ends.
    pub async fn attach<S>(&self, stream: S) -> Left
    where
        S: AsyncRead + AsyncWrite + Send,
    {
        self.serve(stream, self.shared.register.arrives()).await
    }

    async fn serve<S>(&self, stream: S, arriving: Counted) -> Left
    where
        S: AsyncRead + AsyncWrite + Send,
    {
        let (read, write) = tokio::io::split(stream);
        let (read, write) = (Box::pin(read), Box::pin(write));
        let out = Outbound::new();
        let writing = out.write_to(write);
        let client = Served::new(Arc::clone(&self.shared), out.clone(), arriving);
        let serving = client.serve(Reader::new(read, MESSAGE_MOST));
        futures::pin_mut!(serving, writing);
        tokio::select! {
            left = &mut serving => {
                out.close();
                // A client that has stopped reading is not waited for.
                let _ = tokio::time::timeout(PATIENCE, writing).await;
                left
            }
            // Nothing reaches it any more, but what it asked before it went still counts, such
            // as to stop a host that hung. A client that is gone has an end to read up to.
            _ = &mut writing => tokio::time::timeout(PATIENCE, serving)
                .await
                .unwrap_or(Left::Lost),
        }
    }

    /// Listen at `path`, where only this user can connect. [`socket_path`] names one.
    ///
    /// Must be called on the runtime that will [`serve`](Listener::serve) it. A file
    /// already at `path` is replaced.
    pub fn listen(&self, path: &Path) -> Result<Listener> {
        let listener = socket::bind_private(path).map_err(|error| {
            let (step, error) = match error {
                BindError::Folder(error) => ("its folder could not be made", error),
                BindError::NotPrivate(error) => ("its folder is not private to this user", error),
                BindError::Bind(error) => ("it could not be bound", error),
                BindError::Restrict(error) => ("it could not be restricted to this user", error),
            };
            Error::Other(format!(
                "the session's socket {} is not open: {step}: {error}",
                path.display()
            ))
        })?;
        let (door, asked) = Door::new();
        Ok(Listener {
            server: self.clone(),
            listener,
            path: path.to_owned(),
            door,
            asked,
        })
    }
}

/// A new path for a session's socket, beside the ones sessions run their commands over.
#[must_use]
pub fn socket_path() -> PathBuf {
    socket::socket_path()
}

/// A socket clients in other processes connect to. Dropping it takes the socket away.
pub struct Listener {
    server: Server,
    listener: UnixListener,
    path: PathBuf,
    door: Door,
    asked: mpsc::UnboundedReceiver<Shut>,
}

impl std::fmt::Debug for Listener {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Listener")
            .field("server", &self.server)
            .field("path", &self.path)
            .finish_non_exhaustive()
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

impl Listener {
    /// Where the socket is.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// What is served there.
    #[must_use]
    pub fn server(&self) -> Server {
        self.server.clone()
    }

    /// What shuts it before the session ends.
    #[must_use]
    pub fn door(&self) -> Door {
        self.door.clone()
    }

    /// Serve every client that connects, until the session has ended and each of them
    /// has been told.
    pub async fn serve(mut self) {
        let shared = Arc::clone(&self.server.shared);
        let room = Arc::new(Semaphore::new(CLIENTS_MOST));
        let mut clients = JoinSet::new();
        let mut look = tokio::time::interval(STATE_EVERY);
        let mut moved = None;
        let shut = loop {
            tokio::select! {
                accepted = self.listener.accept() => {
                    let Ok((stream, _)) = accepted else {
                        // Out of files, most likely. The next one may find some.
                        tokio::time::sleep(Duration::from_millis(10)).await;
                        continue;
                    };
                    self.take_in(stream, &room, &mut clients);
                }
                Some(Shut { needs, decide, told }) = self.asked.recv() => {
                    // Whoever has connected already is there, whether or not they were
                    // taken in.
                    while let Some(Ok((stream, _))) = self.listener.accept().now_or_never() {
                        self.take_in(stream, &room, &mut clients);
                    }
                    let now = shared.register.now();
                    if now.arriving == 0 && !needs(&now) && decide.await {
                        break Some(told);
                    }
                    let _ = told.send(false);
                }
                _ = look.tick() => {
                    if shared.session.activity().ended {
                        break None;
                    }
                    let Some(left) = shared.moved_to() else {
                        continue;
                    };
                    // Its clients are given the time to go to the other session, and those
                    // that run a command as long as that takes.
                    let since: Instant = *moved.get_or_insert_with(Instant::now);
                    let commands = shared.register.now().commands;
                    let waited = since.elapsed() >= PATIENCE && commands == 0;
                    if clients.is_empty() || waited || left.session.activity().ended {
                        let session = Arc::clone(&shared.session);
                        let sessions = shared.frontend.sessions();
                        // It did nothing, so there is nothing it could fail to keep.
                        let _ = sessions.close(session, EndReason::Completed).await;
                        break None;
                    }
                }
                Some(_) = clients.join_next(), if !clients.is_empty() => {}
            }
        };
        // First, so that whoever connects from here on is turned away at once, and not
        // left without an answer until the last client is gone.
        drop(self);
        shared.place.stop();
        if let Some(told) = shut {
            let _ = told.send(true);
        }
        while !shared.session.activity().ended {
            tokio::select! {
                _ = look.tick() => {}
                Some(_) = clients.join_next(), if !clients.is_empty() => {}
            }
        }
        // The process ends after this, and would leave what a command does half done. Its
        // client may be gone already.
        let mut commands = shared.register.follow();
        let _ = tokio::time::timeout(COMMAND_PATIENCE, commands.wait_for(|now| now.commands == 0))
            .await;
        let gone = async { while clients.join_next().await.is_some() {} };
        tokio::select! {
            () = gone => {}
            () = shared.outlasted(PATIENCE * 2) => {}
        }
        // What is being made for a move is taken away again, or becomes the session to go on
        // with. The process must not end before that.
        drop(shared.ready().await);
    }

    fn take_in(&self, stream: UnixStream, room: &Arc<Semaphore>, clients: &mut JoinSet<()>) {
        // The folder already keeps others out. This is what is left if its mode is
        // changed under a running host.
        if !socket::same_user(&stream).unwrap_or(false) {
            return;
        }
        let Ok(seat) = Arc::clone(room).try_acquire_owned() else {
            return;
        };
        let server = self.server.clone();
        // Counted here, since its task may be a while in starting.
        let arriving = server.shared.register.arrives();
        clients.spawn(async move {
            server.serve(stream, arriving).await;
            drop(seat);
        });
    }
}

impl Shared {
    /// Who takes a message of a client, and what goes with it: what the client sent after
    /// it waits until the session has it.
    fn takes(&self, turn: Turn, typed_in: Option<SessionId>) -> (Arc<dyn SessionHandle>, Remote) {
        let session = Arc::clone(&turn.ready.host.session);
        // What comes by way of a session that has moved was typed in that one.
        let passed_on = self.moved_to().map(|_| self.session.id());
        (session, Remote::new(turn, passed_on.or(typed_in)))
    }

    /// Stop everything and end the session.
    async fn end(self: &Arc<Self>) -> Result<()> {
        self.place.stop();
        let Ready { host, .. } = self.ready().await;
        let session = Arc::clone(&host.session);
        let reason = if session.activity().busy {
            EndReason::Interrupted
        } else {
            EndReason::Completed
        };
        host.frontend.sessions().close(session, reason).await
    }

    /// [`end`](Self::end) for a client that leaves, when nobody else is there. While a surface
    /// is, only the turn stops. `counted` says whether the client is one of those who are.
    /// Whether the session goes on.
    async fn end_unless_shared(self: &Arc<Self>, counted: bool) -> Result<bool> {
        let left = self.ready().await.host;
        let mut people = self.register.now().people();
        if !Arc::ptr_eq(self, &left) {
            people += left.register.now().people();
        }
        if people > usize::from(counted) {
            return self.running().await.interrupt().await.map(|()| true);
        }
        self.end().await.map(|()| false)
    }

    /// The session that is at work, if any is. While it is not settled which one that will
    /// be, nothing is.
    pub(super) async fn running(self: &Arc<Self>) -> Arc<dyn SessionHandle> {
        Arc::clone(&self.ready().await.host.session)
    }

    /// Wait until the session is over for as long as `patience`. What it passed on to the
    /// one that took its place is waited for while that one can still do it.
    async fn outlasted(&self, patience: Duration) {
        if let Some(moved) = self.moved_to() {
            while !moved.session.activity().ended {
                tokio::time::sleep(STATE_EVERY).await;
            }
        }
        tokio::time::sleep(patience).await;
    }
}

/// A call that has been answered.
struct Done {
    id: u64,
    /// See [`CallFacts::in_place`].
    ordered: bool,
    answer: std::result::Result<String, RpcError>,
    /// What only the loop can do about it.
    then: Then,
}

enum Then {
    Nothing,
    /// The answer was the welcome, and what follows it depends on how it went.
    Greeted(Greeting),
    /// The events of an agent, or of the session.
    Follow(Option<String>, EventStream),
    /// The conversation as blocks, of an agent or of the session.
    FollowView(Option<String>, ViewStream, Arc<dyn ViewPages>),
    /// How the pull requests stand by the answer, which is what the client knows from then on.
    Pulls(AutoMergeStatus),
    Finish,
}

/// What a client is owed in its place: the events made by a time, then what had changed
/// around the conversation by then, then an answer.
struct Due {
    at: u64,
    /// Nothing for a client that has not been greeted.
    state: Option<State>,
    answer: Option<Done>,
}

/// The conversation as blocks, as one client is given it.
struct View {
    changes: Fuse<ViewStream>,
    pages: Arc<dyn ViewPages>,
}

/// Why serving stopped.
enum Stopped {
    Left(Left),
    /// The other side sent what cannot be read.
    Unreadable(WireError),
}

/// One client being served.
struct Served {
    shared: Arc<Shared>,
    link: Arc<Link>,
    out: Outbound,
    files: Arc<Files>,
    paging: Paging,
    /// Held by each message from its arrival until it is in the session's own line.
    turnstile: Arc<tokio::sync::Mutex<()>>,
    agents_turnstiles: agents::Turnstiles,
    greeting: Greeting,
    role: Role,
    /// Whether it said that it draws what widgets show, as a surface.
    draws_widgets: bool,
    /// Whether the client is of this host's version.
    same_version: bool,
    calls: FuturesUnordered<BoxFuture<'static, Done>>,
    /// What there was no room for yet, oldest first.
    due: VecDeque<Due>,
    /// Nothing follows what is due, so it is given whether or not there is room.
    closing: bool,
    /// The session's events, once the client has asked to be given them.
    events: Option<Fuse<EventStream>>,
    /// The conversation as blocks, once the client has asked for that.
    view: Option<View>,
    /// The agents it has open beside it.
    agents: Vec<Followed>,
    /// Those whose conversation it has open as blocks.
    agent_views: Vec<AgentView>,
    /// What the client knows of what surrounds the conversation.
    told: State,
    told_commands: Told,
    slash: Option<Slash>,
    /// Stops the handoff that this client asked for last.
    writing: CancellationToken,
    /// The session that what this client sends next was typed in, if not this one.
    typed_in: Option<SessionId>,
    giver: Arc<Giver>,
    browser: Arc<Offer>,
    canvases: Arc<Shows>,
    commands: Arc<commanding::Running>,
    /// Whether it was told that another session took the place of this one.
    sent_along: bool,
    /// What it knows of the session's pull requests, once it has read them.
    pulls_told: Option<AutoMergeStatus>,
}

/// What a client is to the session.
enum Role {
    /// It has not said yet.
    Arriving { _counted: Counted },
    /// A person's screen.
    Surface {
        screen: Screen,
        /// What the session's commands have of its environment.
        lends: Option<Presence>,
    },
    /// It only looks.
    Preview { _counted: Counted },
    /// A script, or a client that can only leave.
    Apart,
}

impl Role {
    fn screen(&self) -> Option<&Screen> {
        match self {
            Self::Surface { screen, .. } => Some(screen),
            _ => None,
        }
    }

    /// Whether [`Attendance::people`] has it.
    fn is_counted(&self) -> bool {
        matches!(self, Self::Arriving { .. } | Self::Surface { .. })
    }

    /// The client asks for something.
    fn asks(&mut self) {
        if let Self::Surface { screen, .. } = self {
            screen.asks();
        }
    }

    /// The client is gone, as `left`. What that means for the session is told by how a surface
    /// went.
    fn goes(&mut self, left: Left) -> Left {
        match std::mem::replace(self, Self::Apart) {
            Self::Surface { screen, .. } => screen.goes(left),
            _ => left,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Greeting {
    Awaited,
    Given,
    /// The client speaks another protocol, so it can only leave or stop the host.
    Mismatched,
}

/// The slash command a client is running.
struct Slash {
    /// The call it was started by.
    id: u64,
    name: String,
    /// Until it has started it always can be, since it has done nothing.
    cancellable: Arc<Mutex<bool>>,
    work: AbortHandle,
}

impl Drop for Served {
    fn drop(&mut self) {
        self.link.close();
    }
}

impl Served {
    fn new(shared: Arc<Shared>, out: Outbound, arriving: Counted) -> Self {
        Self {
            link: Arc::new(Link::new(out.clone(), shared.session.id())),
            shared,
            out,
            files: Arc::default(),
            paging: Paging::default(),
            turnstile: Arc::default(),
            agents_turnstiles: agents::Turnstiles::default(),
            greeting: Greeting::Awaited,
            role: Role::Arriving { _counted: arriving },
            draws_widgets: false,
            same_version: true,
            calls: FuturesUnordered::new(),
            due: VecDeque::new(),
            closing: false,
            events: None,
            view: None,
            agents: Vec::new(),
            agent_views: Vec::new(),
            told: State::default(),
            told_commands: Told::default(),
            slash: None,
            writing: CancellationToken::new(),
            typed_in: None,
            giver: Arc::default(),
            browser: Arc::default(),
            canvases: Arc::default(),
            commands: Arc::default(),
            sent_along: false,
            pulls_told: None,
        }
    }

    async fn serve<R: AsyncRead + Unpin>(mut self, mut reader: Reader<R>) -> Left {
        match self.serve_until_stopped(&mut reader).await {
            Stopped::Left(left) => self.role.goes(left),
            Stopped::Unreadable(error) => {
                let code = match error {
                    WireError::NotJson(_) => PARSE_ERROR,
                    _ => INVALID_REQUEST,
                };
                let error = RpcError::with_code(code, error.to_string());
                self.out.push(Lane::Quick, encode_refusal(None, &error));
                self.role.goes(Left::Lost)
            }
        }
    }

    async fn serve_until_stopped<R: AsyncRead + Unpin>(
        &mut self,
        reader: &mut Reader<R>,
    ) -> Stopped {
        let greeted_by = Instant::now() + PATIENCE;
        let mut look = tokio::time::interval(STATE_EVERY);
        let mut first_list = self.shared.has_listed.subscribe();
        look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            if let Some(left) = self.give_due() {
                return Stopped::Left(left);
            }
            let full = !self.has_room();
            tokio::select! {
                message = reader.next() => match message {
                    Ok(Some(message)) => {
                        if let Some(done) = self.take(message)
                            && let Some(left) = self.finish(done)
                        {
                            return Stopped::Left(left);
                        }
                    }
                    Ok(None) => return Stopped::Left(Left::Lost),
                    Err(WireError::Io(_)) => return Stopped::Left(Left::Lost),
                    Err(error) => return Stopped::Unreadable(error),
                },
                Some(done) = self.calls.next(), if !self.calls.is_empty() => {
                    if let Some(left) = self.finish(done) {
                        return Stopped::Left(left);
                    }
                }
                item = next(&mut self.events), if self.events.is_some() && !full => match item {
                    Some(item) => self.link.tell(&item),
                    None => return Stopped::Left(self.ended().await),
                },
                item = next_change(&mut self.view), if self.view.is_some() && !full => match item {
                    Some(item) => tell_change(&self.link, item.change),
                    None => return Stopped::Left(self.ended().await),
                },
                (agent, item) = agents::next(&mut self.agents),
                    if !self.agents.is_empty() && !full => match item {
                        Some(item) => self.link.tell(&ForAgent::new(agent, item)),
                        None => self.closed(&agent),
                    },
                (agent, item) = agents::next_change(&mut self.agent_views),
                    if !self.agent_views.is_empty() && !full => match item {
                        Some(item) => self.link.tell(&AgentViewed::new(agent, item.change)),
                        None => self.view_ended(&agent),
                    },
                () = self.out.below(UNREAD_MOST), if full => {}
                // A client that opens the session waits for the agents it has.
                Ok(()) = first_list.changed() => self.tell_state(),
                _ = look.tick() => {
                    if self.greeting == Greeting::Awaited {
                        if Instant::now() >= greeted_by {
                            return Stopped::Left(Left::Lost);
                        }
                        continue;
                    }
                    self.shared.look_at_agents();
                    self.tell_state();
                    self.tell_pulls();
                    self.send_along();
                    // A client that follows the events is given the last of them first.
                    if self.events.is_none()
                        && self.view.is_none()
                        && self.shared.session.activity().ended {
                        return Stopped::Left(self.ended().await);
                    }
                }
            }
        }
    }

    /// The session has ended: answer what is still being asked, and say so.
    ///
    /// Whatever is slow about that shares one deadline, once a command that the client runs is
    /// over. All clients together are waited for only so long, and one that has not been told by
    /// then takes its host for lost.
    async fn ended(&mut self) -> Left {
        self.closing = true;
        // A command that waits for the person would hold up its own ending.
        self.link.close();
        // One that ends the session has the rest of its work to do, and to report.
        let _ = tokio::time::timeout(COMMAND_PATIENCE, async {
            while self.slash.is_some()
                && let Some(done) = self.calls.next().await
            {
                let _ = self.finish(done);
            }
        })
        .await;
        let by = tokio::time::Instant::now() + PATIENCE;
        let shared = Arc::clone(&self.shared);
        let answered = async {
            while let Some(done) = self.calls.next().await {
                let _ = self.finish(done);
            }
        };
        tokio::select! {
            () = answered => {}
            () = shared.outlasted(PATIENCE) => {}
        }
        self.tell_events(u64::MAX);
        while let Some(followed) = self.agents.first() {
            let agent = followed.agent.clone();
            self.closed(&agent);
        }
        let viewed = self.agent_views.iter().filter(|it| it.changes.is_some());
        let viewed: Vec<_> = viewed.map(|it| it.agent.clone()).collect();
        for agent in viewed {
            self.view_ended(&agent);
        }
        // Its agents ended with it, which the last listing may be too old to say.
        let _ = tokio::time::timeout_at(by, self.shared.list_agents_now()).await;
        let short = self.shared.closer.get().and_then(Closer::log_failure);
        if let Some(failure) = short.filter(|_| self.greeting == Greeting::Given) {
            // The last thing before the ending, which is what tells the client that this is
            // why.
            self.link.tell(&WarnParams::new(
                self.link.session(),
                unlogged(failure).to_string(),
                "check that the session directory is writable, then resume the session",
            ));
        }
        self.owe(None, true);
        self.give_due();
        Left::Ended
    }

    /// Have the client go to the session that took the place of this one. One that runs a
    /// command is told after it: until then a session to show is what the command asks for.
    fn send_along(&mut self) {
        let runs_one = self.slash.is_some() || !self.due.is_empty();
        if self.sent_along || runs_one || self.greeting != Greeting::Given {
            return;
        }
        let Some(moved) = self.shared.moved_to() else {
            return;
        };
        self.sent_along = true;
        let link = Arc::clone(&self.link);
        let to = SwitchTo::Stored(StoredSession::new(moved.session.id().as_str()));
        // One that cannot go is told soon that this session is over.
        tokio::spawn(async move { drop(link.ask(&to).await) });
    }

    /// The session of an agent the client has open closed, and was told whole.
    fn closed(&mut self, agent: &str) {
        self.agents.retain(|followed| followed.agent != agent);
        self.link.tell(&AgentClosed::new(agent));
    }

    /// Nothing more happens to the blocks of `agent`, which the client can still read.
    fn view_ended(&mut self, agent: &str) {
        if let Some(view) = self.agent_views.iter_mut().find(|it| it.agent == agent) {
            view.changes = None;
        }
        self.link.tell(&AgentClosed::new(agent));
    }

    fn has_room(&self) -> bool {
        self.closing || self.out.waiting() < UNREAD_MOST
    }

    /// Tell the client what changed around the conversation since it was last told. One
    /// that is behind is told once it has caught up: what it knows is compared then too.
    fn tell_state(&mut self) {
        if self.due.is_empty() && self.has_room() {
            self.owe(None, false);
            self.give_due();
        }
    }

    /// Answer a call, and say whether the client is done with.
    fn finish(&mut self, done: Done) -> Option<Left> {
        if self.slash.as_ref().is_some_and(|slash| slash.id == done.id) {
            self.slash = None;
        }
        if done.ordered {
            self.closing |= matches!(done.then, Then::Finish);
            self.owe(Some(done), false);
            self.give_due()
        } else {
            self.tell_state();
            self.give(done)
        }
    }

    /// Owe the client what surrounds the conversation as it is now, behind every event the
    /// session has made, and with it an `answer`: a client that was told its message is
    /// queued should not read after it that the session is idle.
    ///
    /// A client stops at the ending, so that is said only when it is `over`. Until then
    /// the session is ending, which is work.
    fn owe(&mut self, answer: Option<Done>, over: bool) {
        // The events that follow a moment are given only after it, and the state can be of
        // a time when some of them were made. It is told once they have been.
        let follow = answer
            .as_ref()
            .is_some_and(|done| matches!(done.then, Then::Follow(..) | Then::FollowView(..)));
        let state = (self.greeting == Greeting::Given && !follow).then(|| {
            let shared = &self.shared;
            shared.surfaces.catch_up(&shared.frontend, &shared.session);
            let screen = self.role.screen();
            let looks = self.draws_widgets && screen.is_some_and(Screen::has_view);
            let mut state =
                shared
                    .surfaces
                    .read(&self.shared.session, &mut self.told_commands, looks);
            if let Some(activity) = &mut state.activity {
                activity.phase = match activity.phase {
                    _ if over => Phase::Ended,
                    Phase::Ended => Phase::Working,
                    phase => phase,
                };
            }
            state.with_surfaces(Some(self.shared.register.now().surfaces))
        });
        // After the state is read, so that it is never ahead of the events before it.
        let at = unix_us();
        self.due.push_back(Due { at, state, answer });
    }

    /// Give what is due for as long as there is room, and say whether the client is done
    /// with.
    fn give_due(&mut self) -> Option<Left> {
        while let Some(at) = self.due.front().map(|due| due.at)
            && self.tell_events(at)
            && let Some(due) = self.due.pop_front()
        {
            if let Some(state) = due.state
                && let Some(change) = state.changes_since(&self.told)
            {
                // What it knows is kept as it was read, to be compared with the next.
                self.told.merge(change.clone());
                let session = &self.shared.session;
                let clean = |text: &str| session.redact_text(text);
                self.link.tell(&redacted(change, clean));
            }
            if let Some(answer) = due.answer
                && let Some(left) = self.give(answer)
            {
                return Some(left);
            }
        }
        None
    }

    /// Tell the client the events made by `at`, of the session and of each agent it has
    /// open, and say whether there was room for all of them.
    fn tell_events(&mut self, at: u64) -> bool {
        let (link, out, closing) = (&self.link, &self.out, self.closing);
        let room = || closing || out.waiting() < UNREAD_MOST;
        room()
            && self
                .events
                .as_mut()
                .is_none_or(|events| drain(events, at, room, |item| link.tell(&item)))
            && self.view.as_mut().is_none_or(|view| {
                drain(&mut view.changes, at, room, |item| {
                    tell_change(link, item.change)
                })
            })
            && self.agents.iter_mut().all(|Followed { agent, events }| {
                drain(events, at, room, |item| {
                    link.tell(&ForAgent::new(agent.clone(), item));
                })
            })
            && self.agent_views.iter_mut().all(|view| {
                let AgentView { agent, changes, .. } = view;
                changes.as_mut().is_none_or(|changes| {
                    drain(changes, at, room, |item| {
                        link.tell(&AgentViewed::new(agent.clone(), item.change));
                    })
                })
            })
    }

    fn give(&mut self, done: Done) -> Option<Left> {
        let Done {
            id,
            ordered,
            answer,
            then,
        } = done;
        let answer = answer.unwrap_or_else(|error| {
            let session = &self.shared.session;
            encode_refusal(Some(id), &clean(error, |text| session.redact_text(text)))
        });
        let lane = if ordered { Lane::Ordered } else { Lane::Quick };
        self.out.push(lane, answer);
        match then {
            Then::Nothing => None,
            Then::Follow(agent, events) => {
                let events = events.fuse();
                match agent {
                    None => self.events = Some(events),
                    Some(agent) => {
                        self.agents.retain(|followed| followed.agent != agent);
                        self.agents.push(Followed { agent, events });
                    }
                }
                self.tell_state();
                None
            }
            Then::FollowView(agent, changes, pages) => {
                let changes = changes.fuse();
                match agent {
                    None => self.view = Some(View { changes, pages }),
                    Some(agent) => {
                        self.agent_views.retain(|view| view.agent != agent);
                        let changes = Some(changes);
                        self.agent_views.push(AgentView {
                            agent,
                            changes,
                            pages,
                        });
                    }
                }
                self.tell_state();
                None
            }
            Then::Greeted(greeting) => {
                self.greeting = greeting;
                if greeting == Greeting::Given {
                    self.shared.look_at_agents();
                }
                self.tell_state();
                None
            }
            Then::Pulls(looked) => {
                self.pulls_told = Some(looked);
                None
            }
            Then::Finish => Some(Left::Deliberately),
        }
    }

    /// Take in one message. A call that was answered at once is handed back; one that
    /// was not goes on in `calls`.
    fn take(&mut self, message: Incoming) -> Option<Done> {
        match message {
            Incoming::Call { id, method, params } => self.call(id, &method, &params),
            Incoming::Reply { id, result } => {
                self.link.answered(id, result);
                None
            }
            Incoming::Malformed {
                id: Some(id),
                message,
            } => Some(refused(id, INVALID_REQUEST, message)),
            // A client tells a host nothing, and there is no one to refuse.
            Incoming::Tell { .. } | Incoming::Malformed { id: None, .. } => None,
        }
    }

    fn call(&mut self, id: u64, method: &str, params: &RawValue) -> Option<Done> {
        let allowed = match self.greeting {
            Greeting::Given => method != Hello::METHOD,
            Greeting::Awaited => matches!(method, Hello::METHOD | Stop::METHOD),
            Greeting::Mismatched => matches!(method, Leave::METHOD | Stop::METHOD),
        };
        if !allowed {
            let problem = match self.greeting {
                Greeting::Given => "this connection has been greeted already".to_owned(),
                Greeting::Awaited => format!("say {} first", Hello::METHOD),
                Greeting::Mismatched => format!(
                    "this host speaks protocol {PROTOCOL}: stop it, and open the session again"
                ),
            };
            return Some(refused(id, NOT_GREETED, problem));
        }
        if self.greeting == Greeting::Given && method != Leave::METHOD {
            self.role.asks();
        }
        // Before anything of it is done: a call that has begun cannot be given back.
        let most = match method {
            Interrupt::METHOD | Stop::METHOD => CALLS_MOST + ENDING_CALLS_MOST,
            _ => CALLS_MOST,
        };
        if self.calls.len() >= most {
            let problem = format!("{most} calls of this client still wait for their answers");
            return Some(Done {
                id,
                ordered: false,
                answer: Err(RpcError::failed(&Error::Invalid(problem))),
                then: Then::Nothing,
            });
        }
        // Before the method is looked at, and for every one: a field that is not known is
        // ignored, and what was meant for an agent would be done to the session.
        match serde_json::from_str::<About>(params.get()) {
            Ok(About { agent: Some(agent) }) => return self.about(id, method, agent, params),
            Ok(About { agent: None }) => {}
            Err(error) => {
                return Some(refused(id, INVALID_PARAMS, format!("{method}: {error}")));
            }
        }
        let shared = Arc::clone(&self.shared);
        let session = Arc::clone(&shared.session);
        let files = Arc::clone(&self.files);
        let turnstile = Arc::clone(&self.turnstile);
        let out = self.out.clone();
        match method {
            Hello::METHOD => match parsed::<Hello>(params) {
                Ok(hello) => self.greet(id, &hello),
                Err(error) => Some(answered::<Hello>(id, Err(error))),
            },
            Open::METHOD => self.start(id, params, None, |open: Open| async move {
                let mut watched = session.watch(from(open)).await?;
                watched.moment.warnings = shared.startup();
                Ok(watched)
            }),
            ViewOpen::METHOD => self.view(id, params, None, |open: ViewOpen| async move {
                let mut viewed = session.view(open.limit.unwrap_or(VIEW_LIMIT)).await?;
                viewed.moment.warnings = shared.startup();
                Ok(viewed)
            }),
            ReadBlocks::METHOD => {
                let pages = self.view.as_ref().map(|view| &view.pages);
                let page = parsed::<ReadBlocks>(params).and_then(|asked| page_of(pages, asked));
                self.give_page(id, page);
                None
            }
            ViewClose::METHOD => {
                let closed = parsed::<ViewClose>(params).map(|_| self.view = None);
                Some(answered::<ViewClose>(
                    id,
                    closed.map(|()| EmptyResult::new()),
                ))
            }
            CheckPermissions::METHOD => {
                self.run(id, params, |asked: CheckPermissions| async move {
                    session.check_permissions(&asked.line).await
                })
            }
            CheckGlob::METHOD => self.run(id, params, |asked: CheckGlob| async move {
                permission::check_glob(&*session, asked).await
            }),
            History::METHOD => self.run(id, params, |asked: History| async move {
                session.history(asked.before, page(asked.limit)).await
            }),
            Place::METHOD => {
                // Now, so that it is for what the client sends after this.
                if let Ok(asked) = parsed::<Place>(params) {
                    self.typed_in = asked.from;
                }
                self.run(id, params, |_: Place| shared.settle())
            }
            SendInput::METHOD => {
                let typed_in = self.typed_in.take();
                self.run(id, params, |sent: SendInput| async move {
                    let _named = files.named(&sent.attachments);
                    let turn = shared.turn(turnstile).await;
                    let attached = files.input(String::new(), &sent.attachments)?.attachments;
                    let input = sent.message.into_input(attached);
                    let (session, remote) = shared.takes(turn, typed_in);
                    let turn = REMOTE.scope(remote, session.send(input)).await?;
                    shared.place.begun();
                    Ok(Sent::new(turn))
                })
            }
            SteerInput::METHOD => {
                let typed_in = self.typed_in.take();
                self.run(id, params, |sent: SteerInput| async move {
                    let _named = files.named(&sent.attachments);
                    let turn = shared.turn(turnstile).await;
                    let attached = files.input(String::new(), &sent.attachments)?.attachments;
                    let input = sent.message.into_input(attached);
                    let (session, remote) = shared.takes(turn, typed_in);
                    let delivery = REMOTE.scope(remote, session.steer(input)).await?;
                    shared.place.begun();
                    steered(delivery)
                })
            }
            TakeQueued::METHOD => self.run(id, params, |asked: TakeQueued| async move {
                // A client this far behind may never read the answer, and the message
                // would be nowhere: it stays in the queue until the answer can go out.
                out.below(UNREAD_MOST).await;
                files.have_room()?;
                let left = shared.ready().await;
                let input = left.host.session.take_queued(&asked.queue_id).await?;
                let (message, attached) = MessageBody::of(input);
                let keep = move || attached.into_iter().map(|file| files.keep(file)).collect();
                let kept = blocking(keep).await?;
                Ok(Taken::of(message, kept))
            }),
            DropQueued::METHOD => self.run(id, params, |asked: DropQueued| async move {
                let left = shared.ready().await;
                left.host.session.drop_queued(&asked.queue_id).await?;
                Ok(EmptyResult::new())
            }),
            SendUnsent::METHOD => self.run(id, params, |asked: SendUnsent| async move {
                let (session, remote) = shared.takes(shared.turn(turnstile).await, None);
                let turn = REMOTE
                    .scope(remote, session.send_unsent(&asked.queue_id))
                    .await?;
                shared.place.begun();
                Ok(Sent::new(turn))
            }),
            RetryTurn::METHOD => self.run(id, params, |_: RetryTurn| async move {
                let (session, remote) = shared.takes(shared.turn(turnstile).await, None);
                let turn = REMOTE.scope(remote, session.retry_turn()).await?;
                shared.place.begun();
                Ok(Sent::new(turn))
            }),
            SetBudget::METHOD => self.run(id, params, |set: SetBudget| async move {
                let cost = set.cost_micros().map_err(Error::Invalid)?;
                let left = shared.ready().await;
                left.host.session.set_budget(cost).await?;
                Ok(EmptyResult::new())
            }),
            Attach::METHOD => self.run(
                id,
                params,
                // It is decoded and hashed, which takes a while for a large one.
                |file: Attach| async move { blocking(move || files.upload(&file)).await? },
            ),
            ReleaseAttachment::METHOD => {
                self.run(id, params, |asked: ReleaseAttachment| async move {
                    files.release(&asked.attachment_id);
                    Ok(EmptyResult::new())
                })
            }
            Interrupt::METHOD => self.run(id, params, |asked: Interrupt| async move {
                let mut session = shared.running().await;
                // A message sent before it that still keeps its files has not reached the
                // session. Behind a turn it would wait, and the turn is what this is for.
                if session.activity().turn_ms.is_none() {
                    drop(turnstile.lock_owned().await);
                    // Another client can have had the session moved meanwhile.
                    session = shared.running().await;
                }
                match asked.run {
                    true => session.interrupt_run().await?,
                    false => session.interrupt().await?,
                }
                if asked.jobs
                    && let Some(background) = session.background()
                {
                    background.stop_all().await?;
                }
                Ok(EmptyResult::new())
            }),
            RunShell::METHOD => self.run(id, params, |asked: RunShell| async move {
                let turn = shared.turn(turnstile).await;
                let (session, remote) = shared.takes(turn, None);
                let started = REMOTE
                    .scope(remote, session.run_shell(&asked.command))
                    .await?;
                shared.place.begun();
                Ok(ShellStarted::new(started))
            }),
            Set::METHOD => self.run(id, params, |set: Set| async move {
                let Turn { ready, line } = shared.turn(turnstile).await;
                let setting = change(&*ready.host.session, set);
                asked_first(setting, line).await?;
                Ok(EmptyResult::new())
            }),
            ForkTake::METHOD => self.run(id, params, |take: ForkTake| async move {
                // Not in turn: a message before it can wait for the take to be over.
                let left = shared.ready().await;
                left.host.session.record_take(take).await?;
                Ok(EmptyResult::new())
            }),
            Reload::METHOD => self.run(id, params, |_: Reload| async move {
                let Turn { ready, line } = shared.turn(turnstile).await;
                // In a task of its own: the session reloads for every client, whether
                // or not the one that asked is still there at the end of it.
                let reloaded = tokio::spawn(async move {
                    let host = &ready.host;
                    let report = asked_first(host.session.reload(), line).await?;
                    host.surfaces.refresh(&host.frontend, &host.session);
                    Ok(report)
                });
                reloaded
                    .await
                    .map_err(|error| Error::Other(format!("the reload was cut short: {error}")))?
            }),
            Apply::METHOD => self.run(id, params, |_: Apply| async move {
                let Turn { ready, line } = shared.turn(turnstile).await;
                // In a task of its own, as a reload is.
                let applied = tokio::spawn(async move {
                    asked_first(ready.host.session.apply_config(), line).await
                });
                applied
                    .await
                    .map_err(|error| Error::Other(format!("the reload was cut short: {error}")))?
            }),
            GiveServers::METHOD => {
                let giver = Arc::clone(&self.giver);
                self.run(id, params, |give: GiveServers| async move {
                    let Turn { ready, line } = shared.turn(turnstile).await;
                    // In a task of its own, as a reload is.
                    let given = tokio::spawn(async move {
                        asked_first(giver.give(&ready.host, give.servers), line).await
                    });
                    given.await.map_err(|error| {
                        Error::Other(format!("the reload was cut short: {error}"))
                    })?
                })
            }
            OfferBrowser::METHOD => {
                let (browser, link) = (Arc::clone(&self.browser), Arc::clone(&self.link));
                self.run(id, params, |offer: OfferBrowser| async move {
                    browser.make(&offer, &shared.frontend, link)
                })
            }
            OfferCanvases::METHOD => {
                let (canvases, link) = (Arc::clone(&self.canvases), Arc::clone(&self.link));
                self.run(id, params, |offer: OfferCanvases| async move {
                    canvases.make(&offer, &shared.frontend, link)
                })
            }
            ListCanvases::METHOD => self.run(id, params, |_: ListCanvases| async move {
                Kept::of(&shared.frontend, &session)?.list()
            }),
            ReadCanvas::METHOD => self.run(id, params, |asked: ReadCanvas| async move {
                Kept::of(&shared.frontend, &session)?.read(asked).await
            }),
            KeepForCanvas::METHOD => self.run(id, params, |kept: KeepForCanvas| async move {
                Kept::of(&shared.frontend, &session)?.keep(kept)
            }),
            KeepDrawing::METHOD => self.run(id, params, |kept: KeepDrawing| async move {
                Kept::of(&shared.frontend, &session)?.keep_drawing(kept)
            }),
            SetCanvasIcon::METHOD => self.run(id, params, |asked: SetCanvasIcon| async move {
                Kept::of(&shared.frontend, &session)?.set_icon(asked)
            }),
            AllowCanvasSite::METHOD => self.run(id, params, |asked: AllowCanvasSite| async move {
                let left = shared.ready().await.host;
                Kept::of(&left.frontend, &left.session)?.allow(asked)
            }),
            CallCanvas::METHOD => self.run(id, params, |call: CallCanvas| async move {
                let left = shared.ready().await.host;
                Kept::of(&left.frontend, &left.session)?.call(call).await
            }),
            OpenCanvas::METHOD => self.run(id, params, |asked: OpenCanvas| async move {
                Kept::of(&shared.frontend, &session)?.open(asked).await
            }),
            CloseCanvas::METHOD => self.run(id, params, |asked: CloseCanvas| async move {
                Kept::of(&shared.frontend, &session)?.close(&asked)
            }),
            ListMcpViews::METHOD => self.run(id, params, |_: ListMcpViews| async move {
                Views::of(&shared.frontend, &session)?.list()
            }),
            ReadMcpView::METHOD => self.run(id, params, |asked: ReadMcpView| async move {
                Views::of(&shared.frontend, &session)?.read(asked).await
            }),
            AllowMcpViewSites::METHOD => {
                self.run(id, params, |said: AllowMcpViewSites| async move {
                    let left = shared.ready().await.host;
                    Views::of(&left.frontend, &left.session)?.allow_sites(&said)
                })
            }
            // What a server was asked to change is in the log, also when the client has left.
            CallFromMcpView::METHOD => match parsed::<CallFromMcpView>(params) {
                Ok(call) => self.own::<CallFromMcpView, _>(id, async move {
                    let left = shared.ready().await.host;
                    let made = async { Views::of(&left.frontend, &left.session)?.call(call).await };
                    made.await.map_err(|error| RpcError::failed(&error))
                }),
                Err(error) => Some(answered::<CallFromMcpView>(id, Err(error))),
            },
            ReadForMcpView::METHOD => self.run(id, params, |asked: ReadForMcpView| async move {
                Views::of(&shared.frontend, &session)?.fetch(asked).await
            }),
            PinMcpView::METHOD => self.run(id, params, |asked: PinMcpView| async move {
                let left = shared.ready().await.host;
                Views::of(&left.frontend, &left.session)?.pin(&asked)
            }),
            OfferCommands::METHOD => {
                let (commands, link) = (Arc::clone(&self.commands), Arc::clone(&self.link));
                self.run(id, params, |_: OfferCommands| async move {
                    commands.offer(&shared.frontend, link)
                })
            }
            AskForBrowser::METHOD => {
                let browser = Arc::clone(&self.browser);
                self.run(id, params, |asked: AskForBrowser| async move {
                    browser.ask(asked).await
                })
            }
            Answer::METHOD => {
                let link = Arc::clone(&self.link);
                self.run(id, params, |answer: Answer| async move {
                    match answer {
                        Answer::Approval {
                            approval_id,
                            decision,
                        } => session.resolve_approval(&approval_id, decision).await?,
                        Answer::Question { question_id, reply } => {
                            session.resolve_question(&question_id, reply).await?;
                        }
                        Answer::Permission {
                            permission_id,
                            answer,
                        } => permission::answer(shared, link, permission_id, answer).await?,
                        Answer::Grant { grant_id, decision } => {
                            session.resolve_grant(&grant_id, decision).await?
                        }
                        _ => return Err(Error::Invalid("that answers nothing".to_owned())),
                    }
                    Ok(EmptyResult::new())
                })
            }
            RunSlash::METHOD => match parsed::<RunSlash>(params) {
                Ok(line) => self.slash(id, line),
                Err(error) => Some(answered::<RunSlash>(id, Err(error))),
            },
            CancelSlash::METHOD => Some(answered::<CancelSlash>(
                id,
                self.cancel().map_err(|error| RpcError::failed(&error)),
            )),
            ReadDetail::METHOD => {
                let link = Arc::clone(&self.link);
                self.run(id, params, |asked: ReadDetail| async move {
                    // A detail is made by a closure that may read a file.
                    blocking(move || link.detail(asked)).await?
                })
            }
            FindInPage::METHOD => {
                let link = Arc::clone(&self.link);
                self.run(id, params, |asked: FindInPage| async move {
                    blocking(move || link.find(&asked)).await?
                })
            }
            ActOnPage::METHOD => {
                let link = Arc::clone(&self.link);
                self.run(id, params, |asked: ActOnPage| async move {
                    link.act(asked).await?;
                    Ok(EmptyResult::new())
                })
            }
            PreviewAnswer::METHOD => {
                let link = Arc::clone(&self.link);
                self.run(id, params, |asked: PreviewAnswer| async move {
                    blocking(move || link.preview(&asked)).await?
                })
            }
            CloseAside::METHOD => {
                let link = Arc::clone(&self.link);
                self.run(id, params, |asked: CloseAside| async move {
                    link.sink(asked.aside_id);
                    Ok(EmptyResult::new())
                })
            }
            ReadData::METHOD => self.run(id, params, |asked: ReadData| async move {
                read_data(session, asked).await
            }),
            ReadContextUse::METHOD => self.run(id, params, |_: ReadContextUse| async move {
                session.context_use().await
            }),
            ReadChangeViews::METHOD => self.run(id, params, |_: ReadChangeViews| async move {
                // The work of each agent is a view too, and a client finds those in the list.
                let ((), views) = tokio::join!(shared.list_agents_now(), session.change_views());
                Ok(ChangeViews::new(views?))
            }),
            ReadChanges::METHOD => self.run(id, params, |asked: ReadChanges| async move {
                session.changes(&asked.view).await
            }),
            ReadSpending::METHOD => self.run(id, params, |_: ReadSpending| async move {
                Ok(Spent::new(session.spending_report().await?))
            }),
            ReadSpendingTotals::METHOD => {
                self.run(id, params, |_: ReadSpendingTotals| async move {
                    Ok(SpentTotals::new(session.spending_totals().await?))
                })
            }
            ReadFileChanges::METHOD => self.run(id, params, |asked: ReadFileChanges| async move {
                let around = asked
                    .around
                    .unwrap_or(servo_agent_plugin_sdk::changes::AROUND);
                session.file_changes(&asked.set, 0, around).await
            }),
            ReadChangedContent::METHOD => {
                self.run(id, params, |asked: ReadChangedContent| async move {
                    let bytes = session.changed_content(&asked.set, 0, asked.side).await?;
                    Ok(blob_part(&bytes, asked.offset))
                })
            }
            ReadCommandChanges::METHOD => {
                self.run(id, params, |asked: ReadCommandChanges| async move {
                    let sets = session.command_changes(&asked.calls).await?;
                    Ok(CommandChanges::new(sets))
                })
            }
            ReadOutput::METHOD => self.run(id, params, |asked: ReadOutput| async move {
                session
                    .read_output(asked.seq, asked.offset, asked.limit)
                    .await
            }),
            ReadBlob::METHOD => {
                let paging = self.paging.clone();
                self.run(id, params, |asked: ReadBlob| async move {
                    let read = session.read_blob(&asked.blob);
                    paging.part(&asked.blob, asked.offset, read).await
                })
            }
            ReadModels::METHOD => self.run(id, params, |asked: ReadModels| async move {
                session.models(asked.refresh).await
            }),
            WriteHandoff::METHOD => {
                self.writing = CancellationToken::new();
                let stopped = self.writing.clone();
                self.run(id, params, |asked: WriteHandoff| async move {
                    let written = session.handoff(&asked.next, &asked.to);
                    let written = stopped.run_until_cancelled_owned(written).await;
                    written.unwrap_or_else(|| {
                        Err(Error::Invalid("the handoff was stopped".to_owned()))
                    })
                })
            }
            AskSession::METHOD => self.run(id, params, |asked: AskSession| async move {
                session.answer_other(&asked).await
            }),
            WaitForSession::METHOD => self.run(id, params, |waits: WaitForSession| async move {
                session.wait_for_end(&waits).await
            }),
            TellSession::METHOD => self.run(id, params, |told: TellSession| async move {
                let (session, remote) = shared.takes(shared.turn(turnstile).await, None);
                let delivery = REMOTE.scope(remote, session.tell_other(&told)).await?;
                shared.place.begun();
                steered(delivery)
            }),
            StopHandoff::METHOD => Some(answered::<StopHandoff>(
                id,
                parsed::<StopHandoff>(params).map(|_| {
                    self.writing.cancel();
                    EmptyResult::new()
                }),
            )),
            Complete::METHOD => self.run(id, params, |asked| complete(shared, asked)),
            PressWidget::METHOD => self.run(id, params, |asked: PressWidget| async move {
                let left = shared.ready().await;
                let widgets = widgets(&left.host).ok_or_else(no_widgets)?;
                let session = Arc::clone(&left.host.session);
                widgets.press(session, &asked.widget, &asked.id).await
            }),
            ReadWidgetPage::METHOD => self.run(id, params, |asked: ReadWidgetPage| async move {
                widgets(&shared)
                    .ok_or_else(no_widgets)?
                    .page(&*session, &asked.widget)
            }),
            ReadAutoMerge::METHOD => {
                let merges = merges(&self.shared);
                let answer = parsed::<ReadAutoMerge>(params).map(|asked| (merges, asked));
                match answer {
                    Ok((Ok(merges), asked)) if asked.refresh => {
                        let work = tokio::spawn(async move { merges.look(session).await });
                        self.go_on(Box::pin(async move {
                            let looked = work.await.unwrap_or_else(|error| Err(cut_short(&error)));
                            pulls_answered(id, looked)
                        }))
                    }
                    Ok((Ok(merges), _)) => Some(pulls_answered(id, Ok(merges.known(&session)))),
                    Ok((Err(error), _)) | Err(error) => Some(pulls_answered(id, Err(error))),
                }
            }
            StartAutoMerge::METHOD => self.steer(id, params, |it, session, asked| async move {
                it.start(session, asked).await
            }),
            OpenOwnPull::METHOD => self.steer(id, params, |it, session, asked| async move {
                it.open(session, asked).await.map(|()| EmptyResult::new())
            }),
            SetAutoMerge::METHOD => self.steer(id, params, |it, session, asked| async move {
                it.set(session, asked).await.map(|()| EmptyResult::new())
            }),
            StopAutoMerge::METHOD => self.steer(id, params, |it, session, asked| async move {
                it.stop(session, asked).await.map(|()| EmptyResult::new())
            }),
            ContinueAutoMerge::METHOD => self.steer(id, params, |it, session, asked| async move {
                it.go_on(session, asked).await.map(|()| EmptyResult::new())
            }),
            MergePull::METHOD => self.steer(id, params, |it, session, asked| async move {
                it.merge(session, asked).await.map(|()| EmptyResult::new())
            }),
            ReadJobs::METHOD => self.on_jobs(id, params, |it, session, _: ReadJobs| async move {
                it.list(session).await
            }),
            ReadJobLog::METHOD => self.on_jobs(id, params, |it, session, asked| async move {
                it.log(session, asked).await
            }),
            StopJob::METHOD => self.on_jobs(id, params, |it, session, asked| async move {
                it.stop(session, asked).await.map(|()| EmptyResult::new())
            }),
            ReadWorkflowRun::METHOD => {
                self.on_workflows(id, params, |it, session, _: ReadWorkflowRun| async move {
                    it.run(session).await
                })
            }
            ReadWorkflowStep::METHOD => {
                self.on_workflows(id, params, |it, session, asked| async move {
                    it.step(session, asked).await
                })
            }
            RepairWorkflowStep::METHOD => {
                self.on_workflows(id, params, |it, session, asked| async move {
                    it.repair(session, asked).await.map(|()| EmptyResult::new())
                })
            }
            StopWorkflow::METHOD => {
                self.on_workflows(id, params, |it, session, _: StopWorkflow| async move {
                    it.stop(session).await.map(|()| EmptyResult::new())
                })
            }
            ResumeWorkflow::METHOD => {
                self.on_workflows(id, params, |it, session, _: ResumeWorkflow| async move {
                    it.resume(session).await.map(|()| EmptyResult::new())
                })
            }
            SaveWorkflow::METHOD => {
                self.on_workflows(id, params, |it, session, asked| async move {
                    it.save(session, asked).await
                })
            }
            Present::METHOD => {
                let answer = parsed::<Present>(params).map(|present| self.present(present));
                Some(answered::<Present>(id, answer))
            }
            Leave::METHOD => {
                // One that cannot be read says all the same that the client goes.
                let leave = parsed::<Leave>(params).unwrap_or_default();
                let left = move |answer: Result<bool>| {
                    // One that ended is told so before the connection closes.
                    let then = match answer {
                        Ok(false) => Then::Nothing,
                        _ => Then::Finish,
                    };
                    let answer = answer.map(Departed::new);
                    Done {
                        then,
                        ..answered::<Leave>(id, answer.map_err(|error| RpcError::failed(&error)))
                    }
                };
                if !leave.end {
                    return Some(left(Ok(true)));
                }
                let counted = self.role.is_counted();
                self.go_on(Box::pin(async move {
                    left(shared.end_unless_shared(counted).await)
                }))
            }
            Stop::METHOD => self.run(id, params, |_: Stop| async move {
                shared.end().await?;
                Ok(EmptyResult::new())
            }),
            _ => Some(refused(
                id,
                UNKNOWN_METHOD,
                format!("there is no method {method}"),
            )),
        }
    }

    /// Take in a call about one of the session's agents.
    fn about(&mut self, id: u64, method: &str, agent: String, params: &RawValue) -> Option<Done> {
        let shared = Arc::clone(&self.shared);
        let turnstile = self.agents_turnstiles.of(&agent);
        match method {
            Open::METHOD => {
                let whose = Some(agent.clone());
                self.start(id, params, whose, |asked: ForAgent<Open>| async move {
                    let agent = agents::find(shared, agent).await?;
                    agent.watch(from(asked.call)).await
                })
            }
            ViewOpen::METHOD => {
                let whose = Some(agent.clone());
                self.view(id, params, whose, |asked: ForAgent<ViewOpen>| async move {
                    let agent = agents::find(shared, agent).await?;
                    agent.view(asked.call.limit.unwrap_or(VIEW_LIMIT)).await
                })
            }
            ReadBlocks::METHOD => {
                let view = self.agent_views.iter().find(|view| view.agent == agent);
                let pages = view.map(|view| &view.pages);
                let asked = parsed::<ForAgent<ReadBlocks>>(params);
                let page = asked.and_then(|asked| page_of(pages, asked.call));
                self.give_page(id, page);
                None
            }
            ViewClose::METHOD => {
                self.agent_views.retain(|view| view.agent != agent);
                Some(answered::<ViewClose>(id, Ok(EmptyResult::new())))
            }
            History::METHOD => self.run(id, params, |asked: ForAgent<History>| async move {
                let agent = agents::find(shared, agent).await?;
                let History { before, limit, .. } = asked.call;
                agent.history(before, page(limit)).await
            }),
            SendInput::METHOD => self.run(id, params, |asked: ForAgent<SendInput>| {
                let SendInput {
                    message,
                    attachments,
                    ..
                } = asked.call;
                let (text, alone) = only_text(message);
                agents::tell(
                    shared,
                    turnstile,
                    agent,
                    text,
                    alone && attachments.is_empty(),
                )
            }),
            SteerInput::METHOD => self.run(id, params, |asked: ForAgent<SteerInput>| {
                let SteerInput {
                    message,
                    attachments,
                    ..
                } = asked.call;
                let (text, alone) = only_text(message);
                agents::tell(
                    shared,
                    turnstile,
                    agent,
                    text,
                    alone && attachments.is_empty(),
                )
            }),
            Interrupt::METHOD => self.run(id, params, |_: ForAgent<Interrupt>| {
                agents::stop(shared, agent)
            }),
            ReadOutput::METHOD => self.run(id, params, |asked: ForAgent<ReadOutput>| async move {
                let agent = agents::find(shared, agent).await?;
                let ReadOutput {
                    seq, offset, limit, ..
                } = asked.call;
                agent.read_output(seq, offset, limit).await
            }),
            // Not done to the session instead, which is not what was asked.
            _ => Some(refused(
                id,
                INVALID_PARAMS,
                format!("{method} is not for an agent"),
            )),
        }
    }

    fn greet(&mut self, id: u64, hello: &Hello) -> Option<Done> {
        let greeting = if hello.protocol == PROTOCOL {
            Greeting::Given
        } else {
            Greeting::Mismatched
        };
        self.same_version = hello.version == self.shared.version;
        // The one before is let go of after that, so that it is counted all the time.
        match hello.client {
            _ if greeting != Greeting::Given => self.role = Role::Apart,
            ClientKind::Surface => {
                self.draws_widgets = hello.widgets;
                self.role = Role::Surface {
                    screen: self.shared.register.shows_surface(self.same_version),
                    lends: self.lends(hello.env.clone()),
                };
            }
            ClientKind::Preview => {
                let _counted = self.shared.register.previews();
                self.role = Role::Preview { _counted };
            }
            _ => self.role = Role::Apart,
        }
        let shared = Arc::clone(&self.shared);
        self.go_on(Box::pin(async move {
            let session = &shared.session;
            let queued = session
                .watch(WatchFrom::Newest(1))
                .await
                .map_or(0, |watched| watched.moment.queue.len());
            let jobs = session
                .background()
                .map_or(0, |background| background.active_ids().len());
            let agents = session.agent_load();
            let running = Running::default()
                .with_turn(session.activity().busy)
                .with_queued(queued)
                .with_jobs(jobs)
                .with_agents(agents.running + agents.queued)
                .with_slash(shared.register.now().commands);
            let welcome = Welcome::new(session.id(), shared.version.clone(), running);
            Done {
                then: Then::Greeted(greeting),
                ..answered::<Hello>(id, Ok(welcome))
            }
        }))
    }

    fn lends(&self, env: Option<SurfaceEnv>) -> Option<Presence> {
        let (attached, env) = self.shared.attached.get().zip(env)?;
        Some(attached.attach(env))
    }

    /// Count the client as what it says it is now.
    fn present(&mut self, present: Present) -> EmptyResult {
        let register = &self.shared.register;
        // What it was is let go of only once it is something else, so that it is counted all
        // the time.
        if present.client == ClientKind::Surface {
            if self.role.screen().is_none() {
                self.role = Role::Surface {
                    screen: register.shows_surface(self.same_version),
                    lends: None,
                };
            }
            let has_env = matches!(&self.role, Role::Surface { lends: Some(_), .. });
            let env = present.env.filter(|_| !has_env);
            let lent = self.lends(env);
            if let Role::Surface { screen, lends } = &mut self.role {
                screen.asks();
                screen.says(present.in_view, present.reopens, present.on_lost);
                *lends = lends.take().or(lent);
            }
        } else {
            let role = match present.client {
                ClientKind::Preview => Role::Preview {
                    _counted: register.previews(),
                },
                _ => Role::Apart,
            };
            if let Role::Surface { screen, .. } = std::mem::replace(&mut self.role, role) {
                screen.goes(Left::Deliberately);
            }
        }
        EmptyResult::new()
    }

    /// Run a call to its answer.
    fn run<C, F>(&mut self, id: u64, params: &RawValue, work: impl FnOnce(C) -> F) -> Option<Done>
    where
        C: Call,
        F: Future<Output = Result<C::Reply>> + Send + 'static,
    {
        let call = match parsed::<C>(params) {
            Ok(call) => call,
            Err(error) => return Some(answered::<C>(id, Err(error))),
        };
        let work = work(call);
        self.go_on(Box::pin(async move {
            let answer = work.await.map_err(|error| RpcError::failed(&error));
            answered::<C>(id, answer)
        }))
    }

    /// Have the plugin that looks after the pull requests do what is asked. It goes on in a task
    /// of its own, so that what began at GitHub is finished when the client leaves.
    fn steer<C, F>(
        &mut self,
        id: u64,
        params: &RawValue,
        work: impl FnOnce(Arc<dyn AutoMerge>, Arc<dyn SessionHandle>, C) -> F + Send + 'static,
    ) -> Option<Done>
    where
        C: Call,
        F: Future<Output = std::result::Result<C::Reply, RpcError>> + Send + 'static,
    {
        self.with_plugin(id, params, merges, work)
    }

    /// Have the plugin that knows the background jobs do what is asked. Stopping one goes on when
    /// the client leaves.
    fn on_jobs<C, F>(
        &mut self,
        id: u64,
        params: &RawValue,
        work: impl FnOnce(Arc<dyn SessionJobs>, Arc<dyn SessionHandle>, C) -> F + Send + 'static,
    ) -> Option<Done>
    where
        C: Call,
        F: Future<Output = std::result::Result<C::Reply, RpcError>> + Send + 'static,
    {
        self.with_plugin(id, params, jobs, work)
    }

    /// Have the plugin that runs the workflows do what is asked, which goes on when the client
    /// leaves.
    fn on_workflows<C, F>(
        &mut self,
        id: u64,
        params: &RawValue,
        work: impl FnOnce(Arc<dyn SessionWorkflows>, Arc<dyn SessionHandle>, C) -> F + Send + 'static,
    ) -> Option<Done>
    where
        C: Call,
        F: Future<Output = std::result::Result<C::Reply, RpcError>> + Send + 'static,
    {
        self.with_plugin(id, params, workflows, work)
    }

    fn with_plugin<P, C, F>(
        &mut self,
        id: u64,
        params: &RawValue,
        plugin: fn(&Shared) -> std::result::Result<P, RpcError>,
        work: impl FnOnce(P, Arc<dyn SessionHandle>, C) -> F + Send + 'static,
    ) -> Option<Done>
    where
        P: Send + 'static,
        C: Call,
        F: Future<Output = std::result::Result<C::Reply, RpcError>> + Send + 'static,
    {
        let asked = match parsed::<C>(params) {
            Ok(asked) => asked,
            Err(error) => return Some(answered::<C>(id, Err(error))),
        };
        let shared = Arc::clone(&self.shared);
        self.own::<C, _>(id, async move {
            let left = shared.ready().await;
            let plugin = plugin(&left.host)?;
            let session = Arc::clone(&left.host.session);
            // What only reads keeps no session where it is.
            let _held = C::FACTS.changes.then_some(left);
            work(plugin, session, asked).await
        })
    }

    /// Answer the call `id` with what `work` comes to in a task of its own.
    fn own<C, F>(&mut self, id: u64, work: F) -> Option<Done>
    where
        C: Call,
        F: Future<Output = std::result::Result<C::Reply, RpcError>> + Send + 'static,
    {
        let work = tokio::spawn(work);
        self.go_on(Box::pin(async move {
            let answer = work.await.unwrap_or_else(|error| Err(cut_short(&error)));
            answered::<C>(id, answer)
        }))
    }

    /// Tell a client that has read them how the pull requests stand, when they stand otherwise.
    fn tell_pulls(&mut self) {
        let Some(told) = self.pulls_told.as_ref().filter(|_| self.has_room()) else {
            return;
        };
        let Ok(merges) = merges(&self.shared) else {
            return;
        };
        let known = merges.known(&self.shared.session);
        if known != *told {
            self.link.tell(&known);
            self.pulls_told = Some(known);
        }
    }

    /// Run [`Open`], whose answer brings the events that follow it, of `agent` or of the
    /// session. The events of an earlier one go on until then, and stay if this one is
    /// refused.
    fn start<C, F>(
        &mut self,
        id: u64,
        params: &RawValue,
        agent: Option<String>,
        work: impl FnOnce(C) -> F,
    ) -> Option<Done>
    where
        C: Call<Reply = Moment>,
        F: Future<Output = Result<Watched>> + Send + 'static,
    {
        let open = match parsed::<C>(params) {
            Ok(open) => open,
            Err(error) => return Some(answered::<C>(id, Err(error))),
        };
        let work = work(open);
        self.go_on(Box::pin(async move {
            match work.await {
                Ok(watched) => Done {
                    then: Then::Follow(agent, watched.events),
                    ..answered::<C>(id, Ok(watched.moment))
                },
                Err(error) => answered::<C>(id, Err(RpcError::failed(&error))),
            }
        }))
    }

    /// Start to give the conversation of `agent`, or of the session, as blocks, as
    /// [`start`](Self::start) does with the events.
    fn view<C, F>(
        &mut self,
        id: u64,
        params: &RawValue,
        agent: Option<String>,
        work: impl FnOnce(C) -> F,
    ) -> Option<Done>
    where
        C: Call<Reply = ViewMoment>,
        F: Future<Output = Result<Viewed>> + Send + 'static,
    {
        let work = match parsed::<C>(params) {
            Ok(open) => work(open),
            Err(error) => return Some(answered::<C>(id, Err(error))),
        };
        self.go_on(Box::pin(async move {
            match work.await {
                Ok(viewed) => Done {
                    then: Then::FollowView(agent, viewed.changes, viewed.pages),
                    ..answered::<C>(id, Ok(viewed.moment))
                },
                Err(error) => answered::<C>(id, Err(RpcError::failed(&error))),
            }
        }))
    }

    /// Answer with `page` behind the changes that it has, and before those that it does not.
    fn give_page(&self, id: u64, page: std::result::Result<BlockPage, RpcError>) {
        let answer = match page {
            Ok(page) => encode_reply(id, &page),
            Err(error) => encode_refusal(Some(id), &error),
        };
        self.out.push(Lane::Ordered, answer);
    }

    /// Poll a call once, in the order it arrived, and set it aside if it has to wait.
    ///
    /// The session takes calls in the order it is first asked, so this one poll is what
    /// keeps them in order while one that waits holds up none. Messages also queue at
    /// `turnstile`, since keeping a file comes before asking.
    fn go_on(&mut self, mut call: BoxFuture<'static, Done>) -> Option<Done> {
        match call.as_mut().now_or_never() {
            Some(done) => Some(done),
            None => {
                self.calls.push(call);
                None
            }
        }
    }

    /// Start a slash command. It goes on in a task of its own, so that it ends as it
    /// would have when the client that typed it leaves.
    fn slash(&mut self, id: u64, line: RunSlash) -> Option<Done> {
        let refuse = |problem: String| {
            let error = RpcError::failed(&Error::Invalid(problem));
            Some(answered::<RunSlash>(id, Err(error)))
        };
        if let Some(running) = &self.slash {
            return refuse(format!("/{} is still running", running.name));
        }
        let name = line.name.clone();
        let (shared, link) = (Arc::clone(&self.shared), Arc::clone(&self.link));
        let turnstile = Arc::clone(&self.turnstile);
        let cancellable = Arc::new(Mutex::new(true));
        let may_cancel = Arc::clone(&cancellable);
        let running = shared.register.runs_command();
        let task = tokio::spawn(async move {
            let _running = running;
            let Turn { ready, line: order } = shared.turn(turnstile).await;
            drop(order);
            let host = Arc::clone(&ready.host);
            let Some(command) = host.surfaces.command(&line.name) else {
                let problem = format!("there is no /{}", line.name);
                return Err(Error::Invalid(problem));
            };
            *locked(&may_cancel) = command.cancellable();
            // One that was cancelled up to now is not started.
            tokio::task::yield_now().await;
            let _there = (!Arc::ptr_eq(&shared, &host)).then(|| host.register.runs_command());
            let services = Services::new(link, shared, ready);
            let session = Arc::clone(&host.session);
            let ran = AssertUnwindSafe(command.run(&line.args, &services, session))
                .catch_unwind()
                .await;
            // A command can load plugins again, whatever else it did.
            host.surfaces.refresh(&host.frontend, &host.session);
            match ran {
                Ok(Ok(())) => {
                    services.send_submitted();
                    Ok(services.ended())
                }
                Ok(Err(error)) => Err(error),
                Err(_) => Err(Error::Other(format!("/{} panicked", command.name()))),
            }
        });
        self.slash = Some(Slash {
            id,
            name,
            cancellable,
            work: task.abort_handle(),
        });
        self.go_on(Box::pin(async move {
            let answer = match task.await {
                Ok(Ok(ended)) => Ok(ended),
                Ok(Err(error)) => Err(RpcError::failed(&error)),
                Err(_) => Ok(SlashEnded::new(SlashOutcome::Cancelled)),
            };
            answered::<RunSlash>(id, answer)
        }))
    }

    fn cancel(&self) -> Result<EmptyResult> {
        let slash = self
            .slash
            .as_ref()
            .ok_or_else(|| Error::Invalid("no command is running".to_owned()))?;
        // Held until it is told, so that it cannot start in between.
        let cancellable = locked(&slash.cancellable);
        if !*cancellable {
            return Err(Error::Invalid(format!(
                "/{} cannot be cancelled",
                slash.name
            )));
        }
        slash.work.abort();
        Ok(EmptyResult::new())
    }
}

/// The next item of a stream that may not be there yet.
async fn next(events: &mut Option<Fuse<EventStream>>) -> Option<StreamItem> {
    match events {
        Some(events) => events.next().await,
        None => std::future::pending().await,
    }
}

async fn next_change(view: &mut Option<View>) -> Option<ViewItem> {
    match view {
        Some(view) => view.changes.next().await,
        None => std::future::pending().await,
    }
}

fn tell_change(link: &Link, change: ViewChange) {
    match change {
        ViewChange::Block(block) => link.tell(&*block),
        ViewChange::Text(text) => link.tell(&text),
        ViewChange::Removed(removed) => link.tell(&removed),
        ViewChange::Queue(queue) => link.tell(&queue),
        ViewChange::Plan(plan) => link.tell(&*plan),
        // Whoever adds one says here how it is told.
        _ => {}
    }
}

/// What a session makes, and when it did.
trait Made {
    fn made_at(&self) -> Option<u64>;
}

impl Made for StreamItem {
    fn made_at(&self) -> Option<u64> {
        match self {
            Self::Event {
                queued_at_unix_us, ..
            } => *queued_at_unix_us,
            _ => None,
        }
    }
}

impl Made for ViewItem {
    fn made_at(&self) -> Option<u64> {
        self.made_at_unix_us
    }
}

/// Tell what `events` holds that was made by `at`, and say whether there was room for it.
fn drain<T: Made>(
    events: &mut Fuse<BoxStream<'static, T>>,
    at: u64,
    room: impl Fn() -> bool,
    tell: impl Fn(T),
) -> bool {
    while room() {
        // Not held to a task's share of work, which would look like the last event.
        let Some(Some(item)) = unconstrained(events.next()).now_or_never() else {
            return true;
        };
        let later = item.made_at().is_some_and(|made| made > at);
        tell(item);
        if later {
            return true;
        }
    }
    false
}

/// Make `asking` ask the session, and let what the client sent after it through.
///
/// The session takes calls in the order it is first asked, which this one poll does.
async fn asked_first<T>(asking: impl Future<Output = T>, line: OwnedMutexGuard<()>) -> T {
    futures::pin_mut!(asking);
    let answered = asking.as_mut().now_or_never();
    drop(line);
    match answered {
        Some(answer) => answer,
        None => asking.await,
    }
}

async fn change(session: &dyn SessionHandle, set: Set) -> Result<()> {
    match set {
        Set::Model(model) => session.set_model(&model).await.map(drop),
        Set::Effort(effort) => session.set_reasoning(effort.as_deref()).await.map(drop),
        Set::Name(name) => session.rename(&name).await,
        Set::Mode(mode) => session.set_permission_mode(mode).await,
        _ => Err(Error::Invalid("there is no such setting".to_owned())),
    }
}

fn locked<T>(it: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    it.lock().unwrap_or_else(PoisonError::into_inner)
}

fn from(open: Open) -> WatchFrom {
    match open.after {
        Some(seq) => WatchFrom::After(seq),
        None => WatchFrom::Newest(page(open.limit)),
    }
}

fn page(limit: Option<usize>) -> usize {
    limit.unwrap_or(PAGE).clamp(1, PAGE_MOST)
}

/// The blocks that are `asked` for, as of the last change that the client was told, from the
/// `pages` that it has open.
fn page_of(
    pages: Option<&Arc<dyn ViewPages>>,
    asked: ReadBlocks,
) -> std::result::Result<BlockPage, RpcError> {
    let from = asked.from().map_err(|error| RpcError::failed(&error))?;
    let pages = pages.ok_or_else(|| {
        let problem = format!("ask for {} first", ViewOpen::METHOD);
        RpcError::failed(&Error::Invalid(problem))
    })?;
    Ok(pages.page(from, asked.limit.unwrap_or(VIEW_LIMIT)))
}

fn parsed<C: Call>(params: &RawValue) -> std::result::Result<C, RpcError> {
    serde_json::from_str(params.get())
        .map_err(|error| RpcError::with_code(INVALID_PARAMS, format!("{}: {error}", C::METHOD)))
}

/// What looks after the session's pull requests.
fn merges(shared: &Shared) -> std::result::Result<Arc<dyn AutoMerge>, RpcError> {
    let surfaces = shared.frontend.surfaces();
    let merges = surfaces.and_then(|surfaces| surfaces.auto_merge(&shared.session));
    merges.ok_or_else(|| {
        RpcError::of(
            ErrorCode::NotAvailable,
            "auto-merge is not there in this session",
            "turn the auto_merge plugin on in the config",
        )
    })
}

fn no_widgets() -> Error {
    Error::Other("this session has no widgets".to_owned())
}

/// What runs the owner's widgets in the session.
fn widgets(shared: &Shared) -> Option<Arc<dyn Widgets>> {
    shared.frontend.surfaces()?.widgets(&shared.session)
}

/// What knows the session's background jobs.
fn jobs(shared: &Shared) -> std::result::Result<Arc<dyn SessionJobs>, RpcError> {
    let surfaces = shared.frontend.surfaces();
    let jobs = surfaces.and_then(|surfaces| surfaces.jobs(&shared.session));
    jobs.ok_or_else(|| {
        RpcError::of(
            ErrorCode::NotAvailable,
            "background jobs are not there in this session",
            "turn the jobs plugin on in the config",
        )
    })
}

/// What knows the runs of the session's workflows.
fn workflows(shared: &Shared) -> std::result::Result<Arc<dyn SessionWorkflows>, RpcError> {
    let surfaces = shared.frontend.surfaces();
    let workflows = surfaces.and_then(|surfaces| surfaces.workflows(&shared.session));
    workflows.ok_or_else(|| {
        RpcError::of(
            ErrorCode::NotAvailable,
            "workflows are not there in this session",
            "turn the workflows plugin on in the config",
        )
    })
}

fn pulls_answered(id: u64, read: std::result::Result<AutoMergeStatus, RpcError>) -> Done {
    let known = read.as_ref().ok().cloned();
    Done {
        then: known.map_or(Then::Nothing, Then::Pulls),
        ..answered::<ReadAutoMerge>(id, read)
    }
}

/// Work in a task of its own that ended without an answer.
fn cut_short(error: &tokio::task::JoinError) -> RpcError {
    RpcError::failed(&Error::Other(format!("it was cut short: {error}")))
}

/// The text of a message for an agent, and whether it asks for nothing that only a session
/// can do. An agent takes no notice of the order, or of what was typed.
fn only_text(message: MessageBody) -> (String, bool) {
    let mut plain = MessageBody::new(message.text.clone());
    plain.front = message.front;
    plain.keyed.clone_from(&message.keyed);
    plain.typed.clone_from(&message.typed);
    let alone = message == plain;
    (message.text, alone)
}

fn answered<C: Call>(id: u64, answer: std::result::Result<C::Reply, RpcError>) -> Done {
    Done {
        id,
        ordered: C::FACTS.in_place,
        answer: answer.map(|reply| encode_reply(id, &reply)),
        then: Then::Nothing,
    }
}

/// `error` without what the session holds back: a client has nothing to tell that by.
fn clean(mut error: RpcError, redact: impl Fn(&str) -> String) -> RpcError {
    error.message = redact(&error.message);
    if let Some(data) = &mut error.data {
        data.message = redact(&data.message);
        data.hint = data.hint.as_deref().map(redact);
    }
    error
}

fn refused(id: u64, code: i32, problem: impl Into<String>) -> Done {
    Done {
        id,
        ordered: false,
        answer: Err(RpcError::with_code(code, problem)),
        then: Then::Nothing,
    }
}

/// Run what reads files away from the task that serves the client.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| Error::Other(format!("it could not be read: {error}")))
}

async fn read_data(session: Arc<dyn SessionHandle>, asked: ReadData) -> Result<Data> {
    match asked {
        ReadData::Prompt => Ok(Data::Prompt {
            report: session.system_prompt().await?,
        }),
        ReadData::Request { seq } => {
            let store = session
                .dir()
                .as_deref()
                .and_then(Path::parent)
                .map(SessionStore::at)
                .ok_or_else(|| Error::Invalid("this session keeps no log".to_owned()))?;
            let id = session.id();
            let request = match blocking(move || replay(&store, &id, seq)).await? {
                Ok(replay) => StoredRequest::verified(seq, replay.body_text()),
                Err(
                    error @ (ReplayError::NoSuchEvent { .. }
                    | ReplayError::NotARequest { .. }
                    | ReplayError::Store(_)),
                ) => return Err(Error::Invalid(error.to_string())),
                Err(error) => StoredRequest::unverified(seq, error.to_string(), error.hint()),
            };
            Ok(Data::Request { request })
        }
        _ => Err(Error::Invalid("there is no such source".to_owned())),
    }
}

/// The files a client uploaded and has not sent.
#[derive(Default)]
struct Files {
    held: Mutex<Held>,
}

#[derive(Default)]
struct Held {
    named: u64,
    bytes: usize,
    files: BTreeMap<AttachmentId, Attachment>,
}

impl Files {
    fn upload(&self, file: &Attach) -> Result<StagedFile> {
        let bytes = STANDARD
            .decode(&file.data_b64)
            .map_err(|error| Error::Invalid(format!("{} is not base64: {error}", file.name)))?;
        let file = Attachment::new(&file.name, bytes);
        // Refused now rather than when the message is sent, so the person hears it
        // while they are attaching.
        file.kind()
            .map_err(|error| Error::Invalid(error.to_string()))?;
        if self.held().bytes + file.bytes().len() > STAGED_MOST {
            return Err(Error::Invalid(format!(
                "{} is one file too many: send what is attached first",
                file.name()
            )));
        }
        Ok(self.keep(file))
    }

    /// Whether files that were attached before can be handed back to the client, whatever
    /// their size: they are in the log already.
    fn have_room(&self) -> Result<()> {
        if self.held().bytes < STAGED_MOST {
            return Ok(());
        }
        Err(Error::Invalid(
            "too many files are attached already: send them first".to_owned(),
        ))
    }

    fn keep(&self, file: Attachment) -> StagedFile {
        let kind = file
            .kind()
            .map(AttachmentKind::media_type)
            .unwrap_or_default();
        let sha256 = sha256_hex(file.bytes());
        let mut held = self.held();
        held.named += 1;
        held.bytes += file.bytes().len();
        let staged = StagedFile::new(
            AttachmentId::from(format!("file_{}", held.named)),
            file.name(),
        )
        .with_kind(kind.to_owned())
        .with_bytes(file.bytes().len() as u64)
        .with_sha256(sha256.as_str().to_owned());
        held.files.insert(staged.attachment_id.clone(), file);
        staged
    }

    /// Let go of the file `id`, if it is still here.
    fn release(&self, id: &AttachmentId) {
        let mut held = self.held();
        if let Some(file) = held.files.remove(id) {
            held.bytes -= file.bytes().len();
        }
    }

    /// The message `text`, with the files `ids` name.
    fn input(&self, text: String, ids: &[AttachmentId]) -> Result<Input> {
        // Each is copied, so naming one again and again would be a way past what a
        // client may upload.
        let mut named = BTreeSet::new();
        if let Some(again) = ids.iter().find(|id| !named.insert(*id)) {
            return Err(Error::Invalid(format!("file {again} is attached twice")));
        }
        let held = self.held();
        let files = ids
            .iter()
            .map(|id| {
                held.files
                    .get(id)
                    .cloned()
                    .ok_or_else(|| Error::Invalid(format!("no file {id} was uploaded")))
            })
            .collect::<Result<_>>()?;
        Ok(Input::new(text).with_attachments(files))
    }

    /// The files `ids` name, which are gone from here once this is dropped.
    fn named<'a>(&'a self, ids: &'a [AttachmentId]) -> NamedFiles<'a> {
        NamedFiles { files: self, ids }
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The files of one message, for as long as it takes to hand it to the session. They go with it
/// whatever comes of that: a client that sends it again uploads them again.
struct NamedFiles<'a> {
    files: &'a Files,
    ids: &'a [AttachmentId],
}

impl Drop for NamedFiles<'_> {
    fn drop(&mut self) {
        for id in self.ids {
            self.files.release(id);
        }
    }
}

/// The file that a client is reading part by part, kept between the parts so that it is read
/// and checked against its hash once, not once for each part.
#[derive(Clone, Default)]
struct Paging {
    held: Arc<Mutex<PagedFile>>,
}

type PagedFile = Option<(BlobRef, Arc<Vec<u8>>)>;

impl Paging {
    /// The part of `blob` that starts at `offset`. `read` gives the whole file, and runs only
    /// when it is not the one that is held.
    async fn part(
        &self,
        blob: &BlobRef,
        offset: u64,
        read: impl Future<Output = Result<Vec<u8>>>,
    ) -> Result<BlobPart> {
        // A first part is read anew: whoever asks for one wants the file as it is now.
        let held = self
            .lock()
            .as_ref()
            .and_then(|(held, bytes)| (offset > 0 && held == blob).then(|| Arc::clone(bytes)));
        let bytes = match held {
            Some(bytes) => bytes,
            None => Arc::new(read.await?),
        };
        let part = blob_part(&bytes, offset);
        let mut kept = self.lock();
        if part.next.is_some() {
            *kept = Some((blob.clone(), bytes));
        } else if kept.as_ref().is_some_and(|(held, _)| held == blob) {
            *kept = None;
        }
        Ok(part)
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, PagedFile> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The part of a file that starts at `offset`, as large as one answer may be.
#[must_use]
pub fn blob_part(bytes: &[u8], offset: u64) -> BlobPart {
    let start = usize::try_from(offset).unwrap_or(usize::MAX);
    let start = start.min(bytes.len());
    let end = bytes.len().min(start.saturating_add(BLOB_PART_MOST));
    let next = (end < bytes.len()).then_some(end as u64);
    BlobPart::new(
        STANDARD.encode(&bytes[start..end]),
        next,
        bytes.len() as u64,
    )
}

#[cfg(test)]
mod tests;
