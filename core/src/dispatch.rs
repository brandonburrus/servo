//! The dispatcher: the socket a `servo` shim on `PATH` reaches to run a plugin
//! command inside the session that owns it.
//!
//! Protocol: `spec/tech/protocols.md#dispatcher-protocol`. One connection carries
//! one invocation, and the socket lives in the session's runtime directory with a
//! token only this session knows, so nothing else in the workspace can drive a
//! plugin through it.
//!
//! The listener is a tokio task owned by [`Dispatcher`]; dropping the dispatcher
//! stops it and unlinks the socket. Nothing here touches the shell: the shims and
//! the `SERVO_*` environment are handed to it through [`Dispatcher::shell_env`].

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::Instant;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use servo_plugin_api::{Command, CommandIo, CommandSpec, Invocation, RegisteredCommand};
use servo_protocol::{
    CallId, EventPayload, InvocationId, InvokeParams, InvokeResult, METHOD_INVOKE, METHOD_OUTPUT,
    Notification, OUTPUT_CHUNK, OutputParams, REQUEST_LIMIT, Refusal, Request, Response, RpcError,
    STDIN_LIMIT, SessionId, Stream, VERSION,
};
use subtle::ConstantTimeEq as _;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;

use crate::events::Emitter;
use crate::id;

/// The token's length in bytes. 256 bits is not a password: it is a value nothing
/// else can guess, and the socket's permissions are the other half of the gate.
const TOKEN_BYTES: usize = 32;

/// The longest `sun_path` a Unix socket may have, with room for the terminating
/// NUL. A path over this is refused by the kernel, so it is what picks the
/// fallback directory.
const SUN_PATH_MAX: usize = 100;

/// A dispatcher that could not be started, in the two lines the CLI prints.
#[derive(Debug)]
pub struct DispatchError {
    problem: String,
    hint: String,
}

impl DispatchError {
    fn new(problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            problem: problem.into(),
            hint: hint.into(),
        }
    }

    /// What went wrong, in one line.
    #[must_use]
    pub fn problem(&self) -> &str {
        &self.problem
    }

    /// What to do about it.
    #[must_use]
    pub fn hint(&self) -> &str {
        &self.hint
    }
}

impl fmt::Display for DispatchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.problem)
    }
}

impl std::error::Error for DispatchError {}

/// The `bash` call that is running, while it runs.
///
/// A plugin invocation that arrives during one is recorded against it, which is
/// what lets a log reader tie a command's output to the tool call that caused it.
///
/// The scope owns the guard: whether the call ends at an exit code, an error or a
/// cancellation, dropping it is what says no call is running.
pub(crate) struct CallScope {
    active: Arc<Mutex<Option<CallId>>>,
}

impl CallScope {
    pub(crate) fn new(dispatcher: Arc<Dispatcher>, call_id: &CallId) -> Self {
        let active = Arc::clone(&dispatcher.active);
        *active.lock().unwrap_or_else(PoisonError::into_inner) = Some(call_id.clone());
        Self { active }
    }
}

impl Drop for CallScope {
    fn drop(&mut self) {
        *self.active.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

impl fmt::Debug for CallScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let call_id = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        f.debug_struct("CallScope")
            .field("call_id", &*call_id)
            .finish()
    }
}

/// The session's hosted commands, reachable one invocation at a time.
pub struct Dispatcher {
    socket: PathBuf,
    token: String,
    bin: Option<PathBuf>,
    session_id: Option<SessionId>,
    active: Arc<Mutex<Option<CallId>>>,
    closed: Arc<AtomicBool>,
    warnings: Vec<String>,
    listener: tokio::task::JoinHandle<()>,
}

impl fmt::Debug for Dispatcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Dispatcher")
            .field("socket", &self.socket)
            .field("bin", &self.bin)
            .field("session_id", &self.session_id)
            .finish_non_exhaustive()
    }
}

