//! One end of a JSON-RPC connection with one message on each line, as both the editor and
//! `servo rpc` speak it.

use std::collections::{BTreeMap, VecDeque};
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use serde_json::value::RawValue;
use servo_agent_plugin_sdk::framing::{FrameError, Frames, piece_of, read_params};
use servo_agent_plugin_sdk::protocol::connection::{
    Call, INVALID_REQUEST, PIECE_SIZE, Piece, Tell,
};
use servo_agent_plugin_sdk::{ErrorCode, RpcError};
use tokio::io::{AsyncRead, AsyncWrite, AsyncWriteExt as _};
use tokio::sync::{Notify, oneshot};

/// The most that one message of an editor may hold.
const EDITOR_MOST: usize = 64 * 1024 * 1024;

/// The most that `servo rpc` may have on its way here in pieces: as much as a host may to it,
/// since it passes that on.
const SERVO_MOST: usize = 256 * 1024 * 1024;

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
///
/// Unlike the two ends of a session connection it does not ask for `jsonrpc`, which no editor
/// is refused for.
pub(crate) struct Listener<R>(Frames<R>);

impl<R: AsyncRead + Unpin> Listener<R> {
    /// An editor sends each message whole, however long that is.
    pub(crate) fn to_editor(from: R) -> Self {
        Self(Frames::new(from, EDITOR_MOST).with_line_limit(EDITOR_MOST))
    }

    pub(crate) fn to_servo(from: R) -> Self {
        Self(Frames::new(from, SERVO_MOST))
    }

    /// The next message, or nothing once there are no more. An error says why nothing more
    /// can be read.
    pub(crate) async fn next(&mut self) -> Result<Option<Said>, FrameError> {
        while let Some(line) = self.0.next_line().await? {
            match read(line)? {
                Said::Tell { method, params } if method == Piece::METHOD => {
                    let Ok(piece) = serde_json::from_str(params.get()) else {
                        return Ok(Some(Said::Malformed { id: None }));
                    };
                    if let Some(whole) = self.0.join(piece)? {
                        return read(&whole).map(Some);
                    }
                }
                said => return Ok(Some(said)),
            }
        }
        Ok(None)
    }
}

fn read(line: &str) -> Result<Said, FrameError> {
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
        Err(error) => return Err(FrameError::NotJson(error.to_string())),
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
    read_params(params.get())
}

/// Says things to the other side, and waits for its answers.
#[derive(Clone)]
pub(crate) struct Peer {
    shared: Arc<Shared>,
    /// Whether the other side joins the pieces of a message that is too long for a line.
    joins: bool,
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
    /// How many messages went in pieces.
    long: u64,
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
            joins: false,
        }
    }

    /// `servo rpc`, whose lines have a limit.
    pub(crate) fn servo() -> Self {
        Self {
            shared: Arc::default(),
            joins: true,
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
        match self.joins && line.len() > PIECE_SIZE {
            true => out.add_in_pieces(&line),
            false => out.add(line),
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

    fn add_in_pieces(&mut self, message: &str) {
        self.long += 1;
        let mut sent = 0;
        while sent < message.len() {
            let piece = piece_of(self.long, message, sent);
            sent += piece.data.len();
            let line = serde_json::to_string(&Asked {
                jsonrpc: JSONRPC,
                id: None,
                method: Piece::METHOD,
                params: &piece,
            });
            self.add(line.expect("a piece is text"));
        }
    }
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
