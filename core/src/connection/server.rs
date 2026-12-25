//! The host's end: what it answers each client, and what it tells all of them.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::future::Future;
use std::panic::AssertUnwindSafe;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use futures::future::BoxFuture;
use futures::stream::{Fuse, FuturesUnordered};
use futures::{FutureExt as _, StreamExt as _};
use serde_json::value::RawValue;
use servo_agent_sdk::protocol::connection::{
    AgentClosed, Answer, Attach, AttachmentId, Call, CancelSlash, ClientKind, CloseAside, Complete,
    Data, DeliveryKind, DropQueued, ForAgent, Hello, History, INVALID_PARAMS, INVALID_REQUEST,
    Interrupt, Leave, NOT_GREETED, Open, PARSE_ERROR, PROTOCOL, Phase, ReadData, ReadDetail,
    Reload, RunShell, RunSlash, Running, SendInput, SendUnsent, Sent, Set, ShellStarted,
    SlashEnded, SlashOutcome, StagedFile, State, SteerInput, Steered, Stop, StoredRequest,
    TakeQueued, Taken, UNKNOWN_METHOD, Welcome,
};
use servo_agent_sdk::{
    Attachment, Delivery, EmptyResult, EndReason, Error, EventStream, FrontendHost, Input, Moment,
    Result, RpcError, SessionHandle, StreamItem, WatchFrom, Watched,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Semaphore, mpsc, watch};
use tokio::task::{AbortHandle, JoinSet, unconstrained};

use super::agents::{self, About, Followed, Listed};
use super::attendance::{Attendance, Counted, Door, Left, Register, Screen, Shut};
use super::completing::complete;
use super::link::Link;
use super::permission;
use super::services::Services;
use super::state::{Surfaces, Told, redacted};
use super::wire::{Incoming, Lane, Outbound, Reader, WireError, encode_refusal, encode_reply};
use crate::events::unix_us;
use crate::replay::{ReplayError, replay};
use crate::socket::{self, BindError};
use crate::steer::REMOTE;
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
const STAGED_MOST: usize = 128 * 1024 * 1024;
/// How often what surrounds the conversation is read. Plugins say it only when asked.
const STATE_EVERY: Duration = Duration::from_millis(100);
/// How long a client has to say hello, and to take what it is still owed at the end.
const PATIENCE: Duration = Duration::from_secs(5);
/// How long a slash command may go on after its session has ended, which one that removes a
/// large folder does. One that hangs must not keep the process for good.
const COMMAND_PATIENCE: Duration = Duration::from_secs(5 * 60);
/// How many clients one host serves at once.
const CLIENTS_MOST: usize = 64;

/// One session, served to any number of clients.
#[derive(Clone)]
pub struct Server {
    shared: Arc<Shared>,
}

/// What every client of one host shares.
pub(super) struct Shared {
    pub(super) session: Arc<dyn SessionHandle>,
    pub(super) frontend: FrontendHost,
    version: String,
    pub(super) surfaces: Surfaces,
    pub(super) listed: Listed,
    register: Register,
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
    /// [`SessionSurfaces`](servo_agent_sdk::SessionSurfaces) gives for the session.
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
                register: Register::default(),
            }),
        }
    }

    /// Who is connected now, and whenever that changes.
    #[must_use]
    pub fn attendance(&self) -> watch::Receiver<Attendance> {
        self.shared.register.follow()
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
            // Nothing reaches it any more, so there is nobody to serve.
            _ = &mut writing => Left::Lost,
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

    /// What shuts it before the session ends.
    #[must_use]
    pub fn door(&self) -> Door {
        self.door.clone()
    }

    /// Serve every client that connects, until the session has ended and each of them
    /// has been told.
    pub async fn serve(mut self) {
        let server = self.server.clone();
        let session = &server.shared.session;
        let room = Arc::new(Semaphore::new(CLIENTS_MOST));
        let mut clients = JoinSet::new();
        let mut look = tokio::time::interval(STATE_EVERY);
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
                Some(Shut { decide, told }) = self.asked.recv() => {
                    // Whoever has connected already is there, whether or not they were
                    // taken in.
                    while let Some(Ok((stream, _))) = self.listener.accept().now_or_never() {
                        self.take_in(stream, &room, &mut clients);
                    }
                    if !server.shared.register.now().anybody() && decide.await {
                        break Some(told);
                    }
                    let _ = told.send(false);
                }
                _ = look.tick() => {
                    if session.activity().ended {
                        break None;
                    }
                }
                Some(_) = clients.join_next(), if !clients.is_empty() => {}
            }
        };
        // First, so that whoever connects from here on is turned away at once, and not
        // left without an answer until the last client is gone.
        drop(self);
        if let Some(told) = shut {
            let _ = told.send(true);
        }
        while !session.activity().ended {
            tokio::select! {
                _ = look.tick() => {}
                Some(_) = clients.join_next(), if !clients.is_empty() => {}
            }
        }
        // The process ends after this, and would leave what a command does half done. Its
        // client may be gone already.
        let mut commands = server.attendance();
        let _ = tokio::time::timeout(
            COMMAND_PATIENCE,
            commands.wait_for(|now| now.commands == 0),
        )
        .await;
        let _ = tokio::time::timeout(PATIENCE * 2, async {
            while clients.join_next().await.is_some() {}
        })
        .await;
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