impl Dispatcher {
    /// Bind the socket, install the shims, and start accepting.
    ///
    /// `bin` is the directory the session hands its shell on `PATH`; every command
    /// in `commands` gets a symlink there pointing at this executable, so a shim
    /// is the same binary in a different name. A caller with no shell to put that
    /// directory on passes `None`: the socket is still served, and nothing is
    /// installed.
    pub fn start(
        session_id: Option<SessionId>,
        bin: Option<PathBuf>,
        commands: &[RegisteredCommand],
        emitter: Emitter,
    ) -> Result<Self, DispatchError> {
        let table = command_table(commands);
        let token = mint_token()?;
        let socket = socket_path();

        let dir = socket.parent().map_or_else(PathBuf::new, Path::to_path_buf);
        crate::store::create_dir_private(&dir).map_err(|error| {
            DispatchError::new(
                format!(
                    "the runtime directory {} could not be made: {error}",
                    dir.display()
                ),
                "a session needs a place for its socket; check `$XDG_RUNTIME_DIR`",
            )
        })?;
        // A socket file at this path is one a dead servo left: the name is minted
        // per session, so nothing else can own it.
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).map_err(|error| {
            DispatchError::new(
                format!(
                    "the dispatcher socket {} could not be bound: {error}",
                    socket.display()
                ),
                "this is where a session's plugin commands arrive; check the runtime directory",
            )
        })?;
        let _ = std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600));

        let warnings = match &bin {
            Some(bin) => install_shims(bin, &table_names(&table)).map_err(|error| {
                DispatchError::new(
                    format!(
                        "the command shims in {} could not be installed: {error}",
                        bin.display()
                    ),
                    "the session directory has to be writable",
                )
            })?,
            None => Vec::new(),
        };

        let state = Arc::new(Server {
            table,
            token: token.clone(),
            active: Arc::new(Mutex::new(None)),
            closed: Arc::new(AtomicBool::new(false)),
            emitter,
        });
        let listener = tokio::spawn(accept(listener, state.clone()));

        Ok(Self {
            socket,
            token,
            bin,
            session_id,
            active: state.active.clone(),
            closed: state.closed.clone(),
            warnings,
            listener,
        })
    }

    /// Where the shims connect.
    #[must_use]
    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// The secret a shim presents, and the only thing that makes a connection
    /// count as this session's.
    #[must_use]
    pub fn token(&self) -> &str {
        &self.token
    }

    /// The `PATH` entry holding one symlink per hosted command, when this
    /// dispatcher has one.
    #[must_use]
    pub fn bin(&self) -> Option<&Path> {
        self.bin.as_deref()
    }

    /// Commands that would have been found on `PATH` anyway. Startup prints
    /// these: a shim that replaces `git` for one session is worth saying out loud.
    #[must_use]
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }

    /// The environment the session's shell runs with, so a command is reachable
    /// by name and a shim knows where to connect.
    #[must_use]
    pub fn shell_env(&self) -> Vec<(String, String)> {
        let mut env = Vec::with_capacity(4);
        if let Some(bin) = &self.bin {
            let inherited = std::env::var_os("PATH");
            env.push(("PATH".to_owned(), path_with(bin, inherited.as_deref())));
        }
        env.extend([
            ("SERVO_SOCKET".to_owned(), self.socket.display().to_string()),
            ("SERVO_TOKEN".to_owned(), self.token.clone()),
        ]);
        if let Some(session_id) = &self.session_id {
            env.push(("SERVO_SESSION_ID".to_owned(), session_id.to_string()));
        }
        env
    }
}

/// Where a shell looks when the parent has no `PATH` of its own to pass on.
///
/// `bash` is started by name, so an empty path is not an empty list of commands: it
/// is a shell that cannot start at all.
const FALLBACK_PATH: &str = "/usr/bin:/bin";

/// `bin` ahead of the parent's `PATH`, for the session's shell.
///
/// The parent's `PATH` is read with `var_os`, not `var`: one directory whose name is
/// not UTF-8 must not cost the session every other one, and `sh`, `git`, and the
/// rest of what a `bash` call runs live in those. The shell gets a lossy copy,
/// which is the most an environment entry held as a `String` can carry.
///
/// A parent with no `PATH` at all — a daemon started by `launchd`, a service under
/// `systemd` — gets [`FALLBACK_PATH`] behind the shim directory instead of nothing.
/// Every command the session hosts is then reachable and every other one fails at
/// the same place it would have failed anyway.
fn path_with(bin: &Path, inherited: Option<&OsStr>) -> String {
    let inherited = inherited
        .filter(|path| !path.is_empty())
        .unwrap_or_else(|| OsStr::new(FALLBACK_PATH));
    let mut path = bin.as_os_str().to_os_string();
    path.push(":");
    path.push(inherited);
    path.to_string_lossy().into_owned()
}

impl Drop for Dispatcher {
    fn drop(&mut self) {
        // A connection that is already open is answered `busy` rather than left
        // waiting on a session that is going away.
        self.closed.store(true, Ordering::SeqCst);
        self.listener.abort();
        let _ = std::fs::remove_file(&self.socket);
    }
}

/// Everything a connection handler needs, shared by every connection.
struct Server {
    table: BTreeMap<String, (CommandSpec, Arc<dyn Command>)>,
    token: String,
    active: Arc<Mutex<Option<CallId>>>,
    closed: Arc<AtomicBool>,
    emitter: Emitter,
}

/// One frame the connection writes, in the order it was queued.
enum Frame {
    /// Output, and how many bytes of it there are before base64, which is what
    /// the room a command waits for is counted in.
    Output {
        params: OutputParams,
        bytes: usize,
    },
    Reply(Box<Response<InvokeResult>>),
}

/// How much of a command's output may be waiting for a shim that is not reading
/// it.
///
/// A command that outruns its reader waits, the way a process writing to a full
/// pipe waits. Without this the queue in front of the socket would grow with
/// whatever the command writes, and one command whose reader stopped would take
/// the session's memory with it.
pub(crate) const OUTPUT_BUFFER: usize = 4 * 1024 * 1024;

/// The output queued for one connection, and who is waiting for room in it.
#[derive(Debug, Default)]
struct Output {
    state: Mutex<OutputState>,
}

