//! A surface's end: how it calls a session's host, and what the host tells it.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::marker::PhantomData;
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use serde_json::value::RawValue;
use servo_agent_sdk::protocol::connection::{
    AgentClosed, Answer, Aside, AskOnPage, Call, CancelSlash, ChangePage, CloseAside, FillIn,
    FillPrompt, ForAgent, Hello, INVALID_PARAMS, INVALID_REQUEST, Interrupt, PROTOCOL, PickModel,
    Print, Progress, RunSlash, SayOnPage, SetUpProvider, ShowAgent, ShowPage, State, Stop, Tell,
    UNKNOWN_METHOD, Welcome,
};
use servo_agent_sdk::{
    AskParams, Error, EventPayload, PickParams, Result, RpcError, StreamItem, SubmitParams,
    SwitchTo, TransientPayload, WarnParams,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::UnixStream;
use tokio::sync::{Notify, mpsc, oneshot};

use super::agents::About;
use super::wire::{
    self, Lane, Outbound, Pushed, Reader, encode_call, encode_refusal, encode_reply,
};
use crate::socket;

/// The most one message from a host may hold. A host sends its own log, which it
/// refuses to read past this size.
pub(super) const MESSAGE_MOST: usize = 256 * 1024 * 1024;
/// How much of what the host said may wait for the surface, as JSON, before no more is
/// read, or no more pieces are kept while a call waits for its answer.
const UNREAD_MOST: usize = 8 * 1024 * 1024;
/// How long a host has to answer the greeting.
pub(super) const PATIENCE: Duration = Duration::from_secs(5);

/// An answer, and how many things the host had said by then.
type Answered = (u64, std::result::Result<Box<RawValue>, RpcError>);

/// A connection to a session's host. A clone is the same connection, which closes when
/// every clone and its [`FromHost`] are gone.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

struct Inner {
    out: Outbound,
    next: AtomicU64,
    /// Calls the host has not answered, or `None` once the connection is lost.
    waiting: Mutex<Option<HashMap<u64, Waiting>>>,
    unread: Arc<Unread>,
    trouble: Arc<Mutex<Trouble>>,
}

/// Writes down a method that could not be read.
type Log = Box<dyn Fn(&str) + Send>;

/// What went wrong between the two ends, which no answer carries.
#[derive(Default)]
struct Trouble {
    /// What the host said last that it could not take, or why what it sent could not be read.
    /// It is why the connection ended, when it ends.
    reason: Option<String>,
    /// The methods of what the host told and this surface could not read.
    dropped: BTreeSet<String>,
    /// Writes down each of those, once.
    log: Option<Log>,
}

impl Trouble {
    fn drops(&mut self, method: &str) {
        if self.dropped.insert(method.to_owned())
            && let Some(log) = &self.log
        {
            log(method);
        }
    }
}

fn locked(trouble: &Mutex<Trouble>) -> MutexGuard<'_, Trouble> {
    trouble.lock().unwrap_or_else(PoisonError::into_inner)
}

/// [`lost`], with the reason when one is known.
fn lost_because(trouble: &Mutex<Trouble>) -> Error {
    match &locked(trouble).reason {
        Some(reason) => Error::Other(format!("{}: {reason}", lost().message())),
        None => lost(),
    }
}
struct Waiting {
    method: &'static str,
    answer: oneshot::Sender<Answered>,
}

/// What the host said and the surface has not taken.
#[derive(Default)]
struct Unread {
    bytes: AtomicUsize,
    /// Told when there is more reason to read on: something was taken, or a call made.
    read_on: Notify,
}

impl Unread {
    fn full(&self) -> bool {
        self.bytes.load(Ordering::Relaxed) >= UNREAD_MOST
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.out.close();
    }
}

impl fmt::Debug for Unread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Unread").field(&self.bytes).finish()
    }
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Client").finish_non_exhaustive()
    }
}

/// What greeting a host came to.
#[derive(Debug)]
#[non_exhaustive]
pub enum Connected {
    /// The host speaks this build's protocol.
    Ready {
        client: Client,
        welcome: Welcome,
        from_host: FromHost,
    },
    /// The host speaks another, so all that can be done is to leave it or to end it
    /// with [`Stop`]. `welcome` says which version it is, and what ending it would
    /// interrupt.
    Incompatible { client: Client, welcome: Welcome },
}