/// A call that has been answered.
struct Done {
    id: u64,
    /// See [`keeps_place`].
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
    /// Held by each message from its arrival until it is in the session's own line.
    turnstile: Arc<tokio::sync::Mutex<()>>,
    agents_turnstiles: agents::Turnstiles,
    greeting: Greeting,
    /// Held by a client that has not said what it is.
    arriving: Option<Counted>,
    /// Held by a client that is a person's screen.
    screen: Option<Screen>,
    calls: FuturesUnordered<BoxFuture<'static, Done>>,
    /// What there was no room for yet, oldest first.
    due: VecDeque<Due>,
    /// Nothing follows what is due, so it is given whether or not there is room.
    closing: bool,
    /// The session's events, once the client has asked to be given them.
    events: Option<Fuse<EventStream>>,
    /// The agents it has open beside it.
    agents: Vec<Followed>,
    /// What the client knows of what surrounds the conversation.
    told: State,
    told_commands: Told,
    slash: Option<Slash>,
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
    cancellable: bool,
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
            turnstile: Arc::default(),
            agents_turnstiles: agents::Turnstiles::default(),
            greeting: Greeting::Awaited,
            arriving: Some(arriving),
            screen: None,
            calls: FuturesUnordered::new(),
            due: VecDeque::new(),
            closing: false,
            events: None,
            agents: Vec::new(),
            told: State::default(),
            told_commands: Told::default(),
            slash: None,
        }
    }

    async fn serve<R: AsyncRead + Unpin>(mut self, mut reader: Reader<R>) -> Left {
        match self.serve_until_stopped(&mut reader).await {
            Stopped::Left(left) => {
                if let Some(screen) = &mut self.screen {
                    screen.left = left;
                }
                left
            }
            Stopped::Unreadable(error) => {
                let code = match error {
                    WireError::NotJson(_) => PARSE_ERROR,
                    _ => INVALID_REQUEST,
                };
                let error = RpcError::with_code(code, error.to_string());
                self.out.push(Lane::Quick, encode_refusal(None, &error));
                Left::Lost
            }
        }
    }

    async fn serve_until_stopped<R: AsyncRead + Unpin>(
        &mut self,
        reader: &mut Reader<R>,
    ) -> Stopped {
        let greeted_by = tokio::time::Instant::now() + PATIENCE;
        let mut look = tokio::time::interval(STATE_EVERY);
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
                (agent, item) = agents::next(&mut self.agents),
                    if !self.agents.is_empty() && !full => match item {
                        Some(item) => self.link.tell(&ForAgent::new(agent, item)),
                        None => self.closed(&agent),
                    },
                () = self.out.below(UNREAD_MOST), if full => {}
                _ = look.tick() => {
                    if self.greeting == Greeting::Awaited {
                        if tokio::time::Instant::now() >= greeted_by {
                            return Stopped::Left(Left::Lost);
                        }
                        continue;
                    }
                    self.shared.look_at_agents();
                    self.tell_state();
                    // A client that follows the events is given the last of them first.
                    if self.events.is_none() && self.shared.session.activity().ended {
                        return Stopped::Left(self.ended().await);
                    }
                }
            }
        }
    }

    /// The session has ended: answer what is still being asked, and say so.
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
        let _ = tokio::time::timeout(PATIENCE, async {
            while let Some(done) = self.calls.next().await {
                let _ = self.finish(done);
            }
        })
        .await;
        self.tell_events(u64::MAX);
        while let Some(followed) = self.agents.first() {
            let agent = followed.agent.clone();
            self.closed(&agent);
        }
        // Its agents ended with it, which the last listing may be too old to say.
        let _ = tokio::time::timeout(PATIENCE, self.shared.list_agents_now()).await;
        self.owe(None, true);
        self.give_due();
        Left::Ended
    }

    /// The session of an agent the client has open closed, and was told whole.
    fn closed(&mut self, agent: &str) {
        self.agents.retain(|followed| followed.agent != agent);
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
        let state = (self.greeting == Greeting::Given).then(|| {
            let mut state = self
                .shared
                .surfaces
                .read(&*self.shared.session, &mut self.told_commands);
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
            && self.agents.iter_mut().all(|Followed { agent, events }| {
                drain(events, at, room, |item| {
                    link.tell(&ForAgent::new(agent.clone(), item));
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
        let answer = answer.unwrap_or_else(|error| encode_refusal(Some(id), &error));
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
                None
            }
            Then::Greeted(greeting) => {
                self.greeting = greeting;
                self.tell_state();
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
                session.watch(from(open)).await
            }),
            History::METHOD => self.run(id, params, |asked: History| async move {
                session.history(asked.before, page(asked.limit)).await
            }),
            SendInput::METHOD => self.run(id, params, |sent: SendInput| async move {
                let first = turnstile.lock_owned().await;
                let input = files
                    .input(sent.text, &sent.attachments)?
                    .with_expand(sent.expand)
                    .with_front(sent.front);
                let turn = REMOTE
                    .scope(Some(first).into(), session.send(input))
                    .await?;
                files.used(&sent.attachments);
                Ok(Sent::new(turn))
            }),
            SteerInput::METHOD => self.run(id, params, |sent: SteerInput| async move {
                let first = turnstile.lock_owned().await;
                let input = files
                    .input(sent.text, &sent.attachments)?
                    .with_expand(sent.expand);
                let delivery = REMOTE
                    .scope(Some(first).into(), session.steer(input))
                    .await?;
                files.used(&sent.attachments);
                Ok(match delivery {
                    Delivery::Steered(turn) => Steered::new(DeliveryKind::Steered, turn),
                    Delivery::Queued(turn) => Steered::new(DeliveryKind::Queued, turn),
                    _ => {
                        return Err(Error::Other(
                            "the message went somewhere unknown".to_owned(),
                        ));
                    }
                })
            }),
            TakeQueued::METHOD => self.run(id, params, |asked: TakeQueued| async move {
                // A client this far behind may never read the answer, and the message
                // would be nowhere: it stays in the queue until the answer can go out.
                out.below(UNREAD_MOST).await;
                let input = session.take_queued(&asked.queue_id).await?;
                let kept = input.attachments.into_iter().map(|file| files.keep(file));
                Ok(Taken::new(input.text, kept.collect()).with_expand(input.expand))
            }),
            DropQueued::METHOD => self.run(id, params, |asked: DropQueued| async move {
                session.drop_queued(&asked.queue_id).await?;
                Ok(EmptyResult::new())
            }),
            SendUnsent::METHOD => self.run(id, params, |asked: SendUnsent| async move {
                let first = turnstile.lock_owned().await;
                let turn = REMOTE
                    .scope(Some(first).into(), session.send_unsent(&asked.queue_id))
                    .await?;
                Ok(Sent::new(turn))
            }),
            Attach::METHOD => self.run(
                id,
                params,
                |file: Attach| async move { files.upload(&file) },
            ),
            Interrupt::METHOD => self.run(id, params, |asked: Interrupt| async move {
                session.interrupt().await?;
                if asked.jobs
                    && let Some(background) = session.background()
                {
                    background.stop_all().await?;
                }
                Ok(EmptyResult::new())
            }),
            RunShell::METHOD => self.run(id, params, |asked: RunShell| async move {
                session
                    .run_shell(&asked.command)
                    .await
                    .map(ShellStarted::new)
            }),
            Set::METHOD => self.run(id, params, |set: Set| async move {
                match set {
                    Set::Model(model) => drop(session.set_model(&model).await?),
                    Set::Effort(effort) => drop(session.set_reasoning(effort.as_deref()).await?),
                    Set::Name(name) => session.rename(&name).await?,
                    Set::Mode(mode) => session.set_permission_mode(mode).await?,
                    _ => return Err(Error::Invalid("there is no such setting".to_owned())),
                }
                Ok(EmptyResult::new())
            }),
            Reload::METHOD => self.run(id, params, |_: Reload| async move {
                // In a task of its own: the session reloads for every client, whether
                // or not the one that asked is still there at the end of it.
                let reloaded = tokio::spawn(async move {
                    let report = session.reload().await?;
                    shared.surfaces.refresh(&shared.frontend, &session);
                    Ok(report)
                });
                reloaded
                    .await
                    .map_err(|error| Error::Other(format!("the reload was cut short: {error}")))?
            }),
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
            Complete::METHOD => self.run(id, params, |asked| complete(shared, asked)),
            Leave::METHOD => {
                let mut done = answered::<Leave>(id, Ok(EmptyResult::new()));
                done.then = Then::Finish;
                Some(done)
            }
            Stop::METHOD => self.run(id, params, |_: Stop| async move {
                let reason = if session.activity().busy {
                    EndReason::Interrupted
                } else {
                    EndReason::Completed
                };
                shared.frontend.sessions().close(session, reason).await?;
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
            History::METHOD => self.run(id, params, |asked: ForAgent<History>| async move {
                let agent = agents::find(shared, agent).await?;
                let History { before, limit, .. } = asked.call;
                agent.history(before, page(limit)).await
            }),
            SendInput::METHOD => self.run(id, params, |asked: ForAgent<SendInput>| {
                let SendInput {
                    text,
                    attachments,
                    expand,
                    ..
                } = asked.call;
                let alone = attachments.is_empty() && expand.is_empty();
                agents::tell(shared, turnstile, agent, text, alone)
            }),
            SteerInput::METHOD => self.run(id, params, |asked: ForAgent<SteerInput>| {
                let SteerInput {
                    text,
                    attachments,
                    expand,
                    ..
                } = asked.call;
                let alone = attachments.is_empty() && expand.is_empty();
                agents::tell(shared, turnstile, agent, text, alone)
            }),
            Interrupt::METHOD => self.run(id, params, |_: ForAgent<Interrupt>| {
                agents::stop(shared, agent)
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
        if greeting == Greeting::Given && hello.client == ClientKind::Surface {
            self.screen = Some(self.shared.register.shows_surface());
        }
        // After that, so that it is counted as one or the other all the time.
        self.arriving = None;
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
        let Some(command) = self.shared.surfaces.command(&line.name) else {
            return refuse(format!("there is no /{}", line.name));
        };
        let name = command.name().to_owned();
        let cancellable = command.cancellable();
        let shared = Arc::clone(&self.shared);
        let services = Services::new(Arc::clone(&self.link), Arc::clone(&shared));
        let running = shared.register.runs_command();
        let task = tokio::spawn(async move {
            let _running = running;
            let session = Arc::clone(&shared.session);
            let ran = AssertUnwindSafe(command.run(&line.args, &services, session))
                .catch_unwind()
                .await;
            // A command can load plugins again, whatever else it did.
            shared.surfaces.refresh(&shared.frontend, &shared.session);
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
        if !slash.cancellable {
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

/// Tell what `events` holds that was made by `at`, and say whether there was room for it.
fn drain(
    events: &mut Fuse<EventStream>,
    at: u64,
    room: impl Fn() -> bool,
    tell: impl Fn(StreamItem),
) -> bool {
    while room() {
        // Not held to a task's share of work, which would look like the last event.
        let Some(Some(item)) = unconstrained(events.next()).now_or_never() else {
            return true;
        };
        let later =
            matches!(item, StreamItem::Event { queued_at_unix_us: Some(made), .. } if made > at);
        tell(item);
        if later {
            return true;
        }
    }
    false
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

fn parsed<C: Call>(params: &RawValue) -> std::result::Result<C, RpcError> {
    serde_json::from_str(params.get())
        .map_err(|error| RpcError::with_code(INVALID_PARAMS, format!("{}: {error}", C::METHOD)))
}

/// Whether an answer keeps its place among the events and the state around it, because
/// the call changes what they say. Any other goes ahead of what is long.
fn keeps_place(method: &str) -> bool {
    matches!(
        method,
        Hello::METHOD
            | Open::METHOD
            | SendInput::METHOD
            | SteerInput::METHOD
            | TakeQueued::METHOD
            | DropQueued::METHOD
            | SendUnsent::METHOD
            | RunShell::METHOD
            | Set::METHOD
            | Reload::METHOD
            | RunSlash::METHOD
            | Leave::METHOD
    )
}

fn answered<C: Call>(id: u64, answer: std::result::Result<C::Reply, RpcError>) -> Done {
    Done {
        id,
        ordered: keeps_place(C::METHOD),
        answer: answer.map(|reply| encode_reply(id, &reply)),
        then: Then::Nothing,
    }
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

    fn keep(&self, file: Attachment) -> StagedFile {
        let mut held = self.held();
        held.named += 1;
        held.bytes += file.bytes().len();
        let staged = StagedFile::new(
            AttachmentId::from(format!("file_{}", held.named)),
            file.name(),
        );
        held.files.insert(staged.attachment_id.clone(), file);
        staged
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

    /// The session has these now.
    fn used(&self, ids: &[AttachmentId]) {
        let mut held = self.held();
        for id in ids {
            if let Some(file) = held.files.remove(id) {
                held.bytes -= file.bytes().len();
            }
        }
    }

    fn held(&self) -> std::sync::MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests;
