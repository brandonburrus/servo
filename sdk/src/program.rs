//! The `servo rpc` that the sessions of an agent run in, and what is said to it.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::value::RawValue;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt as _};
use tokio::process::{Child, Command};
use tokio::sync::{mpsc, oneshot};

use super::error::{Error, Result, VERSION};
use super::home::Home;
use super::session::Heard;
use servo_agent_protocol::RpcError;
use servo_agent_protocol::connection::{Call, PIECE_SIZE, Piece, Tell as _};
use servo_agent_protocol::framing::{Frames, piece_of};
use servo_agent_protocol::rpc::{App, Hello, IN_SESSION, SessionEnded, Welcome};

/// The variables that `servo` gets of this program's. The rest can hold keys, and no command
/// of the model's needs them.
const PASSED: [&str; 18] = [
    "PATH",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TZ",
    "TMPDIR",
    "USER",
    "LOGNAME",
    "SHELL",
    "HTTP_PROXY",
    "HTTPS_PROXY",
    "NO_PROXY",
    "http_proxy",
    "https_proxy",
    "no_proxy",
    "SSL_CERT_FILE",
    "SSL_CERT_DIR",
    "SERVO_MODELS_DEV_URL",
];

/// The most of a message that `servo` may still be sending.
const MESSAGE_MOST: usize = 64 * 1024 * 1024;

/// How long `servo` may take to say that it is there.
const TO_START: Duration = Duration::from_secs(30);

/// How long `servo` may take to end its sessions once this program lets it go.
const TO_END: Duration = Duration::from_secs(2);

/// How much of what `servo` says went wrong is kept.
const LAST_WORDS: usize = 4 * 1024;

/// A connection to `servo rpc`.
#[derive(Debug)]
pub(super) struct Program {
    /// What is on its way there. Without it the other side ends.
    out: Mutex<Option<mpsc::UnboundedSender<String>>>,
    shared: Arc<Shared>,
    last: AtomicU64,
    /// The process, when this started one.
    process: Mutex<Option<Child>>,
    /// Removed once the process is gone.
    home: Option<Arc<Home>>,
}

/// What the task has that reads.
#[derive(Debug, Default)]
struct Shared {
    state: Mutex<State>,
    last_words: Mutex<Vec<u8>>,
}

#[derive(Debug, Default)]
struct State {
    /// Who waits for an answer, by the number of the call.
    waiting: BTreeMap<u64, oneshot::Sender<std::result::Result<Box<RawValue>, RpcError>>>,
    /// Who hears what a session says, by its handle.
    sessions: BTreeMap<String, mpsc::UnboundedSender<Heard>>,
    /// Why nothing more comes.
    over: Option<String>,
}

fn locked<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A line from `servo`, with what it is about unread.
#[derive(Deserialize)]
struct Said {
    #[serde(default)]
    id: Option<Value>,
    #[serde(default)]
    method: Option<String>,
    #[serde(default)]
    params: Option<Box<RawValue>>,
    #[serde(default)]
    result: Option<Box<RawValue>>,
    #[serde(default)]
    error: Option<RpcError>,
}

#[derive(Deserialize)]
struct Within {
    handle: String,
    params: Box<RawValue>,
}