/// Everything the host says without being asked, in the order it said it.
///
/// It is for the surface to take without delay. Past 8 MiB that it has not taken, the
/// connection is not read, so the host holds back too. What is then lost, if it goes on
/// for long, is pieces of a reply or of a command's output, which
/// [`StreamItem::Lagged`] counts.
///
/// A call that waits for its answer keeps the connection read. Pieces are dropped then,
/// and everything else is kept, however much it is.
#[derive(Debug)]
pub struct FromHost {
    said: mpsc::UnboundedReceiver<(HostSaid, usize)>,
    unread: Arc<Unread>,
    /// A surface that only listens keeps its connection.
    _open: Client,
}

impl FromHost {
    /// The next thing the host says, or `None` once the connection has ended.
    ///
    /// A [`State`] whose phase is `ended` before that means the session ended. Without
    /// one, the host is lost.
    pub async fn next(&mut self) -> Option<HostSaid> {
        let (said, size) = self.said.recv().await?;
        self.unread.bytes.fetch_sub(size, Ordering::Relaxed);
        self.unread.read_on.notify_waiters();
        Some(said)
    }
}

/// One thing the host says.
#[derive(Debug)]
#[non_exhaustive]
pub enum HostSaid {
    Event(StreamItem),
    /// An event of an agent the surface has open.
    AgentEvent(ForAgent<StreamItem>),
    AgentClosed(AgentClosed),
    State(Box<State>),
    Print(Print),
    /// What the slash command this surface runs is busy with.
    Progress(Progress),
    Warn(WarnParams),
    /// A turn a slash command asks the surface to send.
    Submit(SubmitParams),
    Fill(FillPrompt),
    Aside(Aside),
    Ask(AskParams, Answering<AskParams>),
    Pick(PickParams, Answering<PickParams>),
    PickModel(PickModel, Answering<PickModel>),
    SetUpProvider(SetUpProvider, Answering<SetUpProvider>),
    FillIn(FillIn, Answering<FillIn>),
    ShowAgent(ShowAgent, Answering<ShowAgent>),
    Page(ShowPage, Answering<ShowPage>),
    /// What is asked, shown, or said on a page that is [open](ShowPage::open).
    AskOnPage(Box<AskOnPage>, Answering<AskOnPage>),
    ChangePage(ChangePage),
    SayOnPage(SayOnPage),
    /// The slash command this surface runs asks it to show another session.
    Switch(SwitchTo, Answering<SwitchTo>),
    /// Another session took the place of this one, and the surface is to go to that. The
    /// host asks for it as a command does, and only while this surface runs none.
    Moved(SwitchTo, Answering<SwitchTo>),
}

/// The host's wait for one answer. Dropping it tells the host there will be none.
pub struct Answering<C: Call> {
    out: Option<Outbound>,
    id: u64,
    asked: PhantomData<fn(C)>,
}

impl<C: Call> fmt::Debug for Answering<C> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Answering")
            .field("method", &C::METHOD)
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl<C: Call> Answering<C> {
    /// Give the host its answer.
    pub fn answer(mut self, reply: &C::Reply) {
        if let Some(out) = self.out.take() {
            out.push(Lane::Quick, encode_reply(self.id, reply));
        }
    }

    /// Tell the host why there is none.
    pub fn refuse(mut self, error: &Error) {
        if let Some(out) = self.out.take() {
            let error = RpcError::failed(error);
            out.push(Lane::Quick, encode_refusal(Some(self.id), &error));
        }
    }
}

impl<C: Call> Drop for Answering<C> {
    fn drop(&mut self) {
        if let Some(out) = self.out.take() {
            let error = RpcError::failed(&Error::Other("cancelled".to_owned()));
            out.push(Lane::Quick, encode_refusal(Some(self.id), &error));
        }
    }
}

