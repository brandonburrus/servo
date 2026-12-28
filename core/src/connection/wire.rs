//! The framing both ends of a session connection share.
//!
//! One JSON-RPC message goes on each line. A message too long for a line travels
//! as [`Piece`]s with other messages between them, so one that is urgent never
//! waits for a long one to finish.

use std::collections::{BTreeMap, VecDeque};
use std::fmt;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;
use servo_agent_sdk::protocol::connection::{
    Call, INVALID_REQUEST, LINE_LIMIT, PIECE_SIZE, Piece, Tell,
};
use servo_agent_sdk::{Error, Notification, Request, Response, RpcError, VERSION};
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader};
use tokio::sync::Notify;

/// How much is read at once.
const READ_SIZE: usize = 64 * 1024;

/// One message from the other side.
#[derive(Debug)]
pub enum Incoming {
    Call {
        id: u64,
        method: String,
        params: Box<RawValue>,
    },
    Tell {
        method: String,
        params: Box<RawValue>,
    },
    Reply {
        id: u64,
        result: Result<Box<RawValue>, RpcError>,
    },
    /// Valid JSON that is none of these. The reader goes on.
    ///
    /// `id` is the call to refuse. Without one there is nothing to answer, and
    /// nothing may be: the other side's own word that it could not read a line
    /// arrives as this, so answering it would never end.
    Malformed { id: Option<u64>, message: String },
}

/// How many messages can be arriving in pieces at once: more than either side has waiting.
const OPEN_MOST: usize = 1024;

/// Why nothing more can be read. Each one ends the connection.
#[derive(Debug)]
pub enum WireError {
    Io(io::Error),
    LineTooLong,
    MessageTooLong,
    NotJson(String),
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "the connection failed: {error}"),
            Self::LineTooLong => write!(f, "a line is over the {LINE_LIMIT} byte limit"),
            Self::MessageTooLong => f.write_str("the messages sent in pieces are over the limit"),
            Self::NotJson(error) => write!(f, "a line is not JSON: {error}"),
        }
    }
}

impl std::error::Error for WireError {}

/// Reads the messages of one connection.
pub struct Reader<R> {
    inner: BufReader<R>,
    /// The line being read, which outlives a [`next`](Self::next) dropped part way.
    line: Vec<u8>,
    /// What has come of each message sent in pieces, by the sender's number for it.
    pieces: BTreeMap<u64, String>,
    /// The bytes in `pieces`.
    held: usize,
    message_limit: usize,
}

impl<R> fmt::Debug for Reader<R> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Reader")
            .field("held", &self.held)
            .finish_non_exhaustive()
    }
}

impl<R: AsyncRead + Unpin> Reader<R> {
    /// Read from `inner`, keeping at most `message_limit` bytes of messages that
    /// are still arriving in pieces.
    pub fn new(inner: R, message_limit: usize) -> Self {
        Self {
            inner: BufReader::with_capacity(READ_SIZE, inner),
            line: Vec::new(),
            pieces: BTreeMap::new(),
            held: 0,
            message_limit,
        }
    }

    /// The next message, or `None` once the other side has ended between two.
    ///
    /// Dropping it before it is done loses nothing, so it can be one branch of a
    /// `select!`.
    pub async fn next(&mut self) -> Result<Option<Incoming>, WireError> {
        while self.read_line().await? {
            let line = std::str::from_utf8(&self.line)
                .map_err(|error| WireError::NotJson(error.to_string()))?;
            let message = match line.trim_ascii() {
                "" => None,
                line => Some(parse(line)?),
            };
            self.line.clear();
            let message = match message {
                Some(Incoming::Tell { method, params }) if method == Piece::METHOD => {
                    self.join(&params)?
                }
                message => message,
            };
            if message.is_some() {
                return Ok(message);
            }
        }
        Ok(None)
    }

    /// Add a piece to its message, and read the message once it is whole.
    fn join(&mut self, params: &RawValue) -> Result<Option<Incoming>, WireError> {
        let Some(piece) = decode::<Piece>(params) else {
            return Ok(Some(malformed(None, "a piece could not be read")));
        };
        self.held += piece.data.len();
        if self.held > self.message_limit {
            return Err(WireError::MessageTooLong);
        }
        let mut message = self.pieces.remove(&piece.id).unwrap_or_default();
        // Each takes room even while there is nothing in it.
        if self.pieces.len() >= OPEN_MOST {
            return Err(WireError::MessageTooLong);
        }
        message.push_str(&piece.data);
        if !piece.last {
            self.pieces.insert(piece.id, message);
            return Ok(None);
        }
        self.held -= message.len();
        Ok(Some(match parse(&message)? {
            Incoming::Tell { method, .. } if method == Piece::METHOD => {
                malformed(None, "a message in pieces is not itself a piece")
            }
            message => message,
        }))
    }

