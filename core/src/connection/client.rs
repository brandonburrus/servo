//! A surface's end: how it calls a session's host, and what the host tells it.

use std::collections::HashMap;
use std::fmt;
use std::marker::PhantomData;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use serde_json::value::RawValue;
use servo_agent_sdk::protocol::connection::{
    Answer, Aside, Call, CancelSlash, CloseAside, Hello, INVALID_PARAMS, INVALID_REQUEST,
    Interrupt, PROTOCOL, Print, ShowPage, State, Stop, Tell, UNKNOWN_METHOD, Welcome,
};
use servo_agent_sdk::{
    AskParams, Error, PickParams, Result, RpcError, StreamItem, SubmitParams, SwitchTo, WarnParams,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::UnixStream;
use tokio::sync::{mpsc, oneshot};

use super::wire::{self, Lane, Outbound, Reader, encode_call, encode_refusal, encode_reply};
use crate::socket;

/// The most one message from a host may hold. A host sends its own log, which it
/// refuses to read past this size.
const MESSAGE_MOST: usize = 256 * 1024 * 1024;
/// How long a host has to answer the greeting.
const PATIENCE: Duration = Duration::from_secs(5);

type Answered = std::result::Result<Box<RawValue>, RpcError>;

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
    waiting: Mutex<Option<HashMap<u64, oneshot::Sender<Answered>>>>,
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.out.close();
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
#[derive(Debug)]
pub struct FromHost {
    said: mpsc::UnboundedReceiver<HostSaid>,
    /// A surface that only listens keeps its connection.
    _open: Client,
}

impl FromHost {
    /// The next thing the host says, or `None` once the connection has ended.
    ///
    /// A [`State`] whose phase is `ended` before that means the session ended. Without
    /// one, the host is lost.
    pub async fn next(&mut self) -> Option<HostSaid> {
        self.said.recv().await
    }
}

/// One thing the host says.
#[derive(Debug)]
#[non_exhaustive]
pub enum HostSaid {
    Event(StreamItem),
    State(Box<State>),
    Print(Print),
    Warn(WarnParams),
    /// A turn a slash command asks the surface to send.
    Submit(SubmitParams),
    Aside(Aside),
    Ask(AskParams, Answering<AskParams>),
    Pick(PickParams, Answering<PickParams>),
    Page(ShowPage, Answering<ShowPage>),
    Switch(SwitchTo, Answering<SwitchTo>),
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
    /// Connect to the host that listens at `socket`, and greet it.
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
        let inner = Arc::new(Inner {
            out: out.clone(),
            next: AtomicU64::new(1),
            waiting: Mutex::new(Some(HashMap::new())),
        });
        let (tell, said) = mpsc::unbounded_channel();
        let reading = Reading {
            inner: Arc::downgrade(&inner),
            out: out.clone(),
            tell,
        };
        tokio::spawn(async move {
            let reading = reading.read(Reader::new(Box::pin(read), MESSAGE_MOST));
            let writing = out.write_to(Box::pin(write));
            futures::pin_mut!(reading, writing);
            tokio::select! {
                () = &mut reading => {}
                // Closed by the last clone of the client: the host is told by the
                // stream ending, once what was queued has been written.
                _ = &mut writing => {}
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
                    _open: client.clone(),
                },
                client,
                welcome,
            }
        } else {
            Connected::Incompatible { client, welcome }
        })
    }

    /// Call the host and wait for its answer.
    ///
    /// The call is sent when this is first polled, and dropping it later does not take
    /// it back.
    pub async fn call<C: Call>(&self, call: C) -> Result<C::Reply> {
        let id = self.inner.next.fetch_add(1, Ordering::Relaxed);
        let message = encode_call(id, &call).map_err(|error| {
            Error::Other(format!("{} could not be written: {error}", C::METHOD))
        })?;
        drop(call);
        let (answer, answered) = oneshot::channel();
        match self.inner.waiting().as_mut() {
            Some(waiting) => waiting.insert(id, answer),
            None => return Err(lost()),
        };
        // What must not wait behind a file that is still going out. It also overtakes a
        // message long enough to be sent in pieces, and then finds the session without it.
        let lane = match C::METHOD {
            Interrupt::METHOD
            | Answer::METHOD
            | CancelSlash::METHOD
            | CloseAside::METHOD
            | Stop::METHOD => Lane::Quick,
            _ => Lane::Ordered,
        };
        self.inner.out.push(lane, message);
        let reply = answered.await.map_err(|_| lost())?.map_err(Error::from)?;
        serde_json::from_str(reply.get()).map_err(|error| {
            Error::Decode(format!(
                "the answer to {} could not be read: {error}",
                C::METHOD
            ))
        })
    }
}

fn lost() -> Error {
    Error::Other("the connection to the session's host was lost".to_owned())
}

impl Inner {
    fn waiting(&self) -> MutexGuard<'_, Option<HashMap<u64, oneshot::Sender<Answered>>>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// The task that reads what the host sends.
struct Reading {
    /// Weak, so that a client nobody holds any more closes its connection.
    inner: Weak<Inner>,
    out: Outbound,
    tell: mpsc::UnboundedSender<HostSaid>,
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
    async fn read<R: AsyncRead + Unpin>(self, mut reader: Reader<R>) {
        while let Ok(Some(message)) = reader.next().await {
            match message {
                wire::Incoming::Reply { id, result } => {
                    let Some(inner) = self.inner.upgrade() else {
                        return;
                    };
                    let waiting = inner.waiting().as_mut().and_then(|all| all.remove(&id));
                    if let Some(waiting) = waiting {
                        let _ = waiting.send(result);
                    }
                }
                wire::Incoming::Tell { method, params } => self.told(&method, &params),
                wire::Incoming::Call { id, method, params } => self.asked(id, &method, &params),
                wire::Incoming::Malformed {
                    id: Some(id),
                    message,
                } => self.refuse(id, INVALID_REQUEST, &message),
                wire::Incoming::Malformed { id: None, .. } => {}
            }
        }
    }

    /// Pass on what the host tells. A method this build does not know is skipped: a
    /// later host may tell more.
    fn told(&self, method: &str, params: &RawValue) {
        let said = match method {
            StreamItem::METHOD => read(params).map(HostSaid::Event),
            State::METHOD => read(params).map(|state| HostSaid::State(Box::new(state))),
            Print::METHOD => read(params).map(HostSaid::Print),
            WarnParams::METHOD => read(params).map(HostSaid::Warn),
            SubmitParams::METHOD => read(params).map(HostSaid::Submit),
            Aside::METHOD => read(params).map(HostSaid::Aside),
            _ => None,
        };
        if let Some(said) = said {
            let _ = self.tell.send(said);
        }
    }

    fn asked(&self, id: u64, method: &str, params: &RawValue) {
        let said = match method {
            AskParams::METHOD => self.asking(id, params, HostSaid::Ask),
            PickParams::METHOD => self.asking(id, params, HostSaid::Pick),
            ShowPage::METHOD => self.asking(id, params, HostSaid::Page),
            SwitchTo::METHOD => self.asking(id, params, HostSaid::Switch),
            _ => {
                let problem = format!("this surface has no method {method}");
                return self.refuse(id, UNKNOWN_METHOD, &problem);
            }
        };
        match said {
            Some(said) => {
                // Nobody listens any more: the wait is dropped, which says so.
                let _ = self.tell.send(said);
            }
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

fn read<T: serde::de::DeserializeOwned>(params: &RawValue) -> Option<T> {
    serde_json::from_str(params.get()).ok()
}