impl Client {
    /// Reach the host that is said to be process `pid` of the Servo home `home` and to
    /// listen at `socket`, and tell it nothing yet.
    ///
    /// Any program of the owner can write the file that says so. Whoever connects sends
    /// what the owner types, so it makes sure first that this is where a host of that home
    /// listens, and that this process does. When it is not, the error is
    /// [`Error::Invalid`], and asking again changes nothing. Any other error is of a host
    /// that may just have ended.
    pub async fn dial(home: &Path, socket: &Path, pid: u32) -> Result<UnixStream> {
        let lost = |error| {
            Error::Other(format!(
                "the session's process {pid} could not be reached: {error}"
            ))
        };
        let folder = socket.parent().unwrap_or(Path::new("")).canonicalize();
        socket::check_socket_dir(home, &folder.map_err(lost)?).map_err(|why| {
            Error::Invalid(format!(
                "its process {pid} is said to listen in a folder that is not Servo's own: {why}"
            ))
        })?;
        let stream = UnixStream::connect(socket).await.map_err(lost)?;
        let peer = stream.peer_cred().map_err(lost)?;
        let listens = peer.pid().map(i32::cast_unsigned);
        if peer.uid() != socket::uid() || listens != Some(pid) {
            let who = listens.map_or("another process".to_owned(), |it| format!("process {it}"));
            return Err(Error::Invalid(format!(
                "{who} listens at its socket, and not its own, {pid}"
            )));
        }
        Ok(stream)
    }

    /// Connect to whoever listens at `socket`, and greet it.
    pub async fn connect(socket: &Path, hello: Hello) -> Result<Connected> {
        let stream = UnixStream::connect(socket).await.map_err(|error| {
            Error::Other(format!(
                "the session's host at {} could not be reached: {error}",
                socket.display()
            ))
        })?;
        if !socket::same_user(&stream).unwrap_or(false) {
            return Err(Error::Other(format!(
                "the host at {} belongs to another user",
                socket.display()
            )));
        }
        Self::over(stream, hello).await
    }

    /// Greet the host at the other end of `stream`.
    ///
    /// The connection is served by a task of its own on the current runtime.
    pub async fn over<S>(stream: S, hello: Hello) -> Result<Connected>
    where
        S: AsyncRead + AsyncWrite + Send + 'static,
    {
        let (read, write) = tokio::io::split(stream);
        let out = Outbound::new();
        let unread = Arc::new(Unread::default());
        let inner = Arc::new(Inner {
            out: out.clone(),
            next: AtomicU64::new(1),
            waiting: Mutex::new(Some(HashMap::new())),
            unread: Arc::clone(&unread),
            trouble: Arc::default(),
        });
        let (tell, said) = mpsc::unbounded_channel();
        let reading = Reading {
            inner: Arc::downgrade(&inner),
            out: out.clone(),
            tell,
            said: 0,
            unread: Arc::clone(&unread),
            dropped: BTreeMap::new(),
        };
        tokio::spawn(async move {
            let reading = reading.read(Reader::new(Box::pin(read), MESSAGE_MOST));
            let writing = out.write_to(Box::pin(write));
            futures::pin_mut!(reading, writing);
            tokio::select! {
                () = &mut reading => {}
                written = &mut writing => {
                    // Closed by the last clone of the client: the host is told by the
                    // stream ending, once what was queued has been written. A host that
                    // takes nothing any more is gone, and what it said last is still there.
                    if written.is_err() {
                        reading.await;
                    }
                }
            }
        });
        let client = Self { inner };
        let welcome = tokio::time::timeout(PATIENCE, client.call(hello))
            .await
            .map_err(|_| Error::Timeout("the session's host does not answer".to_owned()))??;
        Ok(if welcome.protocol == PROTOCOL {
            Connected::Ready {
                from_host: FromHost {
                    said,
                    unread,
                    _open: client.clone(),
                },
                client,
                welcome,
            }
        } else {
            Connected::Incompatible { client, welcome }
        })
    }

    /// Whether the connection has ended.
    #[must_use]
    pub fn is_lost(&self) -> bool {
        self.inner.waiting().is_none()
    }

    /// End the connection without a word, as a terminal that is lost does. What was asked of
    /// the host before is still on its way, and whoever waits for an answer hears that there
    /// will be none.
    pub fn hang_up(&self) {
        self.inner.out.close();
        self.inner.waiting().take();
    }

    /// What a call fails with now that the connection has ended.
    pub(super) fn lost(&self) -> Error {
        lost_because(&self.inner.trouble)
    }