    /// Read up to the end of a line into `self.line`. `false` is the end of input.
    async fn read_line(&mut self) -> Result<bool, WireError> {
        loop {
            let read = self.inner.fill_buf().await.map_err(WireError::Io)?;
            if read.is_empty() {
                if self.line.is_empty() && self.pieces.is_empty() {
                    return Ok(false);
                }
                return Err(WireError::Io(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "it ended in the middle of a message",
                )));
            }
            let newline = read.iter().position(|byte| *byte == b'\n');
            let taken = newline.unwrap_or(read.len());
            if self.line.len() + taken > LINE_LIMIT {
                return Err(WireError::LineTooLong);
            }
            self.line.extend_from_slice(&read[..taken]);
            self.inner.consume(newline.map_or(taken, |at| at + 1));
            if newline.is_some() {
                return Ok(true);
            }
        }
    }
}

/// What `text` says, when it says one message.
fn parse(text: &str) -> Result<Incoming, WireError> {
    let Ok(members) = serde_json::from_str::<BTreeMap<String, &RawValue>>(text) else {
        // Only a line that is not JSON at all means the two sides lost step.
        return match serde_json::from_str::<&RawValue>(text) {
            Ok(_) => Ok(malformed(None, "a message is a JSON object")),
            Err(error) => Err(WireError::NotJson(error.to_string())),
        };
    };
    let member = |name: &str| members.get(name).copied();
    let method = member("method");
    let answer = match (member("error"), member("result")) {
        (Some(error), _) => Some(Err(decode(error).unwrap_or_else(|| {
            RpcError::with_code(INVALID_REQUEST, "the answer's error could not be read")
        }))),
        (None, Some(result)) => Some(Ok(result.to_owned())),
        (None, None) => None,
    };
    let id = member("id").and_then(decode::<u64>);
    // Only a call can be refused. The two sides number their calls apart, so a
    // refusal of an answer would be taken for the answer to another call.
    let call = id.filter(|_| method.is_some() || answer.is_none());
    if member("jsonrpc").and_then(decode::<String>).as_deref() != Some(VERSION) {
        return Ok(malformed(
            call,
            format!("this connection speaks JSON-RPC {VERSION}"),
        ));
    }
    if let Some(method) = method {
        let Some(method) = decode::<String>(method) else {
            return Ok(malformed(call, "a method is named by a string"));
        };
        let params = member("params").map_or_else(no_params, ToOwned::to_owned);
        return Ok(match (id, member("id")) {
            (Some(id), _) => Incoming::Call { id, method, params },
            (None, None) => Incoming::Tell { method, params },
            (None, Some(_)) => malformed(None, "the id of a call is a whole number"),
        });
    }
    Ok(match (id, answer) {
        (Some(id), Some(result)) => Incoming::Reply { id, result },
        (None, Some(Ok(_))) => malformed(None, "an answer names the call it is for"),
        (None, Some(Err(error))) => malformed(
            None,
            format!("the other side could not read a message: {error}"),
        ),
        (_, None) => malformed(call, "a message has a method, a result, or an error"),
    })
}

fn malformed(id: Option<u64>, message: impl Into<String>) -> Incoming {
    Incoming::Malformed {
        id,
        message: message.into(),
    }
}

fn decode<T: DeserializeOwned>(member: &RawValue) -> Option<T> {
    serde_json::from_str(member.get()).ok()
}

/// What a method that was sent no parameters is given.
fn no_params() -> Box<RawValue> {
    RawValue::from_string("{}".to_owned()).expect("an empty object is JSON")
}

/// Which messages go first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    /// Written strictly in the order pushed.
    Ordered,
    /// Written before the next line of an ordered message. One too long for a line of
    /// its own is ordered whatever it was pushed as: its pieces would hold up the quick
    /// ones behind it.
    Quick,
    /// Written behind every ordered message before it but those that go in pieces: it
    /// goes ahead of the first such one.
    PastLong,
}