impl Program {
    /// Start `servo rpc` from `program`, or from the `servo` on the `PATH`, with its files in
    /// `home`.
    pub(super) async fn start(
        program: Option<&Path>,
        home: Arc<Home>,
        user_home: Option<PathBuf>,
    ) -> Result<Arc<Self>> {
        let name = program.unwrap_or(Path::new("servo"));
        let mut command = Command::new(name);
        command.arg("rpc").env_clear();
        for name in PASSED {
            if let Some(value) = std::env::var_os(name) {
                command.env(name, value);
            }
        }
        command
            .env("HOME", user_home.unwrap_or_else(|| home.path.clone()))
            .env("SERVO_HOME", &home.path)
            // What a terminal tells a whole group, such as with Ctrl-C, is for this program to
            // act on. That ends when its input does.
            .process_group(0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut process = command
            .spawn()
            .map_err(|error| Error::NoServo(format!("{}: {error}", name.display())))?;
        let (Some(input), Some(output), Some(errors)) = (
            process.stdin.take(),
            process.stdout.take(),
            process.stderr.take(),
        ) else {
            return Err(Error::NoServo("it cannot be spoken to".to_owned()));
        };
        let input = input.into_owned_fd();
        let input = input.map_err(|error| Error::NoServo(error.to_string()))?;
        let (out, lines) = mpsc::unbounded_channel();
        // A thread, because what is left is written while this is dropped, when no task runs.
        std::thread::spawn(move || write(input.into(), lines));
        let program = Self::connected(output, out, Some(process), Some(home));
        tokio::spawn(keep_last_words(errors, Arc::clone(&program.shared)));
        match tokio::time::timeout(TO_START, program.greet()).await {
            Ok(greeted) => greeted.map(|()| program),
            Err(_) => Err(Error::NoServo("it does not answer".to_owned())),
        }
    }

    /// Speak to the `servo rpc` that says `output` and hears `lines`.
    pub(super) fn connected(
        output: impl AsyncRead + Send + Unpin + 'static,
        out: mpsc::UnboundedSender<String>,
        process: Option<Child>,
        home: Option<Arc<Home>>,
    ) -> Arc<Self> {
        let shared = Arc::new(Shared::default());
        tokio::spawn(read(output, Arc::clone(&shared), out.downgrade()));
        Arc::new(Self {
            out: Mutex::new(Some(out)),
            shared,
            last: AtomicU64::new(0),
            process: Mutex::new(process),
            home,
        })
    }

    /// Say hello, and hold the other side to this crate's version.
    pub(super) async fn greet(&self) -> Result<()> {
        let hello = Hello::new(App::new("servo-agent-sdk", VERSION));
        let welcome: Welcome = match self.call(&hello).await {
            Ok(welcome) => welcome,
            Err(Error::Gone(why)) => return Err(Error::NoServo(why)),
            Err(error) => return Err(error),
        };
        let wanted = minor_of(VERSION);
        if minor_of(&welcome.version) != wanted {
            return Err(Error::WrongServo {
                found: welcome.version,
                wanted: wanted.to_owned(),
            });
        }
        Ok(())
    }

    /// Whether its sessions are kept once they have ended.
    pub(super) fn keeps(&self) -> bool {
        self.home.as_ref().is_none_or(|home| !home.is_temporary)
    }

    /// Whether it can still be spoken to.
    pub(super) fn is_there(&self) -> bool {
        locked(&self.shared.state).over.is_none()
    }

    pub(super) async fn call<C: Call>(&self, call: &C) -> Result<C::Reply> {
        self.ask(C::METHOD, json!(call)).await
    }

    /// Call the session that is open as `handle`.
    pub(super) async fn call_in<C: Call>(&self, handle: &str, call: &C) -> Result<C::Reply> {
        let method = format!("{IN_SESSION}{}", C::METHOD);
        self.ask(&method, json!({"handle": handle, "params": call}))
            .await
    }

    async fn ask<T: DeserializeOwned>(&self, method: &str, params: Value) -> Result<T> {
        let answer = self.send(method, params)?;
        let gone = || Error::Gone(self.why_over());
        let answer = answer.await.map_err(|_| gone())??;
        serde_json::from_str(answer.get())
            .map_err(|error| Error::Failed(format!("{method} was answered with {error}")))
    }

    /// Send a call without waiting for its answer.
    pub(super) fn send(
        &self,
        method: &str,
        params: Value,
    ) -> Result<oneshot::Receiver<std::result::Result<Box<RawValue>, RpcError>>> {
        let id = self.last.fetch_add(1, Ordering::Relaxed) + 1;
        let (tell, answer) = oneshot::channel();
        {
            let mut state = locked(&self.shared.state);
            if state.over.is_none() {
                state.waiting.insert(id, tell);
            }
        }
        self.say(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        Ok(answer)
    }

    /// Answer the call `id` of the other side.
    pub(super) fn answer(&self, id: &Value, result: Value) {
        self.say(&json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    /// Say that the call `id` of the other side has no answer.
    pub(super) fn refuse(&self, id: &Value, why: &str) {
        let error = RpcError::with_code(-32000, why.to_owned());
        self.say(&json!({"jsonrpc": "2.0", "id": id, "error": error}));
    }

    fn say(&self, said: &Value) {
        if let Some(out) = &*locked(&self.out) {
            say_to(out, said.to_string());
        }
    }

    /// Hear what the session that is open as `handle` says, from here on.
    pub(super) fn listen(&self, handle: &str) -> mpsc::UnboundedReceiver<Heard> {
        let (tell, heard) = mpsc::unbounded_channel();
        let mut state = locked(&self.shared.state);
        if state.over.is_none() {
            state.sessions.insert(handle.to_owned(), tell);
        }
        heard
    }

    pub(super) fn forget(&self, handle: &str) {
        locked(&self.shared.state).sessions.remove(handle);
    }

    pub(super) fn why_over(&self) -> String {
        let over = locked(&self.shared.state).over.clone();
        let why = over.unwrap_or_else(|| "servo has ended".to_owned());
        let words = locked(&self.shared.last_words);
        match String::from_utf8_lossy(&words).trim() {
            "" => why,
            words => format!("{why}: {words}"),
        }
    }
}

impl Drop for Program {
    /// Let go of `servo`, which ends its sessions, and wait for that so that nothing is left in
    /// a home that goes too.
    fn drop(&mut self) {
        locked(&self.out).take();
        let Some(mut process) = locked(&self.process).take() else {
            return;
        };
        let give_up = Instant::now() + TO_END;
        while Instant::now() < give_up {
            if !matches!(process.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = process.start_kill();
    }
}

/// The version up to its last number, which has to be the same on both sides until 1.0.
fn minor_of(version: &str) -> &str {
    version.rsplit_once('.').map_or(version, |(minor, _)| minor)
}

/// Send `json`, in pieces when it is too long for a line.
fn say_to(out: &mpsc::UnboundedSender<String>, json: String) {
    static LAST: AtomicU64 = AtomicU64::new(0);
    if json.len() <= PIECE_SIZE {
        let _ = out.send(json);
        return;
    }
    let id = LAST.fetch_add(1, Ordering::Relaxed);
    let mut sent = 0;
    loop {
        let piece = piece_of(id, &json, sent);
        sent += piece.data.len();
        let told = json!({"jsonrpc": "2.0", "method": Piece::METHOD, "params": piece});
        let _ = out.send(told.to_string());
        if piece.last {
            return;
        }
    }
}

/// Write each of `lines` until there are no more, and then close `input`.
fn write(mut input: std::fs::File, mut lines: mpsc::UnboundedReceiver<String>) {
    while let Some(mut line) = lines.blocking_recv() {
        line.push('\n');
        // One that reads no more is over, which whoever reads from it finds out.
        if input.write_all(line.as_bytes()).is_err() {
            return;
        }
    }
}

async fn read(
    output: impl AsyncRead + Unpin,
    shared: Arc<Shared>,
    out: mpsc::WeakUnboundedSender<String>,
) {
    let mut frames = Frames::new(output, MESSAGE_MOST);
    let why = loop {
        let line = match frames.next_line().await {
            Ok(Some(line)) => line,
            Ok(None) => break "servo has ended".to_owned(),
            Err(error) => break error.to_string(),
        };
        let said: Said = match serde_json::from_str(line) {
            Ok(said) => said,
            Err(error) => break format!("servo said what cannot be read: {error}"),
        };
        if said.method.as_deref() != Some(Piece::METHOD) {
            shared.take(said, &out);
            continue;
        }
        let piece = said
            .params
            .and_then(|it| serde_json::from_str(it.get()).ok());
        let whole = match piece.map(|piece| frames.join(piece)) {
            Some(Ok(None)) => continue,
            Some(Ok(Some(whole))) => serde_json::from_str(&whole).ok(),
            Some(Err(error)) => break error.to_string(),
            None => None,
        };
        match whole {
            Some(said) => shared.take(said, &out),
            None => break "servo said what cannot be read".to_owned(),
        }
    };
    // Who waits hears that nothing comes, because what would tell them is dropped here.
    let (waiting, sessions) = {
        let mut state = locked(&shared.state);
        state.over = Some(why);
        (
            std::mem::take(&mut state.waiting),
            std::mem::take(&mut state.sessions),
        )
    };
    drop((waiting, sessions));
}

impl Shared {
    fn take(&self, said: Said, out: &mpsc::WeakUnboundedSender<String>) {
        let Some(method) = said.method else {
            let id = said.id.as_ref().and_then(Value::as_u64);
            let waits = id.and_then(|id| locked(&self.state).waiting.remove(&id));
            if let Some(waits) = waits {
                let answer = match (said.error, said.result) {
                    (Some(error), _) => Err(error),
                    (None, result) => Ok(result.unwrap_or_else(|| RawValue::NULL.to_owned())),
                };
                let _ = waits.send(answer);
            }
            return;
        };
        let params = said.params.as_ref().map_or("null", |params| params.get());
        if method == SessionEnded::METHOD {
            if let Ok(ended) = serde_json::from_str::<SessionEnded>(params) {
                let session = locked(&self.state).sessions.remove(&ended.handle);
                if let Some(session) = session {
                    let _ = session.send(Heard::Ended(ended.problem));
                }
            }
            return;
        }
        let heard = method.strip_prefix(IN_SESSION).and_then(|method| {
            let within: Within = serde_json::from_str(params).ok()?;
            let heard = Heard::of(method, said.id.as_ref(), within.params.get())?;
            let state = locked(&self.state);
            state.sessions.get(&within.handle)?.send(heard).ok()
        });
        // A question that this side has no answer to must not be waited for.
        if let (None, Some(id), Some(out)) = (heard, said.id, out.upgrade()) {
            let error = RpcError::with_code(-32601, format!("no {method} here"));
            say_to(
                &out,
                json!({"jsonrpc": "2.0", "id": id, "error": error}).to_string(),
            );
        }
    }
}

/// Keep the end of what `servo` writes to its error output, which says why it ended.
async fn keep_last_words(mut errors: impl AsyncRead + Unpin, shared: Arc<Shared>) {
    let mut read = [0; 1024];
    while let Ok(count @ 1..) = errors.read(&mut read).await {
        let mut words = locked(&shared.last_words);
        words.extend_from_slice(&read[..count]);
        let over = words.len().saturating_sub(LAST_WORDS);
        words.drain(..over);
    }
}

#[cfg(test)]
mod tests;