    /// Have `log` write down the method of each thing that the host told and this surface
    /// could not read, once, the ones before this call included.
    pub fn on_unread(&self, log: impl Fn(&str) + Send + 'static) {
        let mut trouble = locked(&self.inner.trouble);
        trouble.dropped.iter().for_each(|method| log(method));
        trouble.log = Some(Box::new(log));
    }

    /// Call the host and wait for its answer.
    ///
    /// The call is sent when this is first polled, and dropping it later does not take
    /// it back.
    pub async fn call<C: Call>(&self, call: C) -> Result<C::Reply> {
        Ok(self.call_in_place(call).await?.1)
    }

    /// [`Client::call`], with how many things [`FromHost`] gives before what the host said
    /// after its answer. Whoever takes those one by one knows by it when what the answer
    /// is about has been taken too.
    pub(super) async fn call_in_place<C: Call>(&self, call: C) -> Result<(u64, C::Reply)> {
        self.begin(call, lane_of::<C>())?.answered().await
    }

    /// Queue `call` for the host, which is done once this returns.
    pub(super) fn begin<C: Call>(&self, call: C, lane: Lane) -> Result<Called<C>> {
        let id = self.inner.next.fetch_add(1, Ordering::Relaxed);
        let message = encode_call(id, &call).map_err(|error| {
            Error::Other(format!("{} could not be written: {error}", C::METHOD))
        })?;
        drop(call);
        let (answer, answered) = oneshot::channel();
        let method = C::METHOD;
        match self.inner.waiting().as_mut() {
            Some(waiting) => waiting.insert(id, Waiting { method, answer }),
            None => return Err(self.lost()),
        };
        self.inner.unread.read_on.notify_waiters();
        Ok(Called {
            pushed: self.inner.out.push(lane, message),
            answered,
            trouble: Arc::clone(&self.inner.trouble),
            asked: PhantomData,
        })
    }
}

/// Where a call goes among the others.
pub(super) fn lane_of<C: Call>() -> Lane {
    lane_named(C::METHOD)
}

/// Where a call of `method` to a host goes among the others.
///
/// Some must not wait behind a file that is still going out. All the same they go behind
/// what is short: the host has to have the message that an interrupt is for, and the
/// command that is cancelled. An aside is closed however much of anything is on its way.
#[must_use]
pub fn lane_named(method: &str) -> Lane {
    match method {
        Interrupt::METHOD | Answer::METHOD | CancelSlash::METHOD | Stop::METHOD => Lane::PastLong,
        CloseAside::METHOD => Lane::Quick,
        _ => Lane::Ordered,
    }
}

/// A call that is on its way to the host.
pub(super) struct Called<C: Call> {
    pub(super) pushed: Pushed,
    answered: oneshot::Receiver<Answered>,
    trouble: Arc<Mutex<Trouble>>,
    asked: PhantomData<fn(C)>,
}

impl<C: Call> Called<C> {
    /// Wait for the answer, which comes with its place as in [`Client::call_in_place`].
    pub(super) async fn answered(self) -> Result<(u64, C::Reply)> {
        let answered = self.answered.await;
        let (place, reply) = answered.map_err(|_| lost_because(&self.trouble))?;
        let reply = serde_json::from_str(reply.map_err(Error::from)?.get()).map_err(|error| {
            Error::Decode(format!(
                "the answer to {} could not be read: {error}",
                C::METHOD
            ))
        })?;
        Ok((place, reply))
    }
}

/// What a call fails with when the connection ends before it is answered.
pub(super) fn lost() -> Error {
    Error::Other("the connection to the session's host was lost".to_owned())
}

impl Inner {
    fn waiting(&self) -> MutexGuard<'_, Option<HashMap<u64, Waiting>>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn runs_a_command(&self) -> bool {
        let waiting = self.waiting();
        let mut waiting = waiting.iter().flat_map(HashMap::values);
        waiting.any(|call| call.method == RunSlash::METHOD)
    }
}