/// Where a message was queued.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Pushed {
    /// Larger than that of every message pushed before it.
    pub number: u64,
    /// The first message in pieces that it went ahead of, if there was one.
    pub passed: Option<u64>,
}

/// The messages waiting to be written to one connection.
///
/// A clone is another handle on the same queue.
#[derive(Clone, Default)]
pub struct Outbound {
    shared: Arc<Shared>,
}

impl fmt::Debug for Outbound {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let waiting = self.waiting();
        f.debug_struct("Outbound")
            .field("waiting", &waiting)
            .finish_non_exhaustive()
    }
}

#[derive(Default)]
struct Shared {
    queue: Mutex<Queue>,
    /// Told when the writer has something new to look at.
    filled: Notify,
    /// Told when fewer bytes wait, or none ever will.
    drained: Notify,
}

#[derive(Default)]
struct Queue {
    ordered: VecDeque<Message>,
    quick: VecDeque<Message>,
    /// The bytes in both lanes that were not handed to the writer.
    waiting: usize,
    /// The number the next message gets, for the pieces it may be cut into.
    next_number: u64,
    closed: bool,
}

struct Message {
    number: u64,
    json: String,
    /// How much of `json` was handed to the writer.
    sent: usize,
}

impl Message {
    /// Whether it goes in pieces.
    fn is_long(&self) -> bool {
        self.json.len() > PIECE_SIZE
    }
}

/// What one line holds.
enum Line {
    Message(String),
    Piece(Piece),
}

impl Queue {
    /// Take the next line's worth: a message, or one more piece of a long one.
    ///
    /// A long message stays at the front and is cut as it goes, so its pieces are
    /// never all in memory beside it.
    fn next_line(&mut self) -> Option<Line> {
        let lane = if self.quick.is_empty() {
            &mut self.ordered
        } else {
            &mut self.quick
        };
        let mut message = lane.pop_front()?;
        if !message.is_long() {
            self.waiting -= message.json.len();
            return Some(Line::Message(message.json));
        }
        let rest = &message.json[message.sent..];
        let data = &rest[..rest.floor_char_boundary(PIECE_SIZE)];
        let piece = Piece::new(message.number, data, data.len() == rest.len());
        self.waiting -= data.len();
        if !piece.last {
            message.sent += data.len();
            lane.push_front(message);
        }
        Some(Line::Piece(piece))
    }
}

impl Outbound {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Queue one message, given as its JSON with no line break in it. Once closed, it is
    /// dropped.
    pub fn push(&self, lane: Lane, json: String) -> Pushed {
        let mut queue = self.queue();
        let number = queue.next_number;
        if queue.closed {
            return Pushed {
                number,
                passed: None,
            };
        }
        queue.next_number += 1;
        queue.waiting += json.len();
        let message = Message {
            number,
            json,
            sent: 0,
        };
        let mut passed = None;
        match lane {
            Lane::Quick if !message.is_long() => queue.quick.push_back(message),
            Lane::PastLong if !message.is_long() => {
                let long = queue.ordered.iter().position(Message::is_long);
                passed = long.map(|at| queue.ordered[at].number);
                let at = long.unwrap_or(queue.ordered.len());
                queue.ordered.insert(at, message);
            }
            _ => queue.ordered.push_back(message),
        }
        drop(queue);
        self.shared.filled.notify_one();
        Pushed { number, passed }
    }

    /// The bytes queued and not yet handed to the writer.
    pub(crate) fn waiting(&self) -> usize {
        self.queue().waiting
    }

    /// Wait until fewer than `limit` bytes wait, or until nothing more is taken.
    ///
    /// It holds nothing back, so it can be one branch of a `select!`.
    pub async fn below(&self, limit: usize) {
        loop {
            // Made before the queue is read, so that room made in between wakes it.
            let drained = self.shared.drained.notified();
            {
                let queue = self.queue();
                if queue.closed || queue.waiting < limit {
                    return;
                }
            }
            drained.await;
        }
    }

    /// Take nothing more. [`write_to`](Self::write_to) ends once what is queued
    /// is written.
    pub fn close(&self) {
        self.queue().closed = true;
        self.shared.filled.notify_one();
        self.shared.drained.notify_waiters();
    }

