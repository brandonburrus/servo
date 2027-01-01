//! The connection to `servo rpc` on another machine, and the sessions that are open over it.
//!
//! A session's own messages are in an [`InSession`] there. Each open session has a pipe in this
//! process, at whose other end the terminal's connection to a session's host stands as it does
//! for one of this machine: what comes from the pipe is put in, and what is for it taken out.
//! `hello` is answered here, and `present`, `leave`, and `stop` are calls of `servo rpc` itself.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Deserialize;
use serde_json::value::RawValue;
use servo_agent_core::connection::{
    Incoming, Lane, Outbound, Reader, encode_refusal, encode_reply, lane_named, pass_call,
    pass_reply, pass_tell,
};
use servo_agent_plugin_sdk::protocol::connection::{
    Call, Hello as SessionHello, INVALID_REQUEST, Leave, Place, Present, Running, Stop, Tell,
    Welcome as SessionWelcome,
};
use servo_agent_plugin_sdk::protocol::rpc::{
    App, Bye, CloseSession, Hello, IN_SESSION, InSession, Need, OpenSession, OpenedSession,
    Opening, PresentSession, SessionEnded, SessionMoved, Shown, StopSession, Welcome,
};
use servo_agent_plugin_sdk::{Error, Result, RpcError, SessionId, StoredSession, SwitchTo};
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt as _, AsyncRead, AsyncReadExt as _, AsyncWrite,
    AsyncWriteExt as _, BufReader, DuplexStream, ReadHalf,
};
use tokio::sync::oneshot;

use crate::version::VERSION as SERVO_VERSION;

/// The most one message may hold, as for a session of this machine.
const MESSAGE_MOST: usize = 256 * 1024 * 1024;

/// How much of what a session said may wait for the terminal before no more is read.
const UNREAD_MOST: usize = 8 * 1024 * 1024;

/// How much a shell may print before `servo rpc` says its first word.
const NOISE_MOST: usize = 64 * 1024;

/// Where the numbers begin that this process gives to a call that no host made.
const OURS: u64 = 1 << 62;

type Answer = std::result::Result<Box<RawValue>, RpcError>;

/// A connection, which ends when this is dropped.
pub(super) struct Link(Arc<Inner>);

struct Inner {
    machine: String,
    to: Outbound,
    table: Mutex<Table>,
}

#[derive(Default)]
struct Table {
    last: u64,
    /// The calls that wait for an answer, by their number there.
    waiting: HashMap<u64, Waiting>,
    /// Where each open session is heard, by its handle.
    pipes: HashMap<String, Outbound>,
    lost: bool,
    version: String,
    switches: u64,
}

/// The connection to a machine as it is now. One that is lost is replaced by the next.
pub(super) struct Connection(Mutex<Arc<Link>>);

impl Connection {
    pub(super) fn new(link: Link) -> Self {
        Self(Mutex::new(Arc::new(link)))
    }

    pub(super) fn now(&self) -> Arc<Link> {
        Arc::clone(&self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    pub(super) fn is(&self, link: Link) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(link);
    }
}

enum Waiting {
    Us(oneshot::Sender<Answer>),
    /// Kept apart, since the pipe has to be there before the next message is read.
    Opening(oneshot::Sender<Result<Came>>),
    /// The terminal's connection to a session, which knows the call by `id`.
    Session {
        handle: String,
        pipe: Outbound,
        id: u64,
        places: bool,
    },
}

/// What came of opening a session.
pub(super) enum Came {
    /// It is open, and `stream` is its host for the terminal.
    Opened {
        opened: OpenedSession,
        stream: DuplexStream,
    },
    Needs(Need),
}

impl fmt::Debug for Link {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("Link").field(&self.0.machine).finish()
    }
}

impl Drop for Link {
    fn drop(&mut self) {
        self.0.to.close();
    }
}

