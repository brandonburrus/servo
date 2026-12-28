//! One end of a JSON-RPC connection with one message on each line, as both the editor and
//! `servo rpc` speak it.

use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use serde_json::value::RawValue;
use servo_agent_sdk::protocol::connection::{
    Call, INVALID_PARAMS, INVALID_REQUEST, PIECE_SIZE, Piece, Tell,
};
use servo_agent_sdk::{ErrorCode, RpcError};
use tokio::io::{AsyncBufReadExt as _, AsyncRead, AsyncWrite, AsyncWriteExt as _, BufReader};
use tokio::sync::{Notify, oneshot};

/// The most that one message may hold.
const MESSAGE_MOST: usize = 64 * 1024 * 1024;

type Answered = Result<Box<RawValue>, RpcError>;

/// What to do with the answer to a call.
type Then = Box<dyn FnOnce(Answered) + Send>;

/// One message from the other side.
pub(crate) enum Said {
    /// It is answered with the `id` as it came, which an editor may write as text.
    Call {
        id: Value,
        method: String,
        params: Box<RawValue>,
    },
    Tell {
        method: String,
        params: Box<RawValue>,
    },
    Reply {
        id: u64,
        result: Answered,
    },
    /// JSON that is none of these. It is refused when it has an `id`.
    Malformed {
        id: Option<Value>,
    },
}

/// Reads what the other side says.
pub(crate) struct Listener<R> {
    from: BufReader<R>,
    line: Vec<u8>,
    /// What has come of each message that is sent in pieces.
    pieces: BTreeMap<u64, String>,
}

impl<R: AsyncRead + Unpin> Listener<R> {
    pub(crate) fn new(from: R) -> Self {
        Self {
            from: BufReader::with_capacity(64 * 1024, from),
            line: Vec::new(),
            pieces: BTreeMap::new(),
        }
    }

    /// The next message, or nothing once there are no more. An error says why nothing more
    /// can be read.
    pub(crate) async fn next(&mut self) -> Result<Option<Said>, String> {
        while self.read_line().await? {
            let line = std::str::from_utf8(&self.line)
                .map_err(|error| format!("a line is not text: {error}"))?;
            let said = match line.trim_ascii() {
                "" => None,
                line => Some(read(line)?),
            };
            self.line.clear();
            match said {
                None => {}
                Some(Said::Tell { method, params }) if method == Piece::METHOD => {
                    if let Some(whole) = self.join(&params)? {
                        return read(&whole).map(Some);
                    }
                }
                said => return Ok(said),
            }
        }
        Ok(None)
    }

    async fn read_line(&mut self) -> Result<bool, String> {
        loop {
            let had = self.from.fill_buf().await;
            let had = had.map_err(|error| format!("it could not be read: {error}"))?;
            if had.is_empty() {
                return match self.line.is_empty() {
                    true => Ok(false),
                    false => Err("it ends within a line".to_owned()),
                };
            }
            let end = had.iter().position(|byte| *byte == b'\n');
            let upto = end.unwrap_or(had.len());
            self.line.extend_from_slice(&had[..upto]);
            self.from.consume(upto + usize::from(end.is_some()));
            if self.line.len() > MESSAGE_MOST {
                return Err(format!("a line is longer than {MESSAGE_MOST} bytes"));
            }
            if end.is_some() {
                return Ok(true);
            }
        }
    }

    fn join(&mut self, piece: &RawValue) -> Result<Option<String>, String> {
        let piece: Piece = serde_json::from_str(piece.get()).map_err(|error| error.to_string())?;
        let mut whole = self.pieces.remove(&piece.id).unwrap_or_default();
        whole.push_str(&piece.data);
        if whole.len() > MESSAGE_MOST {
            return Err(format!("a message is longer than {MESSAGE_MOST} bytes"));
        }
        if piece.last {
            return Ok(Some(whole));
        }
        self.pieces.insert(piece.id, whole);
        Ok(None)
    }
}