#[derive(Debug, Default)]
struct OutputState {
    queued: usize,
    /// The task blocked on room. One stream is written by one command, so the
    /// newest waker is the only one worth keeping.
    waker: Option<Waker>,
}

impl Output {
    fn new() -> Self {
        Self::default()
    }

    /// Take up to `wanted` bytes of room, or sleep until some is free.
    ///
    /// `None` means the waker in `cx` was kept and the caller should return
    /// `Pending`. Checking for room and keeping the waker happen under one lock,
    /// so a release cannot land between the two and leave the writer asleep.
    fn reserve(&self, wanted: usize, cx: &Context<'_>) -> Option<usize> {
        let mut state = self.lock();
        let room = OUTPUT_BUFFER.saturating_sub(state.queued);
        if room == 0 {
            state.waker = Some(cx.waker().clone());
            return None;
        }
        let taken = wanted.min(room);
        state.queued += taken;
        Some(taken)
    }

    /// Give room back once the frame it was taken for has been written.
    fn release(&self, bytes: usize) {
        let waker = {
            let mut state = self.lock();
            state.queued = state.queued.saturating_sub(bytes);
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, OutputState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A command's stream, as the socket sees it: every write becomes one
/// `command.output` notification, so output arrives while the command runs.
struct Channel {
    frames: mpsc::UnboundedSender<Frame>,
    output: Arc<Output>,
    stream: Stream,
}

impl AsyncWrite for Channel {
    fn poll_write(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if buf.is_empty() {
            return Poll::Ready(Ok(0));
        }
        let this = self.get_mut();
        let Some(taken) = this.output.reserve(buf.len(), cx) else {
            return Poll::Pending;
        };
        for chunk in buf[..taken].chunks(OUTPUT_CHUNK) {
            let frame = Frame::Output {
                params: OutputParams {
                    stream: this.stream,
                    data_b64: BASE64.encode(chunk),
                },
                bytes: chunk.len(),
            };
            if this.frames.send(frame).is_err() {
                // The shim stopped reading, so there is nowhere for output to go.
                this.output.release(taken);
                return Poll::Ready(Err(io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "the shim is no longer reading",
                )));
            }
        }
        Poll::Ready(Ok(taken))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        // The writer task owns the socket and flushes when the frames run out.
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

async fn accept(listener: UnixListener, server: Arc<Server>) {
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            return;
        };
        let server = server.clone();
        tokio::spawn(async move {
            // A connection's failure is the shim's: it is already gone, or it went
            // away. Nothing about it may stop the session.
            let _ = serve(stream, server).await;
        });
    }
}

/// One connection: read the request, run the command, answer.
async fn serve(stream: UnixStream, server: Arc<Server>) -> io::Result<()> {
    let (read, write) = stream.into_split();
    let (frames, queued) = mpsc::unbounded_channel();
    let output = Arc::new(Output::new());
    let writer = tokio::spawn(write_frames(queued, write, Arc::clone(&output)));

    let mut reader = BufReader::new(read.take(REQUEST_LIMIT as u64));
    let mut line = String::new();
    let read = reader.read_line(&mut line).await;

    // Every path closes the frame stream and waits for the writer, so the shim
    // sees a whole answer and not a truncated one.
    let result = match read {
        // A connection that says nothing costs nothing.
        Ok(0) => Ok(()),
        Err(error) => Err(error),
        Ok(_) => match parse(&line) {
            Parsed::Request(id, request) => {
                server.invoke(id, &request.params, &frames, &output).await
            }
            Parsed::Malformed(id, reason) => {
                reply(&frames, refuse(id, Refusal::Malformed, reason));
                Ok(())
            }
            // Nothing to answer, so nothing to send: the shim is not following
            // the protocol and will report its own failure.
            Parsed::Unreadable => Ok(()),
        },
    };

    drop(frames);
    let _ = writer.await;
    result
}

impl Server {
    async fn invoke(
        &self,
        id: u64,
        params: &InvokeParams,
        frames: &mpsc::UnboundedSender<Frame>,
        output: &Arc<Output>,
    ) -> io::Result<()> {
        if self.closed.load(Ordering::SeqCst) {
            reply(frames, refuse(id, Refusal::Busy, "the session is closing"));
            return Ok(());
        }
        let matches: bool = self.token.as_bytes().ct_eq(params.token.as_bytes()).into();
        if !matches {
            reply(
                frames,
                refuse(
                    id,
                    Refusal::Unauthorized,
                    "the session token does not match",
                ),
            );
            return Ok(());
        }
        let Some((spec, command)) = self.table.get(&params.name) else {
            reply(
                frames,
                refuse(
                    id,
                    Refusal::UnknownCommand,
                    format!("`{}` is not a command this session hosts", params.name),
                ),
            );
            return Ok(());
        };
        let spec = spec.clone();
        let command = Arc::clone(command);

        let stdin = match decode_stdin(params) {
            Ok(stdin) => stdin,
            Err(refusal) => {
                reply(frames, refuse(id, refusal.0, refusal.1));
                return Ok(());
            }
        };

        let invocation_id = id::new_invocation_id();
        let call_id = self
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        self.emitter.commit(EventPayload::CommandInvoked {
            call_id,
            invocation_id: invocation_id.clone(),
            name: params.name.clone(),
            argv: params.argv.clone(),
        });

        let started = Instant::now();
        let exit_code = if wants_help(&params.argv) {
            emit(frames, Stream::Stdout, help_text(&spec.help));
            0
        } else {
            let invocation = invocation_for(params, stdin);
            let io = CommandIo::new(
                Channel {
                    frames: frames.clone(),
                    output: Arc::clone(output),
                    stream: Stream::Stdout,
                },
                Channel {
                    frames: frames.clone(),
                    output: Arc::clone(output),
                    stream: Stream::Stderr,
                },
            );
            // The future is spawned rather than awaited so a plugin that panics
            // fails its own invocation instead of the connection or the session.
            let ran = tokio::spawn(async move { command.invoke(invocation, io).await }).await;
            match ran {
                Ok(Ok(code)) => code,
                Ok(Err(error)) => {
                    self.finish(&invocation_id, 1, started);
                    reply(frames, refuse(id, Refusal::Failed, error.to_string()));
                    return Ok(());
                }
                Err(join) => {
                    let message = if join.is_cancelled() {
                        "the invocation was cancelled"
                    } else {
                        "the command panicked"
                    };
                    self.finish(&invocation_id, 1, started);
                    reply(frames, refuse(id, Refusal::Failed, message));
                    return Ok(());
                }
            }
        };
        self.finish(&invocation_id, exit_code, started);
        reply(
            frames,
            Frame::Reply(Box::new(Response {
                jsonrpc: VERSION.to_owned(),
                id,
                result: Some(InvokeResult { exit_code }),
                error: None,
            })),
        );
        Ok(())
    }

    fn finish(&self, invocation_id: &InvocationId, exit_code: i32, started: Instant) {
        self.emitter.commit(EventPayload::CommandFinished {
            invocation_id: invocation_id.clone(),
            exit_code,
            duration_ms: started.elapsed().as_millis() as u64,
        });
    }
}

/// The frame stream's only writer, so notification order is the order the
/// command wrote them in and the reply is last.
async fn write_frames(
    mut queued: mpsc::UnboundedReceiver<Frame>,
    mut out: tokio::net::unix::OwnedWriteHalf,
    output: Arc<Output>,
) {
    while let Some(frame) = queued.recv().await {
        let (line, bytes) = match frame {
            Frame::Output { params, bytes } => {
                let line = serde_json::to_string(&Notification {
                    jsonrpc: VERSION.to_owned(),
                    method: METHOD_OUTPUT.to_owned(),
                    params,
                });
                (line, Some(bytes))
            }
            Frame::Reply(response) => (serde_json::to_string(&response), None),
        };
        // The command is waiting for this room, whether the frame was written or
        // not, so it is given back either way.
        if let Some(bytes) = bytes {
            output.release(bytes);
        }
        let Ok(mut line) = line else {
            continue;
        };
        line.push('\n');
        if out.write_all(line.as_bytes()).await.is_err() {
            // The shim is gone; frames after this one have nowhere to go either.
            return;
        }
    }
    let _ = out.flush().await;
}

fn reply(frames: &mpsc::UnboundedSender<Frame>, frame: Frame) {
    let _ = frames.send(frame);
}

fn refuse(id: u64, refusal: Refusal, message: impl Into<String>) -> Frame {
    Frame::Reply(Box::new(Response {
        jsonrpc: VERSION.to_owned(),
        id,
        result: None,
        error: Some(RpcError::new(refusal, message)),
    }))
}

fn emit(frames: &mpsc::UnboundedSender<Frame>, stream: Stream, bytes: Vec<u8>) {
    // Help is written before the command runs, so it takes no room: the command
    // it is for has not been given the other end of the stream yet.
    let frame = Frame::Output {
        params: OutputParams {
            stream,
            data_b64: BASE64.encode(bytes),
        },
        bytes: 0,
    };
    reply(frames, frame);
}

/// What one connection's line turned out to be.
enum Parsed {
    Request(u64, Request<InvokeParams>),
    /// The id could be read but the rest of the request could not, so the shim
    /// gets a refusal rather than silence.
    Malformed(u64, String),
    Unreadable,
}

/// Read the line, taking the id out first.
///
/// A refusal for a malformed request still has to reach the shim that asked, and
/// `serde_json::from_str` reports only that the whole body failed. The id is the
/// one field worth keeping when nothing else parses.
fn parse(line: &str) -> Parsed {
    let Ok(raw) = serde_json::from_str::<serde_json::Value>(line) else {
        return Parsed::Unreadable;
    };
    let Some(id) = raw.get("id").and_then(serde_json::Value::as_u64) else {
        return Parsed::Unreadable;
    };
    let Ok(request) = serde_json::from_value::<Request<InvokeParams>>(raw) else {
        return Parsed::Malformed(
            id,
            "the request is not a well-formed command.invoke".to_owned(),
        );
    };
    if request.method != METHOD_INVOKE {
        return Parsed::Malformed(
            id,
            format!("`{}` is not the method this socket answers", request.method),
        );
    }
    Parsed::Request(id, request)
}

fn help_text(help: &str) -> Vec<u8> {
    let mut text = help.to_owned();
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text.into_bytes()
}

/// Whether the invocation asked the host to print the spec's help.
///
/// The host answers this rather than the plugin, so `--help` costs the plugin
/// nothing and cannot disagree with the summary the prompt already showed.
fn wants_help(argv: &[String]) -> bool {
    matches!(argv, [flag] if flag == "--help" || flag == "-h")
}

fn decode_stdin(params: &InvokeParams) -> Result<Option<Vec<u8>>, (Refusal, String)> {
    let Some(encoded) = &params.stdin_b64 else {
        return Ok(None);
    };
    let bytes = BASE64
        .decode(encoded)
        .map_err(|_| (Refusal::Malformed, "stdin was not base64".to_owned()))?;
    if bytes.len() > STDIN_LIMIT {
        return Err((
            Refusal::Failed,
            format!("stdin is over the {} byte limit", STDIN_LIMIT),
        ));
    }
    Ok(Some(bytes))
}

fn invocation_for(params: &InvokeParams, stdin: Option<Vec<u8>>) -> Invocation {
    let cwd = if params.cwd.is_empty() {
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    } else {
        PathBuf::from(&params.cwd)
    };
    let mut invocation = Invocation::new(params.argv.clone(), cwd).with_env(params.env.clone());
    if let Some(stdin) = stdin {
        invocation = invocation.with_stdin(stdin);
    }
    invocation
}

fn command_table(
    commands: &[RegisteredCommand],
) -> BTreeMap<String, (CommandSpec, Arc<dyn Command>)> {
    let mut table = BTreeMap::new();
    for registered in commands {
        let spec = registered.spec();
        // Names are validated when the registry is frozen, so a duplicate cannot
        // reach here; keeping the first would still be deterministic if it did.
        table
            .entry(spec.name.clone())
            .or_insert_with(|| (spec, registered.command()));
    }
    table
}

fn table_names(table: &BTreeMap<String, (CommandSpec, Arc<dyn Command>)>) -> Vec<String> {
    table.keys().cloned().collect()
}

/// A 256-bit token as hex, from the operating system's generator.
fn mint_token() -> Result<String, DispatchError> {
    let mut bytes = [0u8; TOKEN_BYTES];
    getrandom::fill(&mut bytes).map_err(|error| {
        DispatchError::new(
            format!("a session token could not be generated: {error}"),
            "the operating system's random generator is unavailable",
        )
    })?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Where the socket goes: a per-user directory under the runtime directory, or
/// under `/tmp` when the runtime directory's path is too long for a socket.
fn socket_path() -> PathBuf {
    let name = format!("{}.sock", id::new_id_string());
    let primary = socket_dir().join(&name);
    if primary.as_os_str().len() <= SUN_PATH_MAX {
        return primary;
    }
    // `sun_path` is 104 bytes and every socket path here ends in a 26-character
    // id, so a long `$TMPDIR` (macOS's is) has to be shortened rather than
    // guessed at.
    Path::new("/tmp")
        .join(format!("servo-{}", uid()))
        .join(name)
}

fn socket_dir() -> PathBuf {
    let root = ["XDG_RUNTIME_DIR", "TMPDIR"]
        .iter()
        .filter_map(std::env::var_os)
        .find(|value| !value.is_empty())
        .map_or_else(|| PathBuf::from("/tmp"), PathBuf::from);
    root.join(format!("servo-{}", uid()))
}

fn uid() -> u32 {
    nix::unistd::Uid::current().as_raw()
}

/// One symlink per command, named after it and pointing at this executable.
///
/// Returns the commands whose name a binary on `PATH` already answers to: a shim
/// using one of those shadows that binary inside the session.
fn install_shims(bin: &Path, names: &[String]) -> io::Result<Vec<String>> {
    crate::store::create_dir_private(bin)?;
    let exe = std::env::current_exe()?;

    let wanted: BTreeSet<&str> = names.iter().map(String::as_str).collect();
    // A command this build no longer has would otherwise keep its symlink and
    // answer with a name nothing hosts.
    for entry in std::fs::read_dir(bin)?.flatten() {
        let stale = entry
            .file_name()
            .to_str()
            .is_none_or(|name| !wanted.contains(name));
        if stale && entry.file_type().is_ok_and(|kind| kind.is_symlink()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }

    let mut warnings = Vec::new();
    for name in names {
        let link = bin.join(name);
        let current = std::fs::read_link(&link).ok();
        if current.as_deref() != Some(exe.as_path()) {
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink(&exe, &link)?;
        }
        if let Some(found) = find_on_path(name) {
            warnings.push(format!(
                "the `{name}` command shadows `{}` inside sessions",
                found.display()
            ));
        }
    }
    Ok(warnings)
}

/// The first executable of that name on this process's `PATH`, if any.
fn find_on_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| {
            candidate.is_file()
                && nix::unistd::access(candidate, nix::unistd::AccessFlags::X_OK).is_ok()
        })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use servo_plugin_api::{Invocation, Registry, Result};
    use servo_protocol::SessionId;
    use tokio::io::AsyncReadExt as _;

    use super::*;
    use crate::events::DiscardEvents;

    struct Echo;

    #[async_trait::async_trait]
    impl Command for Echo {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("echo", "say what it is given", "echo [text]...")
        }

        async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
            use tokio::io::AsyncWriteExt as _;
            let mut line = invocation.argv.join(" ");
            if let Some(stdin) = &invocation.stdin {
                line.push(' ');
                line.push_str(&String::from_utf8_lossy(stdin));
            }
            io.stdout().write_all(line.as_bytes()).await.unwrap();
            io.stderr().write_all(b"done").await.unwrap();
            Ok(0)
        }
    }