/// The task that reads what the host sends.
struct Reading {
    /// Weak, so that a client nobody holds any more closes its connection.
    inner: Weak<Inner>,
    out: Outbound,
    tell: mpsc::UnboundedSender<(HostSaid, usize)>,
    /// How many things `tell` was given.
    said: u64,
    unread: Arc<Unread>,
    /// The pieces dropped since the surface was last told of any, by the agent they were
    /// of or nothing for the session's.
    dropped: BTreeMap<Option<String>, u64>,
}

impl Drop for Reading {
    fn drop(&mut self) {
        // Every caller still waiting hears that the connection is gone.
        if let Some(inner) = self.inner.upgrade() {
            inner.waiting().take();
        }
        self.out.close();
    }
}

impl Reading {
    async fn read<R: AsyncRead + Unpin>(mut self, mut reader: Reader<R>) {
        loop {
            self.room().await;
            let message = match reader.next().await {
                Ok(Some(message)) => message,
                Ok(None) => return,
                Err(error) => {
                    let why = format!("what the host sent could not be read: {error}");
                    self.because(why, false);
                    return;
                }
            };
            match message {
                wire::Incoming::Reply { id, result } => {
                    let Some(inner) = self.inner.upgrade() else {
                        return;
                    };
                    let waiting = inner.waiting().as_mut().and_then(|all| all.remove(&id));
                    if let Some(waiting) = waiting {
                        let _ = waiting.answer.send((self.said, result));
                    }
                }
                wire::Incoming::Tell { method, params } => self.told(&method, &params),
                wire::Incoming::Call { id, method, params } => self.asked(id, &method, &params),
                wire::Incoming::Malformed {
                    id: Some(id),
                    message,
                } => self.refuse(id, INVALID_REQUEST, &message),
                // The host's refusal of a line, which names nothing: it hangs up then.
                wire::Incoming::Malformed { id: None, message } => self.because(message, true),
            }
        }
    }

    /// Keep why the connection may end. The host's own words go before what was made of
    /// the stream after them.
    fn because(&self, why: String, from_host: bool) {
        if let Some(inner) = self.inner.upgrade() {
            let mut trouble = locked(&inner.trouble);
            if from_host || trouble.reason.is_none() {
                trouble.reason = Some(why);
            }
        }
    }

    /// Wait while the surface is far behind. The host then finds that it is not being
    /// read, and holds back what only a surface that keeps up is owed.
    ///
    /// Not while a call waits for its answer, which comes the same way: whoever made it
    /// may be the one who would take the rest.
    async fn room(&self) {
        loop {
            // Made before the state is read, so that a change made in between wakes it.
            let read_on = self.unread.read_on.notified();
            let asked = self
                .inner
                .upgrade()
                .is_none_or(|inner| inner.waiting().as_ref().is_none_or(|all| !all.is_empty()));
            if !self.unread.full() || asked {
                return;
            }
            tokio::select! {
                () = read_on => {}
                // Nobody will take any of it, so none of it is kept.
                () = self.tell.closed() => return,
            }
        }
    }

    /// Keep what the host said for the surface. One that is far behind is not given more
    /// pieces to keep, but told how many there were, as the host does.
    fn keep(&mut self, said: HostSaid, size: usize) {
        if self.unread.full()
            && let Some(whose) = piece_of(&said)
        {
            *self.dropped.entry(whose).or_default() += 1;
            return;
        }
        self.said += 1;
        for (whose, dropped) in std::mem::take(&mut self.dropped) {
            self.said += 1;
            let _ = self
                .tell
                .send((event_of(whose, StreamItem::Lagged { dropped }), 0));
        }
        self.unread.bytes.fetch_add(size, Ordering::Relaxed);
        // Nobody listens any more: it is dropped, and an answer it waits for with it,
        // which says so.
        if let Err(unheard) = self.tell.send((said, size)) {
            self.unread.bytes.fetch_sub(size, Ordering::Relaxed);
            drop(unheard);
        }
    }