fn read(line: &str) -> Result<Said, String> {
    #[derive(serde::Deserialize)]
    struct Message {
        #[serde(default)]
        id: Option<Value>,
        #[serde(default)]
        method: Option<String>,
        #[serde(default)]
        params: Option<Box<RawValue>>,
        #[serde(default)]
        result: Option<Box<RawValue>>,
        #[serde(default)]
        error: Option<Value>,
    }
    let message: Message = match serde_json::from_str(line) {
        Ok(message) => message,
        Err(error) if error.is_data() => {
            // It is JSON, so what comes after it can still be read.
            let id = serde_json::from_str::<Value>(line)
                .ok()
                .and_then(|value| value.get("id").cloned());
            return Ok(Said::Malformed { id });
        }
        Err(error) => return Err(format!("a line is not JSON: {error}")),
    };
    let params = || RawValue::from_string("{}".to_owned()).expect("an object is JSON");
    let id = message.id.filter(|id| !id.is_null());
    Ok(match (id, message.method) {
        (Some(id), Some(method)) => Said::Call {
            id,
            method,
            params: message.params.unwrap_or_else(params),
        },
        (None, Some(method)) => Said::Tell {
            method,
            params: message.params.unwrap_or_else(params),
        },
        (Some(id), None) => match id.as_u64() {
            Some(id) => Said::Reply {
                id,
                result: match (message.error, message.result) {
                    (Some(error), _) => Err(problem(&error)),
                    (None, Some(result)) => Ok(result),
                    // An answer of `null` is one all the same.
                    (None, None) => Ok(params()),
                },
            },
            None => Said::Malformed { id: None },
        },
        (None, None) => Said::Malformed { id: None },
    })
}

/// An error of the other side. Its `data` can be anything in an editor's.
fn problem(error: &Value) -> RpcError {
    serde_json::from_value(error.clone()).unwrap_or_else(|_| {
        let code = error.get("code").and_then(Value::as_i64);
        let code = code.and_then(|code| i32::try_from(code).ok());
        let message = error.get("message").and_then(Value::as_str);
        RpcError::with_code(
            code.unwrap_or(INVALID_REQUEST),
            message.unwrap_or("an error"),
        )
    })
}

/// What a call is given, read as what the method takes.
pub(crate) fn given<T: DeserializeOwned>(params: &RawValue) -> Result<T, RpcError> {
    serde_json::from_str(params.get()).map_err(|error| {
        let problem = format!("the parameters could not be read: {error}");
        RpcError::with_code(INVALID_PARAMS, problem)
    })
}

/// Says things to the other side, and waits for its answers.
#[derive(Clone)]
pub(crate) struct Peer {
    shared: Arc<Shared>,
    /// The most of a message that goes in one line, for a side that joins pieces.
    piece: Option<usize>,
}

#[derive(Default)]
struct Shared {
    out: Mutex<Out>,
    /// Something is to be written, or no more is to come.
    added: Notify,
    /// Something was written.
    written: Notify,
    calls: Mutex<Calls>,
}

#[derive(Default)]
struct Out {
    lines: VecDeque<String>,
    /// The bytes in `lines`.
    held: usize,
    closed: bool,
}

#[derive(Default)]
struct Calls {
    waiting: BTreeMap<u64, Then>,
    last: u64,
    /// The other side is gone.
    lost: bool,
}

#[derive(Serialize)]
struct Asked<'a, T: ?Sized> {
    jsonrpc: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    id: Option<u64>,
    method: &'a str,
    params: &'a T,
}

#[derive(Serialize)]
struct Answer<'a, T: ?Sized> {
    jsonrpc: &'static str,
    id: &'a Value,
    result: &'a T,
}

#[derive(Serialize)]
struct Refusal<'a> {
    jsonrpc: &'static str,
    id: &'a Value,
    error: &'a RpcError,
}

const JSONRPC: &str = "2.0";

impl Peer {
    /// The editor, which takes each message whole.
    pub(crate) fn editor() -> Self {
        Self {
            shared: Arc::default(),
            piece: None,
        }
    }

    /// `servo rpc`, whose lines have a limit.
    pub(crate) fn servo() -> Self {
        Self {
            shared: Arc::default(),
            piece: Some(PIECE_SIZE),
        }
    }

    /// Write what is said to `output` until nothing more comes.
    pub(crate) async fn write_to(&self, mut output: impl AsyncWrite + Unpin) -> io::Result<()> {
        loop {
            let added = self.shared.added.notified();
            let (lines, closed) = {
                let mut out = self.out();
                (std::mem::take(&mut out.lines), out.closed)
            };
            if lines.is_empty() {
                if closed {
                    return output.shutdown().await;
                }
                added.await;
                continue;
            }
            for line in lines {
                output.write_all(line.as_bytes()).await?;
                self.out().held -= line.len();
                self.shared.written.notify_waiters();
            }
            output.flush().await?;
        }
    }

    /// Wait until less than `bytes` is on its way.
    pub(crate) async fn below(&self, bytes: usize) {
        loop {
            let written = self.shared.written.notified();
            let mut written = std::pin::pin!(written);
            written.as_mut().enable();
            if self.out().held < bytes {
                return;
            }
            written.await;
        }
    }