impl Link {
    /// Greet `servo rpc` on `machine`, whatever its shell prints first. `None` when it ends
    /// before it has answered.
    pub(super) async fn greet(
        machine: &str,
        from: impl AsyncRead + Unpin + Send + 'static,
        mut into: impl AsyncWrite + Unpin + Send + 'static,
    ) -> Option<(Self, Welcome)> {
        let to = Outbound::new();
        let writes = to.clone();
        tokio::spawn(async move {
            let _ = writes.write_to(&mut into).await;
            // The end of its input is what ends it.
            let _ = into.shutdown().await;
        });
        let hello = Hello::new(App::new("servo-terminal", SERVO_VERSION));
        to.push(Lane::Ordered, pass_call(1, Hello::METHOD, &hello).ok()?);
        let mut from = BufReader::new(from);
        let first = first_line(&mut from).await?;
        let mut from = Reader::new(std::io::Cursor::new(first).chain(from), MESSAGE_MOST);
        let welcome = loop {
            match from.next().await {
                Ok(Some(Incoming::Reply {
                    id: 1,
                    result: Ok(welcome),
                })) => break serde_json::from_str::<Welcome>(welcome.get()).ok()?,
                Ok(Some(Incoming::Reply { .. }) | None) | Err(_) => return None,
                Ok(Some(_)) => {}
            }
        };
        let table = Table {
            last: 1,
            version: welcome.version.clone(),
            ..Table::default()
        };
        let inner = Arc::new(Inner {
            machine: machine.to_owned(),
            to,
            table: Mutex::new(table),
        });
        tokio::spawn(Arc::clone(&inner).hear(from));
        Some((Self(inner), welcome))
    }

    pub(super) async fn call<C: Call>(&self, call: &C) -> Result<C::Reply> {
        let (heard, hears) = oneshot::channel();
        self.0.ask(C::METHOD, call, Waiting::Us(heard))?;
        let answer = hears.await.map_err(|_| self.0.lost())??;
        serde_json::from_str(answer.get()).map_err(|error| unread(C::METHOD, &error))
    }

    pub(super) async fn open(&self, asked: &OpenSession) -> Result<Came> {
        let (heard, hears) = oneshot::channel();
        self.0
            .ask(OpenSession::METHOD, asked, Waiting::Opening(heard))?;
        hears.await.map_err(|_| self.0.lost())?
    }

    pub(super) fn is_lost(&self) -> bool {
        self.0.table().lost
    }

    /// Say that whoever is here leaves on purpose.
    pub(super) fn says_goodbye(&self) {
        if let Ok(bye) = pass_tell(Bye::METHOD, &Bye::default()) {
            self.0.to.push(Lane::Ordered, bye);
        }
        self.0.to.close();
    }
}

fn unread(method: &str, error: &serde_json::Error) -> Error {
    Error::Decode(format!("the answer to {method} could not be read: {error}"))
}

/// Where in `line` a message begins that goes on to its end, whatever its fields come in.
fn message_in(line: &[u8]) -> Option<usize> {
    #[derive(Deserialize)]
    struct Message {
        #[serde(rename = "jsonrpc")]
        _version: String,
    }
    let marked = line.windows(9).any(|at| at == b"\"jsonrpc\"");
    let mut starts = (0..line.len()).filter(|at| marked && line[*at] == b'{');
    starts.find(|at| serde_json::from_slice::<Message>(&line[*at..]).is_ok())
}

/// The first line that is a message, with what a shell printed before it left out.
async fn first_line(from: &mut (impl AsyncBufRead + Unpin)) -> Option<Vec<u8>> {
    let mut noise = 0;
    loop {
        let mut line = Vec::new();
        let most = u64::try_from(NOISE_MOST - noise).unwrap_or_default();
        let read = (&mut *from).take(most).read_until(b'\n', &mut line).await;
        if read.ok()? == 0 {
            return None;
        }
        // What was printed without a line break stands before the message.
        if let Some(starts) = message_in(&line) {
            return Some(line.split_off(starts));
        }
        noise += line.len();
    }
}

/// The parameters of a message about a session, with whose they are.
#[derive(Deserialize)]
struct Passed {
    handle: String,
    params: Box<RawValue>,
}

impl Inner {
    fn table(&self) -> MutexGuard<'_, Table> {
        self.table.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn lost(&self) -> Error {
        Error::Other(format!("the connection to {} was lost", self.machine))
    }

    fn ask(
        &self,
        method: &str,
        params: &(impl serde::Serialize + ?Sized),
        who: Waiting,
    ) -> Result<()> {
        let mut table = self.table();
        if table.lost {
            return Err(self.lost());
        }
        let id = table.last + 1;
        let line = pass_call(id, method, params)
            .map_err(|error| Error::Other(format!("{method} could not be written: {error}")))?;
        table.last = id;
        table.waiting.insert(id, who);
        let lane = lane_named(match method {
            // It must not wait behind a file either.
            StopSession::METHOD => Stop::METHOD,
            _ => method.strip_prefix(IN_SESSION).unwrap_or(method),
        });
        // While the table is held, so that they arrive in the order of their numbers.
        self.to.push(lane, line);
        Ok(())
    }