    struct Boom;

    #[async_trait::async_trait]
    impl Command for Boom {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("boom", "always fails", "boom")
        }

        async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> Result<i32> {
            Err(servo_plugin_api::Error::Other("it broke".to_owned()))
        }
    }

    struct Panics;

    #[async_trait::async_trait]
    impl Command for Panics {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("panics", "panics", "panics")
        }

        async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> Result<i32> {
            panic!("a plugin bug is not the session's problem");
        }
    }

    fn registered(commands: Vec<Arc<dyn Command>>) -> Vec<RegisteredCommand> {
        let mut registry = Registry::new("test-plugin");
        for command in commands {
            registry.command(command);
        }
        registry.into_contributions().commands().to_vec()
    }

    fn dispatcher(commands: Vec<Arc<dyn Command>>) -> (tempfile::TempDir, Dispatcher) {
        let home = tempfile::tempdir().expect("temp dir");
        let bin = home.path().join("bin");
        let dispatcher = Dispatcher::start(
            Some(SessionId::from("01J0000000000000000000000A")),
            Some(bin),
            &registered(commands),
            Emitter::new(Arc::new(DiscardEvents)),
        )
        .expect("a dispatcher starts");
        (home, dispatcher)
    }

    /// `servo run --cmd` serves the socket without installing shims, so a session
    /// with no scripts on `PATH` still takes the call.
    #[tokio::test]
    async fn a_dispatcher_without_a_bin_dir_still_serves_the_socket() {
        let dir = tempfile::tempdir().expect("temp dir");
        let dispatcher = Dispatcher::start(
            None,
            None,
            &registered(vec![Arc::new(Echo)]),
            Emitter::new(Arc::new(DiscardEvents)),
        )
        .expect("a dispatcher starts");
        assert!(dispatcher.bin().is_none());
        assert!(
            !dispatcher.shell_env().iter().any(|(key, _)| key == "PATH"),
            "nothing is prepended when there is nowhere to put shims"
        );
        let frames = call(&dispatcher, "echo", &["hi"], dispatcher.token()).await;
        assert_eq!(exit_of(&frames), 0);
        assert_eq!(
            outputs(&frames),
            vec![
                ("stdout".to_owned(), "hi".to_owned()),
                ("stderr".to_owned(), "done".to_owned()),
            ]
        );
        assert!(dir.path().exists());
    }

    /// A shim, as the CLI's client speaks to the socket. Returns the frames the
    /// connection answered with.
    async fn call(
        dispatcher: &Dispatcher,
        name: &str,
        argv: &[&str],
        token: &str,
    ) -> Vec<serde_json::Value> {
        call_with(dispatcher, name, argv, token, None).await
    }

    async fn call_with(
        dispatcher: &Dispatcher,
        name: &str,
        argv: &[&str],
        token: &str,
        stdin: Option<&[u8]>,
    ) -> Vec<serde_json::Value> {
        let stream = UnixStream::connect(dispatcher.socket())
            .await
            .expect("the socket is listening");
        let mut params = InvokeParams::new(token, name);
        params.argv = argv.iter().map(|arg| (*arg).to_owned()).collect();
        params.cwd = "/tmp".to_owned();
        params.stdin_b64 = stdin.map(|bytes| BASE64.encode(bytes));
        let request = Request {
            jsonrpc: VERSION.to_owned(),
            id: 7,
            method: METHOD_INVOKE.to_owned(),
            params,
        };
        let mut line = serde_json::to_string(&request).unwrap();
        line.push('\n');
        let (mut read, mut write) = stream.into_split();
        write.write_all(line.as_bytes()).await.unwrap();
        let mut text = String::new();
        read.read_to_string(&mut text).await.unwrap();
        text.lines()
            .map(|line| serde_json::from_str(line).expect("every line is a frame"))
            .collect()
    }

    fn outputs(frames: &[serde_json::Value]) -> Vec<(String, String)> {
        frames
            .iter()
            .filter(|frame| frame["method"] == METHOD_OUTPUT)
            .map(|frame| {
                let stream = frame["params"]["stream"].as_str().unwrap().to_owned();
                let data = frame["params"]["data_b64"].as_str().unwrap();
                let bytes = BASE64.decode(data).unwrap();
                (stream, String::from_utf8(bytes).unwrap())
            })
            .collect()
    }

    fn exit_of(frames: &[serde_json::Value]) -> i32 {
        frames
            .last()
            .and_then(|frame| frame["result"]["exit_code"].as_i64())
            .map_or_else(
                || panic!("no result: {frames:?}"),
                |code| i32::try_from(code).unwrap(),
            )
    }

    #[tokio::test]
    async fn an_invocation_gets_the_exit_code_and_both_streams() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
        let token = dispatcher.token().to_owned();
        let frames = call(&dispatcher, "echo", &["hi"], &token).await;
        assert_eq!(
            outputs(&frames),
            vec![
                ("stdout".to_owned(), "hi".to_owned()),
                ("stderr".to_owned(), "done".to_owned()),
            ]
        );
        assert_eq!(exit_of(&frames), 0);
    }

    #[tokio::test]
    async fn stdin_reaches_the_command() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
        let token = dispatcher.token().to_owned();
        let frames = call_with(&dispatcher, "echo", &["a"], &token, Some(b"piped")).await;
        assert_eq!(outputs(&frames)[0].1, "a piped");
    }

    /// The host answers `--help` from the spec, so the plugin never runs.
    #[tokio::test]
    async fn help_comes_from_the_spec_and_exits_zero() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
        let token = dispatcher.token().to_owned();
        let frames = call(&dispatcher, "echo", &["--help"], &token).await;
        assert_eq!(
            outputs(&frames),
            vec![("stdout".to_owned(), "echo [text]...\n".to_owned())]
        );
        assert_eq!(exit_of(&frames), 0);
        let frames = call(&dispatcher, "echo", &["-h"], &token).await;
        assert_eq!(exit_of(&frames), 0);
    }

    #[tokio::test]
    async fn a_wrong_token_is_refused_with_126() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
        let frames = call(&dispatcher, "echo", &["hi"], "not-the-token").await;
        assert_eq!(frames[0]["error"]["code"], -32001);
        assert_eq!(frames.len(), 1, "no output for a refused request");
    }

    #[tokio::test]
    async fn an_unknown_command_is_refused_with_127() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
        let token = dispatcher.token().to_owned();
        let frames = call(&dispatcher, "nope", &[], &token).await;
        assert_eq!(frames[0]["error"]["code"], -32002);
    }

    #[tokio::test]
    async fn a_plugin_error_is_refused_with_its_message() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Boom)]);
        let token = dispatcher.token().to_owned();
        let frames = call(&dispatcher, "boom", &[], &token).await;
        assert_eq!(frames[0]["error"]["code"], -32003);
        assert_eq!(frames[0]["error"]["message"], "it broke");
    }

    /// A plugin that panics fails its own invocation: the session keeps its
    /// socket and answers the next shim.
    #[tokio::test]
    async fn a_panicking_command_does_not_take_the_socket_with_it() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Panics), Arc::new(Echo)]);
        let token = dispatcher.token().to_owned();
        let frames = call(&dispatcher, "panics", &[], &token).await;
        assert_eq!(frames[0]["error"]["code"], -32003);
        assert_eq!(frames[0]["error"]["message"], "the command panicked");
        let frames = call(&dispatcher, "echo", &["still here"], &token).await;
        assert_eq!(exit_of(&frames), 0);
    }

    /// Anything the shim could get wrong comes back as one refusal naming its id,
    /// so the client reports a protocol problem instead of hanging on a read.
    #[tokio::test]
    async fn a_request_that_is_not_an_invocation_is_refused_as_malformed() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
        let stream = UnixStream::connect(dispatcher.socket()).await.unwrap();
        let (mut read, mut write) = stream.into_split();
        let mut line = serde_json::json!({
            "jsonrpc": VERSION,
            "id": 4,
            "method": "command.list",
            "params": {},
        })
        .to_string();
        line.push('\n');
        write.write_all(line.as_bytes()).await.unwrap();
        let mut text = String::new();
        read.read_to_string(&mut text).await.unwrap();
        let answer: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(answer["id"], 4);
        assert_eq!(answer["error"]["code"], -32600);
    }

    /// A connection that sends nothing gets nothing, and does not wedge the
    /// listener.
    #[tokio::test]
    async fn an_empty_connection_is_closed_without_a_frame() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
        let stream = UnixStream::connect(dispatcher.socket()).await.unwrap();
        let (mut read, write) = stream.into_split();
        drop(write);
        let mut text = String::new();
        read.read_to_string(&mut text).await.unwrap();
        assert!(text.is_empty(), "{text}");
    }

    #[tokio::test]
    async fn the_socket_is_owner_only_and_named_for_the_session() {
        let (home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
        let mode = std::fs::metadata(dispatcher.socket())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
        assert!(dispatcher.socket().to_str().unwrap().ends_with(".sock"));
        let bin_mode = std::fs::metadata(dispatcher.bin().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(bin_mode, 0o700);
        assert!(home.path().exists());
    }

    #[tokio::test]
    async fn every_command_gets_a_shim_that_points_at_servo() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo), Arc::new(Boom)]);
        let exe = std::env::current_exe().unwrap();
        for name in ["echo", "boom"] {
            let link = dispatcher.bin().unwrap().join(name);
            assert_eq!(std::fs::read_link(&link).unwrap(), exe, "{name}");
        }
        let env = dispatcher.shell_env();
        let path = env
            .iter()
            .find(|(key, _)| key == "PATH")
            .map(|(_, value)| value.clone())
            .unwrap();
        assert!(path.starts_with(&dispatcher.bin().unwrap().display().to_string()));
        assert!(env.iter().any(|(key, _)| key == "SERVO_SOCKET"));
        assert!(env.iter().any(|(key, _)| key == "SERVO_TOKEN"));
        assert!(env.iter().any(|(key, _)| key == "SERVO_SESSION_ID"));
    }

    /// One directory in the parent's `PATH` whose name is not UTF-8 must not cost the
    /// session the directories around it: `sh` and `git` live in those.
    #[test]
    fn a_path_with_a_non_utf8_entry_keeps_the_others() {
        use std::os::unix::ffi::OsStrExt as _;

        let inherited = OsStr::from_bytes(b"/usr/bin:/n\xfft/bin:/bin");
        let path = path_with(Path::new("/run/bin"), Some(inherited));
        assert!(path.starts_with("/run/bin:/usr/bin:"), "{path}");
        assert!(path.ends_with(":/bin"), "{path}");
    }

    /// A parent with no `PATH` still has interpreters on this machine, and the
    /// session's shell starts `bash` by name. A path of only the shim directory
    /// would make every `bash` call fail at the exec.
    #[test]
    fn a_session_without_a_parent_path_still_finds_its_interpreter() {
        assert_eq!(
            path_with(Path::new("/run/bin"), None),
            "/run/bin:/usr/bin:/bin"
        );
        assert_eq!(
            path_with(Path::new("/run/bin"), Some(OsStr::new(""))),
            "/run/bin:/usr/bin:/bin"
        );
    }

    /// A session that ends takes its socket with it, so a stale `SERVO_SOCKET`
    /// names a path that is not there rather than a socket someone else owns.
    #[tokio::test]
    async fn dropping_the_dispatcher_unlinks_the_socket() {
        let socket = {
            let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
            let socket = dispatcher.socket().to_path_buf();
            assert!(socket.exists());
            socket
        };
        assert!(!socket.exists(), "{}", socket.display());
    }

    /// The counter the dispatcher's own tests share: a plugin that records how
    /// many times it ran, so a spec change cannot quietly run it twice.
    static RUNS: AtomicUsize = AtomicUsize::new(0);

    struct Counts;

    #[async_trait::async_trait]
    impl Command for Counts {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("counts", "counts runs", "counts")
        }

        async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> Result<i32> {
            RUNS.fetch_add(1, Ordering::SeqCst);
            Ok(0)
        }
    }

    /// A command that writes faster than its shim reads waits for room instead of
    /// queuing without bound: one command whose reader stopped must not take the
    /// session's memory with it.
    #[tokio::test]
    async fn a_command_waits_for_room_when_its_output_is_not_read() {
        let (ours, theirs) = UnixStream::pair().expect("a socket pair");
        let (_read, write) = ours.into_split();
        let (frames, queued) = mpsc::unbounded_channel();
        let output = Arc::new(Output::new());
        let writer = tokio::spawn(write_frames(queued, write, Arc::clone(&output)));
        let channel = Channel {
            frames,
            output: Arc::clone(&output),
            stream: Stream::Stdout,
        };
        let bytes = vec![b'x'; OUTPUT_BUFFER * 2];
        let expected = bytes.len();
        let write = tokio::spawn(async move {
            let mut channel = channel;
            channel.write_all(&bytes).await.map(|()| expected)
        });

        // Nothing is reading `theirs`, so the queue fills and stops there.
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while output.lock().queued < OUTPUT_BUFFER {
            assert!(Instant::now() < deadline, "the queue never filled");
            tokio::task::yield_now().await;
        }
        assert!(
            !write.is_finished(),
            "a command with more to write waits for room"
        );

        let read = tokio::spawn(async move {
            let mut theirs = theirs;
            let mut buf = vec![0u8; 64 * 1024];
            let mut total = 0;
            loop {
                match theirs.read(&mut buf).await {
                    Ok(0) | Err(_) => break,
                    Ok(bytes) => total += bytes,
                }
            }
            total
        });
        let written = write.await.expect("the write finishes");
        assert_eq!(written.expect("every byte is written"), expected);
        writer.await.expect("the writer finishes");
        // Base64 and the frame around it make the wire longer than the output.
        assert!(read.await.expect("the reader finishes") >= OUTPUT_BUFFER * 2);
    }

    #[tokio::test]
    async fn help_does_not_run_the_command() {
        RUNS.store(0, Ordering::SeqCst);
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Counts)]);
        let token = dispatcher.token().to_owned();
        let _ = call(&dispatcher, "counts", &["--help"], &token).await;
        assert_eq!(RUNS.load(Ordering::SeqCst), 0);
        let _ = call(&dispatcher, "counts", &[], &token).await;
        assert_eq!(RUNS.load(Ordering::SeqCst), 1);
    }
}
