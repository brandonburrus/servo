//! JSON-RPC over the runtime's standard input and output, each message behind a
//! `Content-Length` header.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use serde_json::{Value, json};
use servo_agent_sdk::{Error, Result};
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
};
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

/// The largest message read. A header past it is a broken stream, not a message to
/// make room for.
const MAX_MESSAGE_BYTES: usize = 256 * 1024 * 1024;

/// The longest header line read.
const MAX_HEADER_BYTES: u64 = 8 * 1024;

/// How long a call that asks no model may take.
const CALL_TIMEOUT: Duration = Duration::from_secs(60);

/// JSON-RPC's "method not found".
const NOT_FOUND: i64 = -32601;

/// One event of one conversation.
#[derive(Clone, Debug)]
pub(crate) struct Event {
    pub(crate) kind: String,
    /// Set when it is a sub-agent's and not the conversation's own.
    pub(crate) agent: bool,
    pub(crate) data: Value,
}

/// A connection to a runtime. Dropping it stops reading and closes the runtime's input,
/// which the runtime ends at.
pub(crate) struct Connection {
    shared: Arc<Shared>,
    out: mpsc::UnboundedSender<Vec<u8>>,
    reading: JoinHandle<()>,
}

#[derive(Default)]
struct Shared {
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    next_id: u64,
    waiting: HashMap<u64, oneshot::Sender<Result<Value>>>,
    listening: HashMap<String, mpsc::UnboundedSender<Event>>,
    closed: bool,
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Connection {
    /// Speak over `input`, what the runtime writes, and `output`, what it reads.
    pub(crate) fn new<R, W>(input: R, output: W) -> Self
    where
        R: tokio::io::AsyncRead + Send + Unpin + 'static,
        W: AsyncWrite + Send + Unpin + 'static,
    {
        let shared = Arc::new(Shared::default());
        let (out, to_write) = mpsc::unbounded_channel();
        tokio::spawn(write(output, to_write));
        let reading = tokio::spawn(read(
            BufReader::new(input),
            Arc::clone(&shared),
            out.downgrade(),
        ));
        Self {
            shared,
            out,
            reading,
        }
    }

    /// Whether the runtime is gone.
    pub(crate) fn is_closed(&self) -> bool {
        self.shared.lock().closed
    }

    /// The events of `session` from now on, which end when the runtime does.
    pub(crate) fn listen(&self, session: &str) -> mpsc::UnboundedReceiver<Event> {
        let (send, receive) = mpsc::unbounded_channel();
        let mut state = self.shared.lock();
        if !state.closed {
            state.listening.insert(session.to_owned(), send);
        }
        receive
    }

    pub(crate) fn stop_listening(&self, session: &str) {
        self.shared.lock().listening.remove(session);
    }

    /// Ask for `method` and wait for the answer.
    pub(crate) async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let (send, receive) = oneshot::channel();
        let id = {
            let mut state = self.shared.lock();
            if state.closed {
                return Err(gone());
            }
            state.next_id += 1;
            let id = state.next_id;
            state.waiting.insert(id, send);
            id
        };
        self.write(&request(id, method, params));
        match tokio::time::timeout(CALL_TIMEOUT, receive).await {
            Ok(Ok(answer)) => answer,
            Ok(Err(_)) => Err(gone()),
            Err(_) => {
                self.shared.lock().waiting.remove(&id);
                Err(Error::Timeout(format!(
                    "the copilot program did not answer {method} within {} seconds",
                    CALL_TIMEOUT.as_secs()
                )))
            }
        }
    }

    /// Ask for `method` without waiting, for a caller that is going away.
    pub(crate) fn tell(&self, method: &str, params: Value) {
        let id = {
            let mut state = self.shared.lock();
            state.next_id += 1;
            state.next_id
        };
        self.write(&request(id, method, params));
    }

    fn write(&self, message: &Value) {
        // A writer that is gone has closed the connection, which the reader reports.
        let _ = self.out.send(framed(message));
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.reading.abort();
    }
}

fn request(id: u64, method: &str, params: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })
}