    /// Write what is queued until it is closed and drained, or `writer` fails.
    ///
    /// Only one may run for a connection. When it fails, what is still queued is
    /// dropped and nothing more is taken. Whoever drops it before it ends has to
    /// [`close`](Self::close), or who waits for room waits for good.
    pub async fn write_to<W: AsyncWrite + Unpin>(&self, writer: W) -> io::Result<()> {
        let written = self.write_lines(writer).await;
        if written.is_err() {
            *self.queue() = Queue {
                closed: true,
                ..Queue::default()
            };
            self.shared.drained.notify_waiters();
        }
        written
    }

    async fn write_lines<W: AsyncWrite + Unpin>(&self, mut writer: W) -> io::Result<()> {
        loop {
            let (line, closed) = {
                let mut queue = self.queue();
                (queue.next_line(), queue.closed)
            };
            let mut text = match line {
                Some(Line::Message(json)) => json,
                Some(Line::Piece(piece)) => encode_tell(&piece).expect("a piece is text"),
                None => {
                    writer.flush().await?;
                    if closed {
                        return Ok(());
                    }
                    self.shared.filled.notified().await;
                    continue;
                }
            };
            self.shared.drained.notify_waiters();
            text.push('\n');
            writer.write_all(text.as_bytes()).await?;
        }
    }

    fn queue(&self) -> MutexGuard<'_, Queue> {
        self.shared
            .queue
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

/// The line that makes call `id`, unless something in it cannot be written.
///
/// That is a path that is not UTF-8, which is the one thing the protocol's types can
/// hold and JSON cannot.
pub(crate) fn encode_call<C: Call>(id: u64, params: &C) -> serde_json::Result<String> {
    serde_json::to_string(&Request {
        jsonrpc: VERSION.to_owned(),
        id,
        method: C::METHOD.to_owned(),
        params,
    })
}

/// The line that says `params` and asks for no answer, unless it cannot be written.
pub fn encode_tell<T: Tell>(params: &T) -> serde_json::Result<String> {
    serde_json::to_string(&Notification {
        jsonrpc: VERSION.to_owned(),
        method: T::METHOD.to_owned(),
        params,
    })
}

/// The line that answers call `id`. An answer that cannot be written says so.
pub fn encode_reply(id: u64, result: &impl Serialize) -> String {
    serde_json::to_string(&Response {
        jsonrpc: VERSION.to_owned(),
        id,
        result: Some(result),
        error: None,
    })
    .unwrap_or_else(|error| {
        let error = Error::Other(format!("the answer could not be written: {error}"));
        encode_refusal(Some(id), &RpcError::failed(&error))
    })
}

/// The line that refuses call `id`, or a line whose id could not be read.
pub fn encode_refusal(id: Option<u64>, error: &RpcError) -> String {
    /// A [`Response`] whose `id` may be null.
    #[derive(Serialize)]
    struct Refused<'a> {
        jsonrpc: &'static str,
        id: Option<u64>,
        error: &'a RpcError,
    }
    serde_json::to_string(&Refused {
        jsonrpc: VERSION,
        id,
        error,
    })
    .expect("an error is text and numbers")
}

/// The line that passes on call `id` of `method` with `params` as they came.
pub fn pass_call(
    id: u64,
    method: &str,
    params: &(impl Serialize + ?Sized),
) -> serde_json::Result<String> {
    on_one_line(serde_json::to_string(&Request {
        jsonrpc: VERSION.to_owned(),
        id,
        method: method.to_owned(),
        params,
    }))
}

/// The line that passes on what `method` tells.
pub fn pass_tell(method: &str, params: &(impl Serialize + ?Sized)) -> serde_json::Result<String> {
    on_one_line(serde_json::to_string(&Notification {
        jsonrpc: VERSION.to_owned(),
        method: method.to_owned(),
        params,
    }))
}

/// The line that passes on the answer to call `id`.
#[must_use]
pub fn pass_reply(id: u64, result: &Result<Box<RawValue>, RpcError>) -> String {
    match result {
        Ok(result) => {
            on_one_line(Ok(encode_reply(id, result))).expect("only the line breaks are changed")
        }
        Err(error) => encode_refusal(Some(id), error),
    }
}

/// `json` with no line break in it. One between two of its tokens was no mistake in a message
/// that came in pieces, and inside a string there can be none.
fn on_one_line(json: serde_json::Result<String>) -> serde_json::Result<String> {
    json.map(|json| match json.contains(['\n', '\r']) {
        true => json.replace(['\n', '\r'], " "),
        false => json,
    })
}

#[cfg(test)]
mod tests;