    /// Take in what the other machine says until it says no more.
    async fn hear(self: Arc<Self>, mut from: Reader<impl AsyncRead + Unpin>) {
        while let Ok(Some(said)) = from.next().await {
            let pipe = match said {
                Incoming::Reply { id, result } => self.answered(id, result),
                Incoming::Call { id, method, params } => {
                    let passed = self.passed(&method, &params);
                    if passed.is_none() {
                        let error = RpcError::with_code(INVALID_REQUEST, "no such session is open");
                        self.to.push(Lane::Quick, encode_refusal(Some(id), &error));
                    }
                    passed.and_then(|(pipe, method, params)| {
                        pipe.push(Lane::Ordered, pass_call(id, method, &params).ok()?);
                        Some(pipe)
                    })
                }
                Incoming::Tell { method, params } => match &*method {
                    SessionMoved::METHOD => self.moved(&params),
                    SessionEnded::METHOD => {
                        self.ended(&params);
                        None
                    }
                    _ => self
                        .passed(&method, &params)
                        .and_then(|(pipe, method, params)| {
                            pipe.push(Lane::Ordered, pass_tell(method, &params).ok()?);
                            Some(pipe)
                        }),
                },
                Incoming::Malformed { .. } => None,
            };
            // What the terminal does not take holds the other machine back.
            if let Some(pipe) = pipe {
                pipe.below(UNREAD_MOST).await;
            }
        }
        let (waiting, pipes) = {
            let mut table = self.table();
            table.lost = true;
            let pipes = std::mem::take(&mut table.pipes);
            (std::mem::take(&mut table.waiting), pipes)
        };
        self.to.close();
        for call in waiting.into_values() {
            // One that the terminal leaves is not among the open ones any more.
            if let Waiting::Session { pipe, .. } = call {
                pipe.close();
            }
        }
        for pipe in pipes.into_values() {
            pipe.close();
        }
    }

    /// Where a message about a session goes, and what it is there.
    fn passed<'a>(
        &self,
        method: &'a str,
        params: &RawValue,
    ) -> Option<(Outbound, &'a str, Box<RawValue>)> {
        let method = method.strip_prefix(IN_SESSION)?;
        let Passed { handle, params } = serde_json::from_str(params.get()).ok()?;
        let pipe = self.table().pipes.get(&handle)?.clone();
        Some((pipe, method, params))
    }

    fn answered(self: &Arc<Self>, id: u64, result: Answer) -> Option<Outbound> {
        let waiting = self.table().waiting.remove(&id)?;
        match waiting {
            Waiting::Us(heard) => {
                let _ = heard.send(result);
                None
            }
            Waiting::Opening(heard) => {
                let came =
                    result.map_err(Error::from).and_then(|answer| {
                        match serde_json::from_str(answer.get()) {
                            Ok(Opening::Opened(opened)) => {
                                let stream = self.pipe(&opened);
                                Ok(Came::Opened { opened, stream })
                            }
                            Ok(Opening::Needs(need)) => Ok(Came::Needs(need)),
                            Ok(_) => Err(Error::Other(format!(
                                "Servo on {} wants something that this Servo does not know",
                                self.machine
                            ))),
                            Err(error) => Err(unread(OpenSession::METHOD, &error)),
                        }
                    });
                let _ = heard.send(came);
                None
            }
            Waiting::Session { pipe, id, .. } => {
                pipe.push(Lane::Ordered, pass_reply(id, &result));
                Some(pipe)
            }
        }
    }

    /// The session of the handle goes on as another. Right before a first message its
    /// connection is told with the answer to `place`. Otherwise it is told as its own host
    /// would tell it.
    fn moved(&self, params: &RawValue) -> Option<Outbound> {
        let SessionMoved { handle, id, .. } = serde_json::from_str(params.get()).ok()?;
        let mut table = self.table();
        let placed = table.waiting.values().any(|call| {
            matches!(call, Waiting::Session { handle: of, places: true, .. } if *of == handle)
        });
        if placed {
            return None;
        }
        let pipe = table.pipes.get(&handle)?.clone();
        table.switches += 1;
        let to = SwitchTo::Stored(StoredSession::new(id.to_string()));
        let line = pass_call(OURS + table.switches, SwitchTo::METHOD, &to).ok()?;
        pipe.push(Lane::Ordered, line);
        Some(pipe)
    }

    fn ended(&self, params: &RawValue) {
        if let Ok(SessionEnded { handle, .. }) = serde_json::from_str(params.get())
            && let Some(pipe) = self.table().pipes.remove(&handle)
        {
            pipe.close();
        }
    }

    /// Make the pipe of a session that was opened, and answer its end for the terminal.
    fn pipe(self: &Arc<Self>, opened: &OpenedSession) -> DuplexStream {
        let (terminal, here) = tokio::io::duplex(64 * 1024);
        let (from, mut into) = tokio::io::split(here);
        let pipe = Outbound::new();
        let writes = pipe.clone();
        tokio::spawn(async move {
            let _ = writes.write_to(&mut into).await;
            let _ = into.shutdown().await;
        });
        self.table()
            .pipes
            .insert(opened.handle.clone(), pipe.clone());
        let session = Session {
            handle: opened.handle.clone(),
            id: opened.id.clone(),
            pipe,
            link: Arc::clone(self),
        };
        tokio::spawn(session.pass_on(from));
        terminal
    }
}