pub(crate) fn framed(message: &Value) -> Vec<u8> {
    let body = message.to_string();
    let mut bytes = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    bytes.extend_from_slice(body.as_bytes());
    bytes
}

fn gone() -> Error {
    Error::Connect("the copilot program stopped".to_owned())
}

async fn write<W: AsyncWrite + Unpin>(
    mut output: W,
    mut to_write: mpsc::UnboundedReceiver<Vec<u8>>,
) {
    while let Some(bytes) = to_write.recv().await {
        if output.write_all(&bytes).await.is_err() || output.flush().await.is_err() {
            return;
        }
    }
    let _ = output.shutdown().await;
}

async fn read<R: AsyncBufRead + Unpin>(
    mut input: R,
    shared: Arc<Shared>,
    out: mpsc::WeakUnboundedSender<Vec<u8>>,
) {
    loop {
        match read_message(&mut input).await {
            Ok(Some(message)) => take(message, &shared, &out),
            Ok(None) => break,
            Err(error) => {
                tracing::warn!(target: "servo_copilot", "reading from copilot failed: {error}");
                break;
            }
        }
    }
    let mut state = shared.lock();
    state.closed = true;
    state.waiting.clear();
    state.listening.clear();
}

/// The next message, or `None` at the end of the stream.
pub(crate) async fn read_message<R: AsyncBufRead + Unpin>(
    input: &mut R,
) -> std::io::Result<Option<Value>> {
    let broken = |what: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_owned());
    let mut length = None;
    loop {
        let mut line = Vec::new();
        let read = (&mut *input)
            .take(MAX_HEADER_BYTES)
            .read_until(b'\n', &mut line)
            .await?;
        if read == 0 {
            return Ok(None);
        }
        if line.last() != Some(&b'\n') {
            return Err(broken("a header line has no end"));
        }
        let line = String::from_utf8_lossy(&line);
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let length = length
        .filter(|length| *length <= MAX_MESSAGE_BYTES)
        .ok_or_else(|| broken("a message states no usable length"))?;
    let mut body = vec![0; length];
    input.read_exact(&mut body).await?;
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|error| broken(&error.to_string()))
}

fn take(mut message: Value, shared: &Shared, out: &mpsc::WeakUnboundedSender<Vec<u8>>) {
    let id = message.get("id").cloned();
    match (message["method"].as_str(), id) {
        (Some("session.event"), None) => {
            let params = message["params"].take();
            let session = params["sessionId"].as_str().unwrap_or_default();
            let state = shared.lock();
            if let Some(listener) = state.listening.get(session)
                && let Some(event) = event(&params["event"])
            {
                let _ = listener.send(event);
            }
        }
        (Some(_), None) => {}
        // Servo offers the runtime nothing to call, and one left without an answer
        // would wait.
        (Some(method), Some(id)) => {
            tracing::debug!(target: "servo_copilot", method, "refused a call from copilot");
            if let Some(out) = out.upgrade() {
                let _ = out.send(framed(&json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": NOT_FOUND, "message": "not supported" },
                })));
            }
        }
        (None, Some(id)) => {
            let waiting = id.as_u64().and_then(|id| shared.lock().waiting.remove(&id));
            if let Some(waiting) = waiting {
                let _ = waiting.send(answer(message));
            }
        }
        (None, None) => {}
    }
}

fn event(value: &Value) -> Option<Event> {
    Some(Event {
        kind: value["type"].as_str()?.to_owned(),
        agent: value["agentId"].is_string(),
        data: value["data"].clone(),
    })
}

fn answer(mut message: Value) -> Result<Value> {
    match message.get("error") {
        Some(error) => {
            let said = error["message"].as_str().unwrap_or("no reason given");
            // "Request <method> failed with message: <reason>" says nothing of use
            // before its last part.
            let said = said
                .split_once(" failed with message: ")
                .map_or(said, |(_, reason)| reason);
            Err(Error::Other(format!("copilot refused: {said}")))
        }
        None => Ok(message["result"].take()),
    }
}

#[cfg(test)]
mod tests;