    /// Say no more. What is on its way still goes out.
    pub(crate) fn close(&self) {
        self.out().closed = true;
        self.shared.added.notify_one();
    }

    /// Call `method`, and have `then` take the answer, before anything that is said after it is
    /// read. It gives back the number of the call. `then` never runs once the other side is
    /// gone.
    pub(crate) fn call_then(
        &self,
        method: &str,
        params: &(impl Serialize + ?Sized),
        then: impl FnOnce(Answered) + Send + 'static,
    ) -> u64 {
        let mut calls = self.calls();
        if calls.lost {
            return 0;
        }
        calls.last += 1;
        let id = calls.last;
        calls.waiting.insert(id, Box::new(then));
        // While the calls are held, so that they arrive in the order of their numbers.
        self.push(&Asked {
            jsonrpc: JSONRPC,
            id: Some(id),
            method,
            params,
        });
        id
    }

    /// Call `method` and wait for the answer.
    pub(crate) async fn call(&self, method: &str, params: &(impl Serialize + ?Sized)) -> Answered {
        let (then, answer) = oneshot::channel();
        self.call_then(method, params, move |answer| drop(then.send(answer)));
        answer.await.unwrap_or_else(|_| Err(gone()))
    }

    /// Ask what a type of the protocol stands for.
    pub(crate) async fn ask<C: Call>(&self, call: &C) -> Result<C::Reply, RpcError> {
        self.call(C::METHOD, call).await.and_then(|it| given(&it))
    }

    pub(crate) fn tell(&self, method: &str, params: &impl Serialize) {
        self.push(&Asked {
            jsonrpc: JSONRPC,
            id: None,
            method,
            params,
        });
    }

    pub(crate) fn answer(&self, id: &Value, answer: Result<impl Serialize, RpcError>) {
        match answer {
            Ok(result) => self.push(&Answer {
                jsonrpc: JSONRPC,
                id,
                result: &result,
            }),
            Err(error) => self.push(&Refusal {
                jsonrpc: JSONRPC,
                id,
                error: &error,
            }),
        }
    }

    /// Give the call `id` its answer. One that nobody waits for any more is dropped.
    pub(crate) fn heard(&self, id: u64, answer: Answered) {
        let then = self.calls().waiting.remove(&id);
        if let Some(then) = then {
            then(answer);
        }
    }

    /// Wait for the answer to call `id` no longer, and say whether anybody did.
    pub(crate) fn forget(&self, id: u64) -> bool {
        self.calls().waiting.remove(&id).is_some()
    }

    /// The other side is gone, so nothing that waits is answered.
    pub(crate) fn lost(&self) {
        let waiting = {
            let mut calls = self.calls();
            calls.lost = true;
            std::mem::take(&mut calls.waiting)
        };
        // Not while the calls are held, since what is dropped can have some of its own.
        drop(waiting);
    }

    fn push(&self, message: &impl Serialize) {
        // What cannot be written is a path that is not text, and those are left out before.
        let Ok(line) = serde_json::to_string(message) else {
            return;
        };
        let mut out = self.out();
        if out.closed {
            return;
        }
        match self.piece {
            Some(most) if line.len() > most => {
                for piece in in_pieces(&line, most) {
                    out.add(piece);
                }
            }
            _ => out.add(line),
        }
        drop(out);
        self.shared.added.notify_one();
    }

    fn out(&self) -> MutexGuard<'_, Out> {
        self.shared
            .out
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn calls(&self) -> MutexGuard<'_, Calls> {
        self.shared
            .calls
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }
}

impl Out {
    fn add(&mut self, mut line: String) {
        line.push('\n');
        self.held += line.len();
        self.lines.push_back(line);
    }
}

/// `line` as pieces that each fit in a line. They go out behind each other, so every message
/// can have the same number.
fn in_pieces(line: &str, most: usize) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut rest = line;
    while !rest.is_empty() {
        let (data, after) = rest.split_at(rest.floor_char_boundary(most));
        rest = after;
        let piece = serde_json::json!({
            "jsonrpc": JSONRPC,
            "method": Piece::METHOD,
            "params": {"id": 1, "data": data, "last": rest.is_empty()},
        });
        pieces.push(piece.to_string());
    }
    pieces
}

fn gone() -> RpcError {
    RpcError::of(
        ErrorCode::Connect,
        "the connection was lost",
        "open the session again",
    )
}

#[cfg(test)]
mod tests;