    /// Pass on what the host tells. A method this build does not know is skipped: a
    /// later host may tell more. One that it knows and cannot read counts as an event that was
    /// lost, so that the surface says so.
    fn told(&mut self, method: &str, params: &RawValue) {
        let said = match method {
            StreamItem::METHOD => {
                read::<About>(params).and_then(|about| Some(event_of(about.agent, read(params)?)))
            }
            AgentClosed::METHOD => read(params).map(HostSaid::AgentClosed),
            State::METHOD => read(params).map(|state| HostSaid::State(Box::new(state))),
            Print::METHOD => read(params).map(HostSaid::Print),
            Progress::METHOD => read(params).map(HostSaid::Progress),
            WarnParams::METHOD => read(params).map(HostSaid::Warn),
            SubmitParams::METHOD => read(params).map(HostSaid::Submit),
            FillPrompt::METHOD => read(params).map(HostSaid::Fill),
            Aside::METHOD => read(params).map(HostSaid::Aside),
            ChangePage::METHOD => read(params).map(HostSaid::ChangePage),
            SayOnPage::METHOD => read(params).map(HostSaid::SayOnPage),
            _ => return,
        };
        let said = said.unwrap_or_else(|| {
            if let Some(inner) = self.inner.upgrade() {
                locked(&inner.trouble).drops(method);
            }
            let agent = read::<About>(params).and_then(|about| about.agent);
            event_of(agent, StreamItem::Lagged { dropped: 1 })
        });
        self.keep(said, params.get().len());
    }

    fn asked(&mut self, id: u64, method: &str, params: &RawValue) {
        let said = match method {
            AskParams::METHOD => self.asking(id, params, HostSaid::Ask),
            PickParams::METHOD => self.asking(id, params, HostSaid::Pick),
            PickModel::METHOD => self.asking(id, params, HostSaid::PickModel),
            SetUpProvider::METHOD => self.asking(id, params, HostSaid::SetUpProvider),
            FillIn::METHOD => self.asking(id, params, HostSaid::FillIn),
            ShowAgent::METHOD => self.asking(id, params, HostSaid::ShowAgent),
            ShowPage::METHOD => self.asking(id, params, HostSaid::Page),
            AskOnPage::METHOD => self.asking(id, params, |asked, answering| {
                HostSaid::AskOnPage(Box::new(asked), answering)
            }),
            // By what was read before this, not by what the surface has taken: the answer to
            // the command and this can be here before it has looked at either.
            SwitchTo::METHOD => match self.inner.upgrade() {
                Some(inner) if inner.runs_a_command() => self.asking(id, params, HostSaid::Switch),
                _ => self.asking(id, params, HostSaid::Moved),
            },
            _ => {
                let problem = format!("this surface has no method {method}");
                return self.refuse(id, UNKNOWN_METHOD, &problem);
            }
        };
        match said {
            Some(said) => self.keep(said, params.get().len()),
            None => self.refuse(id, INVALID_PARAMS, &format!("{method} could not be read")),
        }
    }

    fn asking<C: Call>(
        &self,
        id: u64,
        params: &RawValue,
        said: impl FnOnce(C, Answering<C>) -> HostSaid,
    ) -> Option<HostSaid> {
        let call = read(params)?;
        Some(said(
            call,
            Answering {
                out: Some(self.out.clone()),
                id,
                asked: PhantomData,
            },
        ))
    }

    fn refuse(&self, id: u64, code: i32, problem: &str) {
        let error = RpcError::with_code(code, problem);
        self.out.push(Lane::Quick, encode_refusal(Some(id), &error));
    }
}

fn event_of(agent: Option<String>, item: StreamItem) -> HostSaid {
    match agent {
        Some(agent) => HostSaid::AgentEvent(ForAgent::new(agent, item)),
        None => HostSaid::Event(item),
    }
}

/// Whose event `said` is, if it is part of something the log will hold whole: an agent's,
/// or nothing for the session's.
fn piece_of(said: &HostSaid) -> Option<Option<String>> {
    let (whose, item) = match said {
        HostSaid::Event(item) => (None, item),
        HostSaid::AgentEvent(told) => (Some(&told.agent), &told.call),
        _ => return None,
    };
    let StreamItem::Event { event, .. } = item else {
        return None;
    };
    matches!(
        event.payload,
        EventPayload::Transient(
            TransientPayload::ModelDelta { .. }
                | TransientPayload::ToolOutput { .. }
                | TransientPayload::ShellOutput { .. }
        )
    )
    .then(|| whose.cloned())
}

fn read<T: serde::de::DeserializeOwned>(params: &RawValue) -> Option<T> {
    serde_json::from_str(params.get()).ok()
}