/// An open session, as the terminal's connection to it is served.
struct Session {
    handle: String,
    id: SessionId,
    pipe: Outbound,
    link: Arc<Inner>,
}

impl Session {
    /// Pass on what the terminal says until it hangs up.
    async fn pass_on(self, from: ReadHalf<DuplexStream>) {
        let mut from = Reader::new(from, MESSAGE_MOST);
        while let Ok(Some(said)) = from.next().await {
            match said {
                Incoming::Call { id, method, params } => {
                    if let Err(error) = self.calls(id, &method, &params) {
                        let error = RpcError::failed(&error);
                        self.pipe
                            .push(Lane::Quick, encode_refusal(Some(id), &error));
                    }
                }
                Incoming::Reply { id, .. } if id >= OURS => {}
                Incoming::Reply { id, result } => {
                    self.link.to.push(Lane::Quick, pass_reply(id, &result));
                }
                Incoming::Tell { method, params } => {
                    let method = format!("{IN_SESSION}{method}");
                    let params = InSession::new(&self.handle, &params);
                    if let Ok(line) = pass_tell(&method, &params) {
                        self.link.to.push(Lane::Ordered, line);
                    }
                }
                Incoming::Malformed { id, message } => {
                    let error = RpcError::with_code(INVALID_REQUEST, message);
                    if id.is_some() {
                        self.pipe.push(Lane::Quick, encode_refusal(id, &error));
                    }
                }
            }
            self.link.to.below(UNREAD_MOST).await;
        }
        self.pipe.close();
        let was_open = self.link.table().pipes.remove(&self.handle).is_some();
        if was_open {
            // Whoever hung up without a word lets the session go on.
            let (heard, _) = oneshot::channel();
            let close = CloseSession::new(&self.handle);
            let _ = self
                .link
                .ask(CloseSession::METHOD, &close, Waiting::Us(heard));
        }
    }

    fn calls(&self, id: u64, method: &str, params: &RawValue) -> Result<()> {
        let who = Waiting::Session {
            handle: self.handle.clone(),
            pipe: self.pipe.clone(),
            id,
            places: method == Place::METHOD,
        };
        let read = |error: serde_json::Error| Error::Invalid(error.to_string());
        match method {
            SessionHello::METHOD => {
                let version = self.link.table().version.clone();
                let running = Running::default();
                let welcome = SessionWelcome::new(self.id.clone(), version, running);
                self.pipe.push(Lane::Ordered, encode_reply(id, &welcome));
                Ok(())
            }
            // What this machine's environment holds stays here.
            Present::METHOD => {
                let present: Present = serde_json::from_str(params.get()).map_err(read)?;
                let asked = PresentSession::new(&self.handle, Shown::Surface, present.in_view);
                self.link.ask(PresentSession::METHOD, &asked, who)
            }
            Leave::METHOD => {
                let leave: Leave = serde_json::from_str(params.get()).map_err(read)?;
                self.link.table().pipes.remove(&self.handle);
                let close = CloseSession::new(&self.handle).with_end(leave.end);
                self.link.ask(CloseSession::METHOD, &close, who)
            }
            Stop::METHOD => {
                let stop = StopSession::new(self.id.clone());
                self.link.ask(StopSession::METHOD, &stop, who)
            }
            _ => {
                let method = format!("{IN_SESSION}{method}");
                let params = InSession::new(&self.handle, params);
                self.link.ask(&method, &params, who)
            }
        }
    }
}

#[cfg(test)]
mod tests;
