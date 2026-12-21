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
use std::future::Future;
use std::io;
use std::os::unix::fs::PermissionsExt as _;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use servo_agent_sdk::{
    CallId, Error, EventPayload, InvocationId, InvokeParams, InvokeResult, METHOD_INVOKE,
    METHOD_OUTPUT, Notification, OUTPUT_CHUNK, OutputParams, QuestionHost, QuestionId,
    QuestionOutcome, QuestionReply, QuestionRequest, REQUEST_LIMIT, Refusal, Request, Response,
    Result as SdkResult, RpcError, STDIN_LIMIT, SessionId, Stream, VERSION,
};
use servo_agent_sdk::{
    Command, CommandIo, CommandSpec, Invocation, RegisteredCommand, SessionHandle,
};
use subtle::ConstantTimeEq as _;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use crate::events::Emitter;
use crate::external_command::granted;
use crate::id;
use crate::session::{Ids, OwnerRequests};
use crate::shell::{BASH_ENV, CallClocks};

/// The token's length in bytes. 256 bits is not a password: it is a value nothing
/// else can guess, and the socket's permissions are the other half of the gate.
const TOKEN_BYTES: usize = 32;

/// How many connections the dispatcher serves at once. A shim connects, sends
/// its one request, and leaves; a client that opens connections without using
/// them must not be able to exhaust the session's tasks or memory.
const MAX_CONNECTIONS: usize = 64;

/// How long a connection may take to send its request line. The shim has the
/// whole request in memory before it connects, so a line that has not arrived by
/// now is a client that is not following the protocol.
const FIRST_LINE_TIMEOUT: Duration = Duration::from_secs(5);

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

/// The `bash` call that is running, while it runs, and the token that interrupts
/// it.
///
/// A plugin invocation that arrives during one is recorded against it, which is
/// what lets a log reader tie a command's output to the tool call that caused it.
///
/// The scope owns the guard: whether the call ends at an exit code, an error or a
/// cancellation, dropping it is what says no call is running.
pub(crate) struct CallScope {
    active: Arc<Mutex<Option<ActiveCall>>>,
}

/// One model or person shell call that plugin invocations can arrive during.
#[derive(Clone)]
struct ActiveCall {
    call_id: CallId,
    cancel: CancellationToken,
    /// Only a live model bash call on an owner-capable surface may ask questions.
    questions: bool,
    live: Arc<AtomicBool>,
}

impl CallScope {
    /// A person's own shell call, which cannot ask the owner questions.
    pub(crate) fn new(
        dispatcher: Arc<Dispatcher>,
        call_id: &CallId,
        cancel: &CancellationToken,
    ) -> Self {
        Self::start(dispatcher, call_id, cancel, false)
    }

    /// A model bash call, which can ask questions when an owner is attached.
    pub(crate) fn for_model(
        dispatcher: Arc<Dispatcher>,
        call_id: &CallId,
        cancel: &CancellationToken,
    ) -> Self {
        Self::start(dispatcher, call_id, cancel, true)
    }

    fn start(
        dispatcher: Arc<Dispatcher>,
        call_id: &CallId,
        cancel: &CancellationToken,
        questions: bool,
    ) -> Self {
        let active = Arc::clone(&dispatcher.active);
        *active.lock().unwrap_or_else(PoisonError::into_inner) = Some(ActiveCall {
            call_id: call_id.clone(),
            cancel: cancel.clone(),
            questions,
            live: Arc::new(AtomicBool::new(true)),
        });
        Self { active }
    }
}

impl Drop for CallScope {
    fn drop(&mut self) {
        if let Some(call) = self
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            call.live.store(false, Ordering::SeqCst);
        }
    }
}

impl fmt::Debug for CallScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        f.debug_struct("CallScope")
            .field("call_id", &active.as_ref().map(|call| &call.call_id))
            .finish()
    }
}

/// Each hosted command's spec and implementation, by name.
type CommandTable = BTreeMap<String, (CommandSpec, Arc<dyn Command>)>;

/// Where a dispatcher listens, and which runtime reads the socket.
struct Place {
    socket: PathBuf,
    /// The runtime a session owns, when the caller knows it: see
    /// [`Dispatcher::start_on`].
    spawn: Option<tokio::runtime::Handle>,
}

struct Launch<'a> {
    session_id: Option<SessionId>,
    bin: Option<PathBuf>,
    commands: &'a [RegisteredCommand],
    emitter: Emitter,
    session: Option<Arc<dyn SessionHandle>>,
    defer: bool,
}

/// The session's hosted commands, reachable one invocation at a time.
pub struct Dispatcher {
    socket: PathBuf,
    token: String,
    bin: Option<PathBuf>,
    session_id: Option<SessionId>,
    active: Arc<Mutex<Option<ActiveCall>>>,
    closed: Arc<AtomicBool>,
    /// Owner question handling for model calls, installed when the surface can
    /// ask a person and the session has started.
    questions: Arc<Mutex<Option<QuestionWiring>>>,
    warnings: Mutex<Vec<String>>,
    /// The commands this session hosts, as the shims name them.
    commands: Mutex<Vec<String>>,
    /// The live command table, replaceable on reload.
    table: Arc<Mutex<CommandTable>>,
    /// Serializes invocation admission with a table replacement.
    gate: Arc<Mutex<()>>,
    /// Set between preparing and applying/aborting a replacement table, so no
    /// invocation can start inside that commit window.
    reloading: Arc<AtomicBool>,
    listener: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// A prepared dispatcher holds its bound listener and server here until the
    /// reload commits and [`Dispatcher::activate`] starts accepting.
    pending: Mutex<Option<(UnixListener, Arc<Server>)>>,
    /// The runtime the deferred listener is spawned on.
    spawn: Option<tokio::runtime::Handle>,
    /// The invocations a shutdown still has to stop.
    running: Arc<Running>,
    /// The connection tasks this dispatcher started, so closing it leaves no
    /// shim waiting on a socket that is going away.
    connections: Arc<Connections>,
    /// The session's redaction boundary, shared with its serving state.
    redaction: Arc<Mutex<Option<crate::plugins::RedactionBoundary>>>,
}

/// What the serving state needs to turn a plugin's question into an owner
/// request and a pair of question events.
#[derive(Clone)]
pub(crate) struct QuestionWiring {
    owner: Arc<OwnerRequests>,
    clocks: Arc<CallClocks>,
    ids: Ids,
}

impl fmt::Debug for QuestionWiring {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("QuestionWiring").finish_non_exhaustive()
    }
}

/// A replacement command table whose shims are installed but which is not live yet.
pub struct PreparedCommands {
    table: CommandTable,
    names: Vec<String>,
    warnings: Vec<String>,
    old: Vec<String>,
    bin: Option<PathBuf>,
    reloading: Arc<AtomicBool>,
    pending: bool,
}

impl Drop for PreparedCommands {
    fn drop(&mut self) {
        if self.pending {
            self.pending = false;
            self.reloading.store(false, Ordering::SeqCst);
            if let Some(bin) = &self.bin {
                let _ = install_shims(bin, &self.old);
            }
        }
    }
}

impl fmt::Debug for PreparedCommands {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedCommands")
            .field("names", &self.names)
            .field("warnings", &self.warnings)
            .field("old", &self.old)
            .finish_non_exhaustive()
    }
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
        session: Option<Arc<dyn SessionHandle>>,
    ) -> Result<Self, DispatchError> {
        Self::start_at(socket_path(), session_id, bin, commands, emitter, session)
    }

    /// [`Dispatcher::start`] for a session built in the course of a command.
    ///
    /// Accepting is a task of the session's, not of whoever started it: a child
    /// is built inside a plugin's invocation, on a runtime whose workers that
    /// invocation holds. Left there, an accepting task is queued behind exactly
    /// the commands it exists to read from.
    pub fn start_on(
        spawn: Option<tokio::runtime::Handle>,
        session_id: Option<SessionId>,
        bin: Option<PathBuf>,
        commands: &[RegisteredCommand],
        emitter: Emitter,
        session: Option<Arc<dyn SessionHandle>>,
    ) -> Result<Self, DispatchError> {
        Self::start_where(
            Place {
                socket: socket_path(),
                spawn,
            },
            session_id,
            bin,
            commands,
            emitter,
            session,
        )
    }

    /// Attach the session's owner question registry to model calls that ask
    /// questions through a plugin command.
    pub(crate) fn install_questions(
        &self,
        owner: Arc<OwnerRequests>,
        clocks: Arc<CallClocks>,
        ids: Ids,
    ) {
        *self
            .questions
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(QuestionWiring { owner, clocks, ids });
    }

    /// Redact the session's command invocations before they are recorded.
    pub fn set_redaction(&self, redaction: crate::plugins::RedactionBoundary) {
        *self
            .redaction
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(redaction);
    }

    /// [`Dispatcher::start`], with the socket's path chosen by the caller.
    ///
    /// A test passes a path it can look at, so what a failed start leaves behind
    /// is observable without reading the shared runtime directory.
    pub(crate) fn start_at(
        socket: PathBuf,
        session_id: Option<SessionId>,
        bin: Option<PathBuf>,
        commands: &[RegisteredCommand],
        emitter: Emitter,
        session: Option<Arc<dyn SessionHandle>>,
    ) -> Result<Self, DispatchError> {
        Self::start_where(
            Place {
                socket,
                spawn: None,
            },
            session_id,
            bin,
            commands,
            emitter,
            session,
        )
    }

    fn start_where(
        place: Place,
        session_id: Option<SessionId>,
        bin: Option<PathBuf>,
        commands: &[RegisteredCommand],
        emitter: Emitter,
        session: Option<Arc<dyn SessionHandle>>,
    ) -> Result<Self, DispatchError> {
        Self::build_where(
            place,
            Launch {
                session_id,
                bin,
                commands,
                emitter,
                session,
                defer: false,
            },
        )
    }

    /// Prepare a dispatcher without accepting connections yet.
    ///
    /// Used by a reload that creates a session's first dispatcher: the socket and
    /// shims are prepared before `session.reloaded` is committed, and a failed
    /// commit drops this value, removing both. [`activate`](Self::activate) starts
    /// accepting only after the reload has succeeded.
    pub fn prepare(
        session_id: Option<SessionId>,
        bin: Option<PathBuf>,
        commands: &[RegisteredCommand],
        emitter: Emitter,
        session: Option<Arc<dyn SessionHandle>>,
    ) -> Result<Self, DispatchError> {
        Self::build_where(
            Place {
                socket: socket_path(),
                spawn: None,
            },
            Launch {
                session_id,
                bin,
                commands,
                emitter,
                session,
                defer: true,
            },
        )
    }

    /// Start accepting on a dispatcher built by [`prepare`](Self::prepare).
    ///
    /// A dispatcher already accepting is left alone. Starting cannot fail once
    /// preparation has bound the socket and installed the shims.
    pub fn activate(&self) {
        let Some((listener, state)) = self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        else {
            return;
        };
        let listener = match &self.spawn {
            Some(handle) => handle.spawn(accept(listener, state)),
            None => tokio::spawn(accept(listener, state)),
        };
        *self.listener.lock().unwrap_or_else(PoisonError::into_inner) = Some(listener);
    }

    fn build_where(place: Place, launch: Launch<'_>) -> Result<Self, DispatchError> {
        let Place { socket, spawn } = place;
        let Launch {
            session_id,
            bin,
            commands,
            emitter,
            session,
            defer,
        } = launch;
        let spawn = spawn.or_else(|| tokio::runtime::Handle::try_current().ok());
        if defer && spawn.is_none() {
            return Err(DispatchError::new(
                "the session runtime is unavailable".to_owned(),
                "reload the session from the running frontend",
            ));
        }
        // A listener is registered with the reactor of the runtime that will poll
        // it, so the bind below has to happen inside that runtime rather than in
        // whichever one the caller happens to be on.
        let _entered = spawn.as_ref().map(tokio::runtime::Handle::enter);
        let table = Arc::new(Mutex::new(command_table(commands)));
        // Read off the table rather than kept from the caller's list: what a session
        // can start is what it installed a shim for, and the two cannot disagree.
        let commands = {
            let table = table.lock().unwrap_or_else(PoisonError::into_inner);
            table_names(&table)
        };
        let token = mint_token()?;

        let dir = socket.parent().map_or_else(PathBuf::new, Path::to_path_buf);
        crate::store::create_dir_private(&dir).map_err(|error| {
            DispatchError::new(
                format!(
                    "the runtime directory {} could not be made: {error}",
                    dir.display()
                ),
                "a session needs a place for its socket; check `$SERVO_HOME`",
            )
        })?;
        // The fallback root is `/tmp`, where any user can pre-create a directory
        // named after this one. A directory that is not ours, or that anyone else
        // can reach, is one whose socket could be replaced between the bind below
        // and the shim that connects to it.
        check_private_dir(&dir).map_err(|error| {
            DispatchError::new(
                format!(
                    "the runtime directory {} is not private to this user: {error}",
                    dir.display()
                ),
                "remove it, or point `$SERVO_HOME` at a directory only you own",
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
        if let Err(error) =
            std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))
        {
            // A socket others can reach is no better than no private directory:
            // remove it rather than leave it behind for a later start to trust.
            let _ = std::fs::remove_file(&socket);
            return Err(DispatchError::new(
                format!(
                    "the dispatcher socket {} could not be restricted to this user: {error}",
                    socket.display()
                ),
                "the runtime directory has to allow owner-only socket permissions",
            ));
        }

        let warnings = match &bin {
            Some(bin) => match install_shims(bin, &commands) {
                Ok(warnings) => warnings,
                Err(error) => {
                    // This dispatcher is never constructed, so its `Drop` will not
                    // run: the socket the bind above left behind is removed here.
                    let _ = std::fs::remove_file(&socket);
                    return Err(DispatchError::new(
                        format!(
                            "the command shims in {} could not be installed: {error}",
                            bin.display()
                        ),
                        "the session directory has to be writable",
                    ));
                }
            },
            None => Vec::new(),
        };

        let running = Running::new();
        let connections = Connections::new();
        let redaction = Arc::new(Mutex::new(None));
        let gate = Arc::new(Mutex::new(()));
        let reloading = Arc::new(AtomicBool::new(false));
        let active = Arc::new(Mutex::new(None));
        let questions = Arc::new(Mutex::new(None));
        let closed = Arc::new(AtomicBool::new(false));
        let mut host_env = wiring(&socket, &token, session_id.as_ref());
        host_env.push((BASH_ENV.to_owned(), "1".to_owned()));
        let state = Arc::new(Server {
            host_env,
            table: Arc::clone(&table),
            gate: Arc::clone(&gate),
            reloading: Arc::clone(&reloading),
            token: token.clone(),
            active: Arc::clone(&active),
            questions: Arc::clone(&questions),
            closed: Arc::clone(&closed),
            emitter,
            session,
            running: Arc::clone(&running),
            connections: Arc::clone(&connections),
            redaction: Arc::clone(&redaction),
        });
        let (listener_task, pending) = if defer {
            (None, Some((listener, state)))
        } else {
            let task = match spawn.as_ref() {
                Some(handle) => handle.spawn(accept(listener, state)),
                None => tokio::spawn(accept(listener, state)),
            };
            (Some(task), None)
        };
        drop(_entered);

        Ok(Self {
            socket,
            token,
            bin,
            session_id,
            commands: Mutex::new(commands),
            table,
            gate,
            reloading,
            active,
            questions,
            closed,
            warnings: Mutex::new(warnings),
            listener: Mutex::new(listener_task),
            pending: Mutex::new(pending),
            spawn,
            running,
            connections,
            redaction,
        })
    }

    /// Stop accepting, stop the invocations still running, and wait for each of
    /// them to record its completion, then close every remaining connection.
    ///
    /// A shim outlives the `bash` call that started it: the process can still be
    /// connected, with its command still running, after the turn that opened it
    /// has finished. Releasing the writer underneath that command would reject
    /// its `command.finished` and leave the log with an invocation that never
    /// ended, so a session stops them here, before its teardown reads the log
    /// and the fanout lets go of the writer.
    ///
    /// A command that would not stop is reported rather than passed over: the
    /// caller releases the writer on return, so the error is the difference
    /// between a log whose last invocation closed itself and one that was cut
    /// short, and the session's close has to say which it was.
    pub async fn shutdown(&self) -> servo_agent_sdk::Result<()> {
        // Refuse admission while a connection that is already parsing its request
        // can still reach an invocation. The connections themselves are closed
        // once the running invocations have recorded their completions, so a
        // shim is not left waiting on a session that is going away.
        self.closed.store(true, Ordering::SeqCst);
        let listener = self
            .listener
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(listener) = listener {
            listener.abort();
        }
        let _ = self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        self.running.stop();
        // A command that ignores its cancellation is not waited on forever: what
        // it would have written is lost either way, and a close that never
        // returns is worse than one that reports a short log.
        let waited = tokio::time::timeout(SHUTDOWN_GRACE, self.running.quiet()).await;
        // Invocations stop before the connections go, because the connection is
        // what records the cancelled command's completion. What is left waiting
        // on a request line or a reply has nothing to finish and is stopped now,
        // so closing the dispatcher does not leave tasks behind its listener.
        self.connections.stop();
        let unrecorded = self.running.unrecorded();
        let _ = std::fs::remove_file(&self.socket);
        if waited.is_err() {
            return Err(servo_agent_sdk::Error::Other(format!(
                "the session closed while {unrecorded} command(s) were still running, so \
                 their invocations never recorded a completion"
            )));
        }
        Ok(())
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
    pub fn warnings(&self) -> Vec<String> {
        self.warnings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The commands this session hosts, sorted. What a child of this session can be
    /// given is a subset of these: a plugin cannot hand a child a command the
    /// session that started it does not have.
    #[must_use]
    pub fn commands(&self) -> Vec<String> {
        self.commands
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Replace the hosted command table atomically.
    ///
    /// Refused while any invocation is in flight, so a reload never pulls a
    /// command table out from under a running command. Shims are installed before
    /// the table swaps; a shim failure restores the old set and leaves the table
    /// untouched.
    pub fn replace_commands(&self, commands: &[RegisteredCommand]) -> Result<(), DispatchError> {
        let prepared = self.prepare_commands(commands)?;
        self.apply_commands(prepared);
        Ok(())
    }

    /// Build and install the shims for a replacement table without swapping it.
    ///
    /// A reload prepares the table, commits `session.reloaded`, and then
    /// [`apply_commands`](Self::apply_commands) installs it. A failed commit calls
    /// [`abort_commands`](Self::abort_commands), which restores the old shims and
    /// leaves the live table untouched.
    pub fn prepare_commands(
        &self,
        commands: &[RegisteredCommand],
    ) -> Result<PreparedCommands, DispatchError> {
        let _gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        if self.running.unrecorded() > 0 {
            return Err(DispatchError::new(
                "a plugin command is still running".to_owned(),
                "wait for the command to finish, then reload again",
            ));
        }
        if self.reloading.swap(true, Ordering::SeqCst) {
            return Err(DispatchError::new(
                "a reload is already preparing the command table".to_owned(),
                "wait for the reload to finish, then try again",
            ));
        }
        let fresh = command_table(commands);
        let names = table_names(&fresh);
        let old = self
            .commands
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let warnings = match &self.bin {
            Some(bin) => match install_shims(bin, &names) {
                Ok(warnings) => warnings,
                Err(error) => {
                    let _ = install_shims(bin, &old);
                    self.reloading.store(false, Ordering::SeqCst);
                    return Err(DispatchError::new(
                        format!(
                            "the command shims in {} could not be installed: {error}",
                            bin.display()
                        ),
                        "the session directory has to be writable",
                    ));
                }
            },
            None => Vec::new(),
        };
        Ok(PreparedCommands {
            table: fresh,
            names,
            warnings,
            old,
            bin: self.bin.clone(),
            reloading: Arc::clone(&self.reloading),
            pending: true,
        })
    }

    /// Make a prepared command table live.
    pub fn apply_commands(&self, mut prepared: PreparedCommands) {
        let _gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        prepared.pending = false;
        *self.table.lock().unwrap_or_else(PoisonError::into_inner) =
            std::mem::take(&mut prepared.table);
        *self.commands.lock().unwrap_or_else(PoisonError::into_inner) =
            std::mem::take(&mut prepared.names);
        *self.warnings.lock().unwrap_or_else(PoisonError::into_inner) =
            std::mem::take(&mut prepared.warnings);
        prepared.reloading.store(false, Ordering::SeqCst);
    }

    /// Undo the shim changes of a prepared table that was not applied.
    pub fn abort_commands(&self, mut prepared: PreparedCommands) {
        let _gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        prepared.pending = false;
        prepared.reloading.store(false, Ordering::SeqCst);
        if let Some(bin) = &self.bin {
            let _ = install_shims(bin, &prepared.old);
        }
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
        env.extend(wiring(&self.socket, &self.token, self.session_id.as_ref()));
        env
    }
}

const SESSION_ID_ENV: &str = "SERVO_SESSION_ID";

/// The variables that tell a command which session it belongs to.
fn wiring(socket: &Path, token: &str, session_id: Option<&SessionId>) -> Vec<(String, String)> {
    let mut env = vec![
        ("SERVO_SOCKET".to_owned(), socket.display().to_string()),
        ("SERVO_TOKEN".to_owned(), token.to_owned()),
    ];
    if let Some(session_id) = session_id {
        env.push((SESSION_ID_ENV.to_owned(), session_id.to_string()));
    }
    env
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
        // Refuse admission and stop every task still serving a connection, so no
        // shim task outlives the dispatcher that spawned it.
        self.closed.store(true, Ordering::SeqCst);
        let listener = self
            .listener
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(listener) = listener {
            listener.abort();
        }
        let _ = self
            .pending
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        self.connections.stop();
        let _ = std::fs::remove_file(&self.socket);
        // A dispatcher owns the shims it installed; once it is gone a shell must
        // not keep a name that answers with nothing. A failed fresh reload drops
        // the prepared dispatcher here, so this is also its rollback.
        if let Some(bin) = &self.bin {
            let _ = install_shims(bin, &[]);
        }
    }
}

/// How long a shutdown waits for a cancelled invocation to record its
/// completion before it gives up on it.
///
/// A command is cancelled at an await, so this is spent only by one that never
/// yields: a plugin blocking its own thread cannot be stopped from here. It can
/// be given up on, though, which is what running invocations elsewhere buys.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(5);

/// How long a cancelled invocation gets to stop its work and record its own
/// completion before the host aborts its future.
const COMMAND_CANCEL_GRACE: Duration = Duration::from_secs(3);

/// Where the commands run.
///
/// The session's own runtime is the one supervising its close: this deadline and
/// the watcher that answers ctrl-c are futures on it, and a plugin command that
/// blocks its thread — which no encoding of the contract can forbid — would stop
/// them being polled at all. A close that cannot reach its deadline is one that
/// hangs, so commands run on a runtime of their own: a blocking command then
/// costs a worker here instead of the session's ability to say it closed short.
fn invocations() -> &'static tokio::runtime::Runtime {
    static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(INVOCATION_WORKERS)
            .thread_name("servo-invocation")
            .enable_all()
            .build()
            .expect("the invocation runtime starts")
    })
}

/// Enough workers that two blocking commands do not hold the queue: a plugin
/// that blocks is not one this can help, but it is rarely the only one running.
const INVOCATION_WORKERS: usize = 4;

/// The invocations this dispatcher has started and not yet seen finish.
///
/// A session's teardown reads the log to decide what it failed to write, so it
/// has to know that nothing is still going to write to it. Nothing here holds a
/// handle on an invocation: an abort is a request, and the guard the invocation
/// holds is what says it is over.
struct Running {
    next: AtomicU64,
    /// The one place an invocation is admitted and a shutdown closes the door, so
    /// neither can slip past the other.
    state: Mutex<RunningState>,
    /// Bumped when a command stops, so a shutdown can wait for the rest.
    quiet: tokio::sync::Notify,
}

#[derive(Default)]
struct RunningState {
    /// Set once by a shutdown, under the same lock an invocation admits itself
    /// with: nothing can join a map that has already been stopped and left empty.
    closing: bool,
    /// The invocations in flight, so a shutdown can cancel them. The task
    /// handle is absent between being admitted and being spawned, and the entry
    /// is there for the whole of that gap: a shutdown waiting for the map to
    /// empty waits for it too.
    commands: BTreeMap<u64, RunningCommand>,
}

struct RunningCommand {
    cancel: CancellationToken,
    task: Option<tokio::task::AbortHandle>,
}

impl Running {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            next: AtomicU64::new(1),
            state: Mutex::new(RunningState::default()),
            quiet: tokio::sync::Notify::new(),
        })
    }

    /// Claim a place for an invocation, or refuse it because a shutdown is
    /// already on.
    ///
    /// The place is claimed before the command is spawned, so the map says an
    /// invocation is in flight from the moment it is admitted rather than from
    /// the moment its task exists. A shutdown that took the map for empty in
    /// between would let the command outlive the session.
    fn enter(self: &Arc<Self>) -> Option<Tracked> {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.closing {
            return None;
        }
        let cancel = CancellationToken::new();
        state.commands.insert(
            id,
            RunningCommand {
                cancel: cancel.clone(),
                task: None,
            },
        );
        drop(state);
        Some(Tracked {
            running: Arc::clone(self),
            id,
            cancel,
        })
    }

    /// Name the task running the invocation, so a shutdown stops it and lets it
    /// record its own completion.
    ///
    /// A shutdown that began while the invocation was being spawned stops it
    /// here: the entry was in the map when `stop` walked it, so what it stopped
    /// was an empty slot and this is the handle that fills it.
    fn hand(&self, id: u64, task: tokio::task::AbortHandle) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(slot) = state.commands.get_mut(&id) {
            slot.task = Some(task);
        }
    }

    /// Ask every running command to stop and refuse the next one.
    ///
    /// Each command records its own completion on the way out, which is the whole
    /// point of stopping it here.
    fn stop(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.closing = true;
        let cancels: Vec<_> = state
            .commands
            .values()
            .map(|command| command.cancel.clone())
            .collect();
        drop(state);
        for cancel in cancels {
            cancel.cancel();
        }
    }

    /// How many places an invocation still holds, for the error a close reports.
    fn unrecorded(&self) -> usize {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .commands
            .len()
    }

    /// Wait until nothing is running.
    async fn quiet(&self) {
        loop {
            // Enabled before the map is read: a command that finishes in between
            // would otherwise wake nobody and the wait would never see it end.
            let notified = self.quiet.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .commands
                .is_empty()
            {
                return;
            }
            notified.await;
        }
    }
}

/// The connection tasks a dispatcher is serving.
///
/// The listener owns the accept loop, but each connection is its own task, so a
/// shutdown has to name those too: a shim that connected and has not sent its
/// request line is not waiting on anything the shutdown would otherwise reach.
#[derive(Default)]
struct Connections {
    next: AtomicU64,
    state: Mutex<ConnectionState>,
}

#[derive(Default)]
struct ConnectionState {
    closing: bool,
    tasks: BTreeMap<u64, Option<tokio::task::AbortHandle>>,
}

/// A connection's place in [`Connections`], removed when its task ends.
struct ConnectionSlot {
    connections: Arc<Connections>,
    id: u64,
}

impl Drop for ConnectionSlot {
    fn drop(&mut self) {
        self.connections
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .tasks
            .remove(&self.id);
    }
}

impl Connections {
    fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// Claim a place for a connection, or refuse it because a shutdown is on.
    fn enter(self: &Arc<Self>) -> Option<ConnectionSlot> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.closing {
            return None;
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        state.tasks.insert(id, None);
        drop(state);
        Some(ConnectionSlot {
            connections: Arc::clone(self),
            id,
        })
    }

    /// Name the task serving a connection, and stop it if a shutdown began
    /// between claiming the place and spawning the task.
    fn hand(&self, id: u64, task: tokio::task::AbortHandle) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(slot) = state.tasks.get_mut(&id) {
            *slot = Some(task.clone());
        }
        let closing = state.closing;
        drop(state);
        if closing {
            task.abort();
        }
    }

    /// Refuse new connections and stop the remaining connection tasks.
    fn stop(&self) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.closing = true;
        let stops: Vec<_> = state.tasks.values().flatten().cloned().collect();
        drop(state);
        for stop in stops {
            stop.abort();
        }
    }
}

/// One command's presence in [`Running`], for as long as it has not finished
/// recording itself.
struct Tracked {
    running: Arc<Running>,
    id: u64,
    cancel: CancellationToken,
}

impl Drop for Tracked {
    fn drop(&mut self) {
        self.running
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .commands
            .remove(&self.id);
        self.running.quiet.notify_waiters();
    }
}

/// Everything a connection handler needs, shared by every connection.
struct Server {
    /// What the host sets on every invocation, over whatever the caller sent.
    host_env: Vec<(String, String)>,
    table: Arc<Mutex<CommandTable>>,
    gate: Arc<Mutex<()>>,
    reloading: Arc<AtomicBool>,
    token: String,
    active: Arc<Mutex<Option<ActiveCall>>>,
    questions: Arc<Mutex<Option<QuestionWiring>>>,
    closed: Arc<AtomicBool>,
    emitter: Emitter,
    session: Option<Arc<dyn SessionHandle>>,
    /// What a shutdown waits for before the writer goes.
    running: Arc<Running>,
    /// The connection tasks, so a shutdown stops the ones no invocation needs.
    connections: Arc<Connections>,
    redaction: Arc<Mutex<Option<crate::plugins::RedactionBoundary>>>,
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

/// How many `command.output` notifications may be waiting for that same shim.
///
/// The byte budget alone bounds payload, not frames: a command writing one byte at
/// a time would fill it with four million notifications, each a JSON object with a
/// base64 payload and the reader's copy of it. This bounds what the reader has to
/// parse, and small writes are coalesced by the count rather than by the bytes.
pub(crate) const OUTPUT_FRAMES: usize = 4096;

/// The output queued for one connection, and who is waiting for room in it.
#[derive(Debug, Default)]
struct Output {
    state: Mutex<OutputState>,
}

#[derive(Debug, Default)]
struct OutputState {
    queued: usize,
    /// The notifications `queued` is spread over.
    frames: usize,
    /// Whether the connection that would have read this output is gone. A command
    /// waiting for room has to learn that, or it waits for a reader that will
    /// never come.
    closed: bool,
    /// The task blocked on room. One stream is written by one command, so the
    /// newest waker is the only one worth keeping.
    waker: Option<Waker>,
}

/// How many notifications `bytes` of output become, at [`OUTPUT_CHUNK`] each.
///
/// Charging and releasing both count this way, so the frames taken out of the
/// budget are exactly the frames the connection queues.
fn frames_of(bytes: usize) -> usize {
    bytes.div_ceil(OUTPUT_CHUNK)
}

impl Output {
    fn new() -> Self {
        Self::default()
    }

    /// Take up to `wanted` bytes of room, or sleep until some is free.
    ///
    /// `Pending` means the waker in `cx` was kept and the caller should return.
    /// Checking for room and keeping the waker happen under one lock, so a release
    /// cannot land between the two and leave the writer asleep. A closed
    /// connection fails the write instead: the room will never be given back, and
    /// a command blocked on it would never finish.
    fn reserve(&self, wanted: usize, cx: &Context<'_>) -> Poll<io::Result<usize>> {
        let mut state = self.lock();
        if state.closed {
            return Poll::Ready(Err(closed()));
        }
        let room = OUTPUT_BUFFER.saturating_sub(state.queued);
        let frames = OUTPUT_FRAMES.saturating_sub(state.frames);
        if room == 0 || frames == 0 {
            state.waker = Some(cx.waker().clone());
            return Poll::Pending;
        }
        let taken = wanted.min(room).min(frames * OUTPUT_CHUNK);
        state.queued += taken;
        state.frames += frames_of(taken);
        Poll::Ready(Ok(taken))
    }

    /// Give room back once the frames it was taken for have been written.
    fn release(&self, bytes: usize) {
        let waker = {
            let mut state = self.lock();
            state.queued = state.queued.saturating_sub(bytes);
            state.frames = state.frames.saturating_sub(frames_of(bytes));
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    /// The connection is gone: nothing queued will ever be read, and a command
    /// waiting for room has to be told so rather than parked.
    fn close(&self) {
        let waker = {
            let mut state = self.lock();
            state.closed = true;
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

/// The error a command's write earns when the shim reading it is gone.
fn closed() -> io::Error {
    io::Error::new(io::ErrorKind::BrokenPipe, "the shim is no longer reading")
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
        let taken = match this.output.reserve(buf.len(), cx) {
            Poll::Ready(Ok(taken)) => taken,
            Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
            Poll::Pending => return Poll::Pending,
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
                return Poll::Ready(Err(closed()));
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
    let slots = Arc::new(tokio::sync::Semaphore::new(MAX_CONNECTIONS));
    loop {
        let (stream, _) = match listener.accept().await {
            Ok(accepted) => accepted,
            // An accept can fail for reasons that say nothing about the session: a
            // shim that went away before it was accepted, or a descriptor shortage
            // another command will release. Dropping the listener over one of those
            // would leave every shim in the session connecting to a socket nobody
            // answers, silently, for the rest of it.
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(10)).await;
                continue;
            }
        };
        let Ok(permit) = Arc::clone(&slots).try_acquire_owned() else {
            // The shim is refused by the close, as if the session were gone;
            // holding this connection would only take room from the next one.
            drop(stream);
            continue;
        };
        let Some(slot) = server.connections.enter() else {
            drop(stream);
            continue;
        };
        let id = slot.id;
        let serving = Arc::clone(&server);
        let connection = tokio::spawn(async move {
            let _slot = slot;
            let _permit = permit;
            // A connection's failure is the shim's: it is already gone, or it went
            // away. Nothing about it may stop the session.
            let _ = serve(stream, serving).await;
        });
        server.connections.hand(id, connection.abort_handle());
    }
}

/// Resolves when the shim closes its end of the connection.
///
/// Anything a shim sends after its request is not part of the protocol and is
/// read and dropped: what matters is whether the connection is still there.
async fn hung_up(stream: tokio::net::unix::OwnedReadHalf) {
    let mut reader = BufReader::new(stream);
    let mut scratch = [0u8; OUTPUT_CHUNK];
    loop {
        match reader.read(&mut scratch).await {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
    }
}

/// One connection: read the request, run the command, answer.
async fn serve(stream: UnixStream, server: Arc<Server>) -> io::Result<()> {
    let (read, write) = stream.into_split();
    let (frames, queued) = mpsc::unbounded_channel();
    let output = Arc::new(Output::new());
    let writer = tokio_util::task::AbortOnDropHandle::new(tokio::spawn(write_frames(
        queued,
        write,
        Arc::clone(&output),
    )));

    let mut reader = BufReader::new(read.take(REQUEST_LIMIT as u64));
    let mut line = String::new();
    let read = match tokio::time::timeout(FIRST_LINE_TIMEOUT, reader.read_line(&mut line)).await {
        Ok(read) => read,
        // The client did not send even a first line in time. Close the
        // connection the same way an empty one is closed.
        Err(_) => Ok(0),
    };

    // Every path closes the frame stream and waits for the writer, so the shim
    // sees a whole answer and not a truncated one.
    let result = match read {
        // A connection that says nothing costs nothing.
        Ok(0) => Ok(()),
        Err(error) => Err(error),
        Ok(_) => match precheck(&line, &server.token) {
            Precheck::Unreadable => Ok(()),
            Precheck::Malformed(id, reason) => {
                reply(&frames, refuse(id, Refusal::Malformed, reason));
                Ok(())
            }
            Precheck::Unauthorized(id) => {
                reply(
                    &frames,
                    refuse(
                        id,
                        Refusal::Unauthorized,
                        "the session token does not match",
                    ),
                );
                Ok(())
            }
            Precheck::Authorized => match parse(&line) {
                Parsed::Request(id, request) => {
                    // A shim that disconnects has nothing left to read, so the one
                    // thing its command is still running for is gone.
                    let hung_up = hung_up(reader.into_inner().into_inner());
                    server
                        .invoke(id, &request.params, &frames, &output, hung_up)
                        .await
                }
                Parsed::Malformed(id, reason) => {
                    reply(&frames, refuse(id, Refusal::Malformed, reason));
                    Ok(())
                }
                // Nothing to answer, so nothing to send: the shim is not following
                // the protocol and will report its own failure.
                Parsed::Unreadable => Ok(()),
            },
        },
    };

    drop(frames);
    let _ = writer.await;
    result
}

/// The live model call's question host, backed by the session's shared owner
/// registry.
struct ModelQuestionHost {
    wiring: QuestionWiring,
    call_id: CallId,
    cancel: CancellationToken,
    live: Arc<AtomicBool>,
    emitter: Emitter,
    redaction: Option<crate::plugins::RedactionBoundary>,
}

#[async_trait::async_trait]
impl QuestionHost for ModelQuestionHost {
    async fn ask_question(&self, request: &QuestionRequest) -> SdkResult<QuestionReply> {
        let mut request = request.clone().validate()?;
        if !self.live.load(std::sync::atomic::Ordering::SeqCst) || self.cancel.is_cancelled() {
            return Err(Error::Invalid(
                "no live model call can ask the owner a question".to_owned(),
            ));
        }
        if self.emitter.failure().is_some() {
            return Err(Error::Invalid(
                "the session log cannot record a question".to_owned(),
            ));
        }
        if let Some(pass) = self.redaction.as_ref().and_then(|boundary| boundary.pass()) {
            pass.text(&mut request.question);
            if let Some(title) = request.title.as_mut() {
                pass.text(title);
            }
            for choice in &mut request.choices {
                pass.text(choice);
            }
        }
        let request = request.validate()?;
        let question_id = QuestionId::new(self.wiring.ids.next("q"));
        let pause = self
            .wiring
            .clocks
            .clock(&self.call_id)
            .and_then(|clock| clock.pause());
        let release: Option<Box<dyn FnOnce() + Send>> =
            pause.map(|pause| Box::new(move || drop(pause)) as Box<dyn FnOnce() + Send>);
        let (receiver, mut attempt) = self.wiring.owner.begin_question_with_choices(
            question_id.clone(),
            self.call_id.clone(),
            request.choices.clone(),
            request.multiple,
            self.emitter.clone(),
            release,
        )?;
        self.emitter.commit(EventPayload::QuestionRequested {
            question_id,
            call_id: self.call_id.clone(),
            question: request.question,
            title: request.title,
            choices: request.choices,
            multiple: request.multiple,
        });
        if self.emitter.failure().is_some() {
            return Err(Error::Invalid(
                "the session log cannot record a question".to_owned(),
            ));
        }
        attempt.mark_requested();

        let reply = tokio::select! {
            biased;
            () = self.cancel.cancelled() => {
                attempt.finish(QuestionOutcome::Cancelled);
                return Err(Error::Invalid("the question was cancelled".to_owned()));
            }
            reply = receiver => reply,
        };
        match reply {
            Ok(reply @ QuestionReply::Answered(_))
            | Ok(reply @ QuestionReply::AnsweredChoices { .. }) => {
                attempt.finish(QuestionOutcome::Answered);
                Ok(reply)
            }
            Ok(QuestionReply::Declined) => {
                attempt.finish(QuestionOutcome::Declined);
                Err(Error::Invalid("the owner declined to answer".to_owned()))
            }
            Err(_) => {
                attempt.finish(QuestionOutcome::Cancelled);
                Err(Error::Invalid("the question was cancelled".to_owned()))
            }
        }
    }
}

impl Server {
    async fn invoke(
        &self,
        id: u64,
        params: &InvokeParams,
        frames: &mpsc::UnboundedSender<Frame>,
        output: &Arc<Output>,
        hung_up: impl Future<Output = ()>,
    ) -> io::Result<()> {
        if self.closed.load(Ordering::SeqCst) {
            reply(frames, refuse(id, Refusal::Busy, "the session is closing"));
            return Ok(());
        }
        let stdin = match decode_stdin(params) {
            Ok(stdin) => stdin,
            Err(refusal) => {
                reply(frames, refuse(id, refusal.0, refusal.1));
                return Ok(());
            }
        };

        // Admission and lookup share the reload gate, so a table replacement can
        // neither slip between the lookup and the running count nor start while
        // this invocation is already in flight. Admitted before the invocation is
        // recorded, so an invocation the log says started is one a shutdown can
        // already see.
        let (spec, command, tracked) = {
            let _gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
            if self.closed.load(Ordering::SeqCst) {
                reply(frames, refuse(id, Refusal::Busy, "the session is closing"));
                return Ok(());
            }
            if self.reloading.load(Ordering::SeqCst) {
                reply(
                    frames,
                    refuse(
                        id,
                        Refusal::Busy,
                        "the session is reloading; try again shortly",
                    ),
                );
                return Ok(());
            }
            let table = self.table.lock().unwrap_or_else(PoisonError::into_inner);
            let Some((spec, command)) = table.get(&params.name) else {
                drop(table);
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
            drop(table);
            let Some(tracked) = self.running.enter() else {
                reply(frames, refuse(id, Refusal::Busy, "the session is closing"));
                return Ok(());
            };
            (spec, command, tracked)
        };

        let invocation_id = id::new_invocation_id();
        // The call's token is taken with its id, here at the start: an invocation
        // left running in the background is stopped by the turn it was invoked
        // in, and by no later one.
        let active = self
            .active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let call_id = active.as_ref().map(|call| call.call_id.clone());
        let call = active.as_ref().map(|call| call.cancel.clone());
        let boundary = self
            .redaction
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let mut name = params.name.clone();
        let mut argv = params.argv.clone();
        if let Some(pass) = boundary.as_ref().and_then(|boundary| boundary.pass()) {
            pass.text(&mut name);
            for argument in &mut argv {
                pass.text(argument);
            }
        }
        self.emitter.commit(EventPayload::CommandInvoked {
            call_id,
            invocation_id: invocation_id.clone(),
            name,
            argv,
        });
        // The record is the invocation's only account of itself, so a command
        // whose start could not be written does not run: the same rule `run_call`
        // follows for a tool call.
        if self.emitter.failure().is_some() {
            reply(
                frames,
                refuse(id, Refusal::Failed, "the invocation could not be recorded"),
            );
            return Ok(());
        }

        let started = Instant::now();
        let exit_code = {
            let wants_help = wants_help(&params.argv);
            let invocation =
                match invocation_for(params, stdin, self.session.clone(), &spec, &self.host_env) {
                    Ok(invocation) => invocation.with_cancel(tracked.cancel.clone()),
                    Err(error) => {
                        self.finish(&invocation_id, 1, started, tracked);
                        reply(frames, refuse(id, Refusal::Failed, error));
                        return Ok(());
                    }
                };
            if call.as_ref().is_some_and(CancellationToken::is_cancelled) {
                self.finish(&invocation_id, 1, started, tracked);
                reply(
                    frames,
                    refuse(id, Refusal::Failed, "the call was interrupted"),
                );
                return Ok(());
            }
            if tracked.cancel.is_cancelled() {
                self.finish(&invocation_id, 1, started, tracked);
                reply(
                    frames,
                    refuse(id, Refusal::Failed, "the invocation was cancelled"),
                );
                return Ok(());
            }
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
            let host = active
                .as_ref()
                .filter(|call| call.questions)
                .and_then(|active| {
                    self.questions
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .clone()
                        .map(|wiring| {
                            Arc::new(ModelQuestionHost {
                                wiring,
                                call_id: active.call_id.clone(),
                                cancel: active.cancel.clone(),
                                live: Arc::clone(&active.live),
                                emitter: self.emitter.clone(),
                                redaction: boundary.clone(),
                            }) as Arc<dyn QuestionHost>
                        })
                });
            let io = match host {
                Some(host) => io.with_question_host(host),
                None => io,
            };
            // The future is spawned rather than awaited so a plugin that panics
            // fails its own invocation instead of the connection or the session.
            //
            // The session the command runs inside is in scope for its task, so a
            // handle on that same session refuses to be asked from in here rather
            // than queueing a turn behind the command that is waiting for it.
            //
            // It runs on the invocation runtime rather than this one, so a command
            // that blocks its thread leaves the deadline above pollable.
            //
            // A lone `--help` goes to the command first, so a command whose help
            // depends on something it only learns at run time can say it; `None`
            // leaves the answer to the spec, printed below.
            let running_in = self.session.as_ref().map(|session| session.id());
            let mut ran = invocations().spawn(async move {
                let work = async move {
                    if wants_help {
                        command.help(invocation, io).await
                    } else {
                        command.invoke(invocation, io).await.map(Some)
                    }
                };
                match running_in {
                    Some(session) => crate::child::EXECUTING.scope(session, work).await,
                    None => work.await,
                }
            });
            // Named before it is waited on, so a shutdown that arrives while it
            // runs stops it and lets it record its own completion.
            self.running.hand(tracked.id, ran.abort_handle());
            // An interrupted call stops the command as well as a shim that hung
            // up does: a shim that ignores SIGINT, or that was put in the
            // background, never hangs up, and a child turn the command waits on
            // would outlive the interrupt until the shell's SIGKILL, or forever.
            // An invocation from outside any call has nothing to interrupt it.
            let interrupted = async {
                match &call {
                    Some(cancel) => cancel.cancelled().await,
                    None => std::future::pending().await,
                }
            };
            enum Stopped {
                HungUp,
                CallInterrupted,
                Shutdown,
            }
            enum End {
                Joined(Result<Result<Option<i32>, servo_agent_sdk::Error>, tokio::task::JoinError>),
                Stopped(Stopped),
            }
            let end = tokio::select! {
                biased;
                () = interrupted => End::Stopped(Stopped::CallInterrupted),
                () = tracked.cancel.cancelled() => End::Stopped(Stopped::Shutdown),
                joined = &mut ran => End::Joined(joined),
                () = hung_up => End::Stopped(Stopped::HungUp),
            };
            let joined = match end {
                End::Joined(joined) => joined,
                End::Stopped(why) => {
                    tracked.cancel.cancel();
                    // The command gets a bounded chance to stop its children
                    // and return after it sees `invocation.cancel`. A future
                    // that ignores cancellation is aborted after that.
                    if tokio::time::timeout(COMMAND_CANCEL_GRACE, &mut ran)
                        .await
                        .is_err()
                    {
                        ran.abort();
                        let _ = ran.await;
                    }
                    self.finish(&invocation_id, 1, started, tracked);
                    match why {
                        Stopped::HungUp => {}
                        Stopped::CallInterrupted => {
                            reply(
                                frames,
                                refuse(id, Refusal::Failed, "the call was interrupted"),
                            );
                        }
                        Stopped::Shutdown => {
                            reply(
                                frames,
                                refuse(id, Refusal::Failed, "the invocation was cancelled"),
                            );
                        }
                    }
                    return Ok(());
                }
            };
            match joined {
                Ok(Ok(Some(code))) => code,
                Ok(Ok(None)) => {
                    emit(frames, Stream::Stdout, help_text(&spec.help));
                    0
                }
                Ok(Err(error)) => {
                    self.finish(&invocation_id, 1, started, tracked);
                    reply(frames, refuse(id, Refusal::Failed, error.to_string()));
                    return Ok(());
                }
                Err(join) => {
                    let message = if join.is_cancelled() {
                        "the invocation was cancelled"
                    } else {
                        "the command panicked"
                    };
                    self.finish(&invocation_id, 1, started, tracked);
                    reply(frames, refuse(id, Refusal::Failed, message));
                    return Ok(());
                }
            }
        };
        self.finish(&invocation_id, exit_code, started, tracked);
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

    /// Record the invocation's end and let go of what said it was running.
    ///
    /// The guard is dropped after the write, not before: a shutdown waiting for
    /// the running commands to stop is waiting for a log that already has this.
    fn finish(
        &self,
        invocation_id: &InvocationId,
        exit_code: i32,
        started: Instant,
        tracked: Tracked,
    ) {
        self.emitter.commit(EventPayload::CommandFinished {
            invocation_id: invocation_id.clone(),
            exit_code,
            duration_ms: started.elapsed().as_millis() as u64,
        });
        drop(tracked);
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
            break;
        }
    }
    let _ = out.flush().await;
    // Whatever is still queued will never be read, so a command waiting for room
    // to write is failed rather than parked. Dropping the receiver says the same
    // thing to a command that has not started waiting yet.
    output.close();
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

/// What a request line says before its parameters are decoded.
///
/// The token is read from a lightweight envelope first, so an unauthenticated
/// line cannot make the dispatcher allocate a megabyte of argv or stdin before
/// discovering that it is not allowed to run anything.
enum Precheck {
    Authorized,
    Malformed(u64, String),
    Unauthorized(u64),
    Unreadable,
}

#[derive(serde::Deserialize)]
struct AuthRequest<'a> {
    #[serde(default)]
    jsonrpc: Option<&'a str>,
    #[serde(default)]
    id: Option<u64>,
    #[serde(default)]
    method: Option<&'a str>,
    #[serde(default)]
    params: Option<AuthParams<'a>>,
}

#[derive(serde::Deserialize)]
struct AuthParams<'a> {
    #[serde(default)]
    token: Option<&'a str>,
}

/// The id alone, for a line whose shape is not a valid request: the shim still
/// needs to know which request was refused.
#[derive(serde::Deserialize)]
struct IdOnly {
    #[serde(default)]
    id: Option<u64>,
}

/// Read the envelope and check the token before parsing the rest of the line.
fn precheck(line: &str, expected: &str) -> Precheck {
    let auth = match serde_json::from_str::<AuthRequest<'_>>(line) {
        Ok(auth) => auth,
        Err(_) => {
            return match serde_json::from_str::<IdOnly>(line) {
                Ok(IdOnly { id: Some(id) }) => Precheck::Malformed(
                    id,
                    "the request is not a well-formed command.invoke".to_owned(),
                ),
                _ => Precheck::Unreadable,
            };
        }
    };
    let Some(id) = auth.id else {
        return Precheck::Unreadable;
    };
    let Some(given) = auth.params.and_then(|params| params.token) else {
        return Precheck::Malformed(
            id,
            "the request is not a well-formed command.invoke".to_owned(),
        );
    };
    let matches: bool = expected.as_bytes().ct_eq(given.as_bytes()).into();
    if !matches {
        return Precheck::Unauthorized(id);
    }
    if auth.jsonrpc != Some(VERSION) {
        return Precheck::Malformed(id, format!("this socket speaks JSON-RPC {VERSION}"));
    }
    match auth.method {
        Some(METHOD_INVOKE) => {}
        Some(other) => {
            return Precheck::Malformed(
                id,
                format!("`{other}` is not the method this socket answers"),
            );
        }
        None => {
            return Precheck::Malformed(
                id,
                "the request is not a well-formed command.invoke".to_owned(),
            );
        }
    }
    Precheck::Authorized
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
    // The version is the one field this socket will not fill in. `Request` defaults
    // it, which is right for a reader that already trusts its peer and wrong here:
    // a shim naming another protocol, or none, is not speaking this one, and
    // answering it as though it were would run a command under a contract it never
    // accepted.
    match raw.get("jsonrpc") {
        Some(serde_json::Value::String(version)) if version == VERSION => {}
        _ => {
            return Parsed::Malformed(id, format!("this socket speaks JSON-RPC {VERSION}"));
        }
    }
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

/// Whether the invocation asked for the command's help.
///
/// The host prints the spec's help unless the command answers with its own
/// ([`Command::help`]), so `--help` costs a plugin nothing by default and cannot
/// disagree with the summary the prompt already showed.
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

fn invocation_for(
    params: &InvokeParams,
    stdin: Option<Vec<u8>>,
    session: Option<Arc<dyn SessionHandle>>,
    spec: &CommandSpec,
    host_env: &[(String, String)],
) -> Result<Invocation, String> {
    // An empty `cwd` means the caller did not say, and the session's own directory
    // is the honest answer; a caller that cannot be given one is refused rather
    // than run somewhere it did not ask for.
    let cwd = if params.cwd.is_empty() {
        std::env::current_dir()
            .map_err(|error| format!("the session directory is unavailable: {error}"))?
    } else {
        let path = PathBuf::from(&params.cwd);
        if !path.is_absolute() {
            return Err(format!(
                "the working directory `{}` is not absolute",
                params.cwd
            ));
        }
        let metadata = std::fs::metadata(&path).map_err(|error| {
            format!(
                "the working directory `{}` is unavailable: {error}",
                params.cwd
            )
        })?;
        if !metadata.is_dir() {
            return Err(format!(
                "the working directory `{}` is not a directory",
                params.cwd
            ));
        }
        path
    };
    // The host is authoritative about what a command may see: the shim forwards
    // the caller's environment, and only `SERVO_*` plus the command's allowlist
    // survives here. Values never reach a log or an error from this filter.
    //
    // The session wiring is never the caller's to choose: an executor grants
    // socket access to whatever `SERVO_SOCKET` names.
    // The host's own configuration and home are not the caller's to redirect.
    let mut env: BTreeMap<String, String> = params
        .env
        .iter()
        .filter(|(key, _)| {
            granted(spec, key)
                && !matches!(key.as_str(), SESSION_ID_ENV | "SERVO_HOME" | "SERVO_CONFIG")
        })
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    env.extend(host_env.iter().cloned());
    let mut invocation = Invocation::new(params.argv.clone(), cwd).with_env(env);
    if let Some(stdin) = stdin {
        invocation = invocation.with_stdin(stdin);
    }
    if let Some(session) = session {
        invocation = invocation.with_session(session);
    }
    Ok(invocation)
}

fn command_table(commands: &[RegisteredCommand]) -> CommandTable {
    let mut table = BTreeMap::new();
    for registered in commands {
        let spec = registered.spec();
        // Names are validated when the registry is frozen, so a duplicate cannot
        // reach here; keeping the first would still be deterministic if it did.
        table
            .entry(spec.name.clone())
            .or_insert_with(|| (spec.clone(), registered.command()));
    }
    table
}

fn table_names(table: &CommandTable) -> Vec<String> {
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

/// Where the socket goes: a per-user directory under the host-owned servo home,
/// or under `/tmp` when that path is too long for a socket.
fn socket_path() -> PathBuf {
    let name = format!("{}.sock", id::new_id_string());
    let primary = socket_dir().join(&name);
    if primary.as_os_str().len() <= SUN_PATH_MAX {
        return primary;
    }
    // `sun_path` is 104 bytes and every socket path here ends in a 26-character
    // id, so a deep servo home has to be shortened rather than guessed at.
    Path::new("/tmp")
        .join(format!("servo-{}", uid()))
        .join(name)
}

/// The directory the per-user socket lives in.
///
/// It sits under the host-owned servo home, outside every sandbox-writable
/// directory. The path reaches a shim as `SERVO_SOCKET`, which is a string, so a
/// home whose bytes are not UTF-8 cannot name its own socket: the shim would
/// connect somewhere that does not exist. Such a root is skipped rather than
/// spelled lossily, and `/tmp` answers instead.
fn socket_dir() -> PathBuf {
    socket_dir_from(
        std::env::var_os("SERVO_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
    )
}

fn socket_dir_from(
    servo_home: Option<&std::ffi::OsStr>,
    home: Option<&std::ffi::OsStr>,
) -> PathBuf {
    let root = servo_home
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            home.filter(|value| !value.is_empty())
                .map(|home| PathBuf::from(home).join(servo_agent_sdk::SERVO_HOME_DIR))
        })
        .filter(|path| path.as_os_str().to_str().is_some());
    match root {
        Some(root) => root
            .join(servo_agent_sdk::RUN_DIR)
            .join(format!("servo-{}", uid())),
        None => PathBuf::from("/tmp").join(format!("servo-{}", uid())),
    }
}

fn uid() -> u32 {
    nix::unistd::Uid::current().as_raw()
}

/// Whether `dir` is one this user alone can use.
///
/// It has to be a real directory, owned by this user, that no group or other user
/// can write to. A directory this user cannot write to cannot be bound in at all,
/// so the case left to catch is one that is writable *and* shared: whoever owns it
/// could unlink this session's socket and answer in its place.
fn check_private_dir(dir: &Path) -> io::Result<()> {
    let metadata = std::fs::symlink_metadata(dir)?;
    if !metadata.is_dir() {
        return Err(io::Error::other("it is not a directory"));
    }
    use std::os::unix::fs::MetadataExt as _;
    if metadata.uid() != uid() {
        return Err(io::Error::other(format!(
            "it is owned by uid {}, not {}",
            metadata.uid(),
            uid()
        )));
    }
    let shared = metadata.permissions().mode() & 0o077;
    if shared != 0 {
        return Err(io::Error::other(format!(
            "its mode is {:o}",
            metadata.permissions().mode() & 0o777
        )));
    }
    Ok(())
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
                "The `{name}` command shadows `{}` inside sessions",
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
pub(crate) mod tests {
    use std::sync::atomic::AtomicUsize;

    use servo_agent_sdk::{Event, SessionId};
    use servo_agent_sdk::{Invocation, Registry, Result, Spawned};
    use tokio::io::AsyncReadExt as _;
    use tokio::sync::Notify;

    use super::*;
    use crate::events::{DiscardEvents, EventSink, Fanout};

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
            Err(servo_agent_sdk::Error::Other("it broke".to_owned()))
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

    /// Says where it was started, then closes its own output, which is how a
    /// command that is done early tells the shim there is nothing more coming.
    struct Here;

    #[async_trait::async_trait]
    impl Command for Here {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("here", "says where it runs", "here")
        }

        async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
            use tokio::io::AsyncWriteExt as _;
            let cwd = invocation.cwd.display().to_string();
            io.stdout().write_all(cwd.as_bytes()).await.unwrap();
            io.stdout().flush().await.unwrap();
            io.stdout().shutdown().await.unwrap();
            Ok(0)
        }
    }

    /// A command that runs until something stops it, having first said it
    /// started.
    struct Blocks(Arc<Notify>);

    #[async_trait::async_trait]
    impl Command for Blocks {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("blocks", "runs until it is stopped", "blocks")
        }

        async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> Result<i32> {
            self.0.notify_one();
            std::future::pending().await
        }
    }

    /// A command that blocks its own thread, which no encoding of the contract
    /// forbids and no runtime can stop: the only thing that can be asked of one
    /// is that it does not take the session's runtime with it.
    struct Sleeps {
        long: Duration,
        /// Said from inside the command, so a test can wait for it to be blocking
        /// rather than for it to have been admitted: the place is claimed before
        /// the invocation is spawned, and a shutdown that reaches one which never
        /// ran ends without ever waiting.
        started: Arc<Notify>,
    }

    impl Sleeps {
        fn new(long: Duration) -> Sleeps {
            Sleeps {
                long,
                started: Arc::new(Notify::new()),
            }
        }

        fn started(&self) -> Arc<Notify> {
            Arc::clone(&self.started)
        }
    }

    #[async_trait::async_trait]
    impl Command for Sleeps {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("sleeps", "blocks its own thread", "sleeps")
        }

        async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> Result<i32> {
            self.started.notify_one();
            std::thread::sleep(self.long);
            Ok(0)
        }
    }

    /// A sink that cannot write, which is the one thing a call must not paper
    /// over: the record is how the invocation is known to have happened.
    struct Failing;

    impl EventSink for Failing {
        fn write(&self, _event: Event) -> std::io::Result<()> {
            Err(std::io::Error::from(std::io::ErrorKind::StorageFull))
        }
    }

    /// Asks the session it runs inside and writes whether that session was in
    /// scope, which is how a command can tell the handle it was given names the
    /// session that is running it.
    struct Probe;

    #[async_trait::async_trait]
    impl Command for Probe {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("probe", "asks the session it runs in", "probe")
        }

        async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
            let Some(session) = invocation.session.clone() else {
                return Err(servo_agent_sdk::Error::Other(
                    "no session hosted".to_owned(),
                ));
            };
            use tokio::io::AsyncWriteExt as _;
            let answer = session.ask("anything").await?;
            io.stdout().write_all(answer.as_bytes()).await.unwrap();
            Ok(0)
        }
    }

    /// Answers with the session the command it was asked from runs inside, or
    /// `none` when no session was in scope.
    struct Scoped(SessionId);

    #[async_trait::async_trait]
    impl SessionHandle for Scoped {
        fn id(&self) -> SessionId {
            self.0.clone()
        }

        fn depth(&self) -> u8 {
            0
        }

        async fn spawn(&self, _spec: servo_agent_sdk::ChildSpec) -> Result<Spawned> {
            Err(servo_agent_sdk::Error::Other(
                "this test only asks".to_owned(),
            ))
        }

        async fn ask(&self, _task: &str) -> Result<String> {
            let executing = crate::child::EXECUTING.try_with(Clone::clone).ok();
            Ok(executing.map_or_else(|| "none".to_owned(), |id| id.to_string()))
        }

        async fn send(&self, _input: &str) -> Result<servo_agent_sdk::TurnId> {
            Err(self.undrivable())
        }

        async fn subscribe(&self, _since: Option<u64>) -> Result<servo_agent_sdk::EventStream> {
            Err(self.undrivable())
        }

        async fn snapshot(&self) -> Result<servo_agent_sdk::SessionSnapshot> {
            Err(self.undrivable())
        }

        async fn interrupt(&self) -> Result<()> {
            Err(self.undrivable())
        }

        async fn wait_idle(&self) -> Result<servo_agent_sdk::TurnOutcome> {
            Err(self.undrivable())
        }

        async fn set_model(&self, _spec: &str) -> Result<servo_agent_sdk::ModelInfo> {
            Err(self.undrivable())
        }
    }

    impl Scoped {
        fn undrivable(&self) -> servo_agent_sdk::Error {
            servo_agent_sdk::Error::Reentrant("this test only asks".to_owned())
        }
    }

    fn registered(commands: Vec<Arc<dyn Command>>) -> Vec<RegisteredCommand> {
        let mut registry = Registry::new("test_plugin");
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
            None,
        )
        .expect("a dispatcher starts");
        (home, dispatcher)
    }

    /// A dispatcher can serve the socket without installing shims, so a session
    /// with no scripts on `PATH` still takes the call.
    #[tokio::test]
    async fn a_dispatcher_without_a_bin_dir_still_serves_the_socket() {
        let dir = tempfile::tempdir().expect("temp dir");
        let dispatcher = Dispatcher::start(
            None,
            None,
            &registered(vec![Arc::new(Echo)]),
            Emitter::new(Arc::new(DiscardEvents)),
            None,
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
    pub(crate) async fn call(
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

    /// [`call`] from code that cannot await, such as a reload's commit callback:
    /// what came back within `patience`, or `None` when nothing answered.
    pub(crate) fn call_blocking(
        socket: &Path,
        name: &str,
        token: &str,
        patience: Duration,
    ) -> Option<String> {
        use std::io::{Read as _, Write as _};

        let mut stream =
            std::os::unix::net::UnixStream::connect(socket).expect("the socket is bound");
        stream
            .set_read_timeout(Some(patience))
            .expect("a read timeout");
        let line = request_line(invoke_params(name, token));
        writeln!(stream, "{line}").expect("the request is written");
        let mut reply = String::new();
        stream.read_to_string(&mut reply).ok().map(|_| reply)
    }

    fn invoke_params(name: &str, token: &str) -> InvokeParams {
        let mut params = InvokeParams::new(token, name);
        params.cwd = "/tmp".to_owned();
        params
    }

    fn request_line(params: InvokeParams) -> String {
        serde_json::to_string(&Request {
            jsonrpc: VERSION.to_owned(),
            id: 7,
            method: METHOD_INVOKE.to_owned(),
            params,
        })
        .expect("a request")
    }

    /// Writes one line to the socket and reads whatever comes back, so a test can
    /// say something the helper above would never build.
    async fn raw(dispatcher: &Dispatcher, line: &str) -> String {
        let stream = UnixStream::connect(dispatcher.socket())
            .await
            .expect("the socket is listening");
        let (mut read, mut write) = stream.into_split();
        write
            .write_all(format!("{line}\n").as_bytes())
            .await
            .expect("write");
        let mut text = String::new();
        read.read_to_string(&mut text).await.expect("read");
        text
    }

    /// What one refusal says, from the reply a connection answered with.
    fn refusal(text: &str) -> String {
        let line = text
            .lines()
            .next()
            .unwrap_or_else(|| panic!("no frame in {text:?}"));
        let frame: serde_json::Value = serde_json::from_str(line).expect("a frame");
        frame["error"]["message"]
            .as_str()
            .unwrap_or_else(|| panic!("no refusal in {text:?}"))
            .to_owned()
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

    /// A command runs in the task of the session that hosts it, with that session
    /// in scope, so a handle naming it can refuse to be asked from inside its own
    /// command. The session in scope is the handle's, not the id the dispatcher was
    /// started with, which is only a name for the socket.
    #[tokio::test]
    async fn a_command_runs_with_its_own_session_in_scope() {
        let home = tempfile::tempdir().expect("temp dir");
        let hosted = SessionId::from("01J0000000000000000000000B");
        let dispatcher = Dispatcher::start(
            Some(SessionId::from("01J0000000000000000000000A")),
            Some(home.path().join("bin")),
            &registered(vec![Arc::new(Probe)]),
            Emitter::new(Arc::new(DiscardEvents)),
            Some(Arc::new(Scoped(hosted.clone()))),
        )
        .expect("a dispatcher starts");
        let frames = call(&dispatcher, "probe", &[], dispatcher.token()).await;
        assert_eq!(exit_of(&frames), 0, "{frames:?}");
        assert_eq!(
            outputs(&frames),
            vec![("stdout".to_owned(), hosted.to_string())],
            "{frames:?}"
        );
    }

    struct PatternRedactor;

    impl servo_agent_sdk::Redactor for PatternRedactor {
        fn id(&self) -> &'static str {
            "test-redactor"
        }

        fn redact(&self, text: &str, _known: &[String]) -> servo_agent_sdk::Redaction {
            servo_agent_sdk::Redaction {
                text: text.replace("pattern-secret", "[redacted]"),
                count: usize::from(text.contains("pattern-secret")),
            }
        }
    }

    #[tokio::test]
    async fn an_invocation_is_recorded_redacted_while_the_command_runs_its_real_arguments() {
        let fanout = Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        );
        let dispatcher = Dispatcher::start(
            Some(SessionId::from("01J0000000000000000000000A")),
            None,
            &registered(vec![Arc::new(Echo)]),
            Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>),
            None,
        )
        .expect("a dispatcher starts");
        dispatcher.set_redaction(crate::plugins::RedactionBoundary::new(
            Some(Arc::new(PatternRedactor)),
            None,
        ));
        let frames = call(
            &dispatcher,
            "echo",
            &["prefix-pattern-secret-suffix"],
            dispatcher.token(),
        )
        .await;
        assert_eq!(exit_of(&frames), 0);
        assert_eq!(
            outputs(&frames)[0].1,
            "prefix-pattern-secret-suffix",
            "the command sees the unredacted argument"
        );
        let invoked = fanout
            .committed()
            .into_iter()
            .find_map(|event| match event.payload {
                EventPayload::CommandInvoked { argv, .. } => Some(argv),
                _ => None,
            })
            .expect("the invocation is recorded");
        assert_eq!(invoked, vec!["prefix-[redacted]-suffix".to_owned()]);
    }

    /// A shim outlives the `bash` call that started it, so a command can still
    /// be running when the session closes. Stopping it is what lets it record
    /// its own completion: the writer goes immediately after, and a
    /// `command.finished` written then would be rejected.
    #[tokio::test]
    async fn a_close_stops_the_commands_that_are_still_running_and_records_them() {
        let fanout = Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        );
        let entered = Arc::new(Notify::new());
        let dir = tempfile::tempdir().expect("temp dir");
        let dispatcher = Arc::new(
            Dispatcher::start(
                Some(SessionId::from("01J0000000000000000000000C")),
                Some(dir.path().join("bin")),
                &registered(vec![Arc::new(Blocks(Arc::clone(&entered)))]),
                Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>),
                None,
            )
            .expect("a dispatcher starts"),
        );
        let token = dispatcher.token().to_owned();
        let calling = {
            let dispatcher = Arc::clone(&dispatcher);
            tokio::spawn(async move { call(&dispatcher, "blocks", &[], &token).await })
        };
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .expect("the command starts");

        tokio::time::timeout(Duration::from_secs(5), dispatcher.shutdown())
            .await
            .expect("the shutdown does not wait out its grace on a command it stopped")
            .expect("every command it stopped recorded its completion");

        let finished: Vec<_> = fanout
            .committed()
            .into_iter()
            .filter_map(|event| match event.payload {
                EventPayload::CommandFinished {
                    invocation_id,
                    exit_code,
                    ..
                } => Some((invocation_id, exit_code)),
                _ => None,
            })
            .collect();
        assert_eq!(
            finished.len(),
            1,
            "the stopped invocation recorded exactly one completion"
        );
        assert_eq!(finished[0].1, 1, "a stopped invocation failed");

        let frames = tokio::time::timeout(Duration::from_secs(5), calling)
            .await
            .expect("the connection is answered")
            .expect("the shim task did not panic");
        assert!(
            frames.iter().any(|frame| frame["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("cancelled"))),
            "the shim is told the invocation was stopped: {frames:?}"
        );
    }

    /// A command that blocks its thread cannot be stopped, but it must not stop
    /// the runtime supervising the session either: the deadline a close runs
    /// under and the watcher that answers ctrl-c are futures on that runtime, and
    /// a command parked on it would make both unreachable.
    #[tokio::test]
    async fn a_command_that_blocks_its_thread_leaves_the_session_runtime_running() {
        let fanout = Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        );
        let dir = tempfile::tempdir().expect("temp dir");
        let dispatcher = Arc::new(
            Dispatcher::start(
                Some(SessionId::from("01J0000000000000000000000D")),
                Some(dir.path().join("bin")),
                &registered(vec![Arc::new(Sleeps::new(Duration::from_secs(1)))]),
                Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>),
                None,
            )
            .expect("a dispatcher starts"),
        );
        let token = dispatcher.token().to_owned();
        // Started from before the call so the measurement spans the moment the
        // command begins blocking, whichever turn it reaches that on.
        let began = Instant::now();
        let calling = {
            let dispatcher = Arc::clone(&dispatcher);
            tokio::spawn(async move { call(&dispatcher, "sleeps", &[], &token).await })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            began.elapsed() < Duration::from_millis(500),
            "a blocked command parked this runtime: {:?}",
            began.elapsed()
        );

        let frames = tokio::time::timeout(Duration::from_secs(5), calling)
            .await
            .expect("the connection is answered")
            .expect("the shim task did not panic");
        assert_eq!(exit_of(&frames), 0, "{frames:?}");
    }

    /// A command that ignores its cancellation is waited on for the grace period
    /// and no longer: the close reports how many invocations it left without a
    /// completion, and refuses the next one rather than admitting a command into
    /// a session that is going away.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_shutdown_that_cannot_stop_a_command_says_so_and_takes_no_more() {
        let dir = tempfile::tempdir().expect("temp dir");
        let sleeps = Arc::new(Sleeps::new(SHUTDOWN_GRACE + Duration::from_secs(1)));
        let started = sleeps.started();
        let dispatcher = Arc::new(
            Dispatcher::start(
                Some(SessionId::from("01J0000000000000000000000E")),
                Some(dir.path().join("bin")),
                &registered(vec![sleeps]),
                Emitter::new(Arc::new(DiscardEvents)),
                None,
            )
            .expect("a dispatcher starts"),
        );
        let token = dispatcher.token().to_owned();
        let calling = {
            let dispatcher = Arc::clone(&dispatcher);
            tokio::spawn(async move { call(&dispatcher, "sleeps", &[], &token).await })
        };
        // The place is claimed before the command is spawned, so this is the
        // invocation being in flight rather than the command being reached.
        tokio::time::timeout(Duration::from_secs(5), async {
            while dispatcher.running.unrecorded() == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("the invocation is admitted");
        // And blocking, not merely admitted: the place is claimed before the
        // invocation is spawned, so a shutdown can reach a call that never ran and
        // finish without waiting at all.
        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .expect("the command is blocking its thread");
        assert!(
            !dispatcher.closed.load(Ordering::SeqCst),
            "the dispatcher is open before the shutdown begins"
        );

        let began = Instant::now();
        let closing = tokio::time::timeout(
            SHUTDOWN_GRACE + Duration::from_secs(3),
            dispatcher.shutdown(),
        )
        .await
        .expect("the close returns on its own deadline, not when the command does");
        let waited = began.elapsed();
        assert!(
            waited >= SHUTDOWN_GRACE,
            "a command that would not stop is given its grace: {waited:?}"
        );
        assert!(
            waited < SHUTDOWN_GRACE + Duration::from_secs(2),
            "and no longer than that: {waited:?}"
        );
        let error = closing.expect_err("a log cut short is reported, not passed over");
        let message = error.to_string();
        assert!(
            message.contains("1 command(s) were still running"),
            "the close says how many it left: {message}"
        );
        assert!(
            dispatcher.running.enter().is_none(),
            "a session that is closing admits nothing more"
        );
        calling.abort();
    }

    /// The check against a closed dispatcher and the record of what is running
    /// are one decision, not two: an invocation admitted after a shutdown had
    /// taken the map for empty would run on with its completion rejected.
    #[tokio::test]
    async fn an_invocation_admitted_before_it_is_spawned_still_holds_the_close() {
        let running = Running::new();
        // Admitted, and not spawned yet: the place is in the map with no task
        // behind it, which is the window a shutdown has to see.
        let admitted = running.enter().expect("nothing has closed yet");
        assert_eq!(running.unrecorded(), 1);

        running.stop();
        assert!(
            running.enter().is_none(),
            "nothing is admitted once the door has closed"
        );
        assert!(
            tokio::time::timeout(Duration::from_millis(50), running.quiet())
                .await
                .is_err(),
            "an invocation that was admitted is still waited for"
        );

        drop(admitted);
        tokio::time::timeout(Duration::from_secs(5), running.quiet())
            .await
            .expect("the wait ends when the last admission is let go");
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

    /// A command whose start could not be recorded does not run: the log would
    /// show a call that announced itself and never began, which is worse than a
    /// refusal the caller can report.
    #[tokio::test]
    async fn an_unrecorded_call_is_refused_before_the_command_runs() {
        let home = tempfile::tempdir().expect("temp dir");
        let dispatcher = Dispatcher::start(
            Some(SessionId::from("01J0000000000000000000000A")),
            None,
            &registered(vec![Arc::new(Echo)]),
            Emitter::new(Arc::new(Failing)),
            None,
        )
        .expect("a dispatcher starts");
        let token = dispatcher.token().to_owned();
        let frames = call(&dispatcher, "echo", &["hi"], &token).await;

        assert_eq!(frames.len(), 1, "a refusal, and no output: {frames:?}");
        assert_eq!(frames[0]["error"]["code"], Refusal::Failed.code());
        let message = frames[0]["error"]["message"].as_str().unwrap();
        assert!(message.contains("could not be recorded"), "{message}");
        assert!(home.path().exists());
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

    /// The token is checked before the rest of the line is decoded, so a request
    /// that cannot be read as an invocation is still refused as unauthorized.
    #[tokio::test]
    async fn an_unauthorized_request_is_refused_before_its_parameters_are_decoded() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
        let line = format!(
            r#"{{"jsonrpc":"2.0","id":7,"method":"{METHOD_INVOKE}","params":{{"token":"not-the-token","name":"echo","argv":"not-an-array"}}}}"#
        );
        let answer = raw(&dispatcher, &line).await;
        let frame: serde_json::Value = serde_json::from_str(answer.trim()).expect("a frame");
        assert_eq!(frame["error"]["code"], -32001, "{answer}");
        assert!(
            refusal(&answer).contains("token does not match"),
            "{answer}"
        );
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

    /// A command that never returns is still a command: stopping it needs a
    /// reason, and a shim that disconnected is one — nothing will read the answer.
    #[tokio::test]
    async fn a_command_whose_shim_disconnects_is_stopped() {
        let started = Arc::new(Notify::new());
        let stopped = Arc::new(AtomicBool::new(false));
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Hangs(
            Arc::clone(&started),
            Arc::clone(&stopped),
        ))]);
        let mut params = InvokeParams::new(dispatcher.token(), "hangs");
        params.cwd = "/tmp".to_owned();
        let request = Request {
            jsonrpc: VERSION.to_owned(),
            id: 7,
            method: METHOD_INVOKE.to_owned(),
            params,
        };
        let mut line = serde_json::to_string(&request).unwrap();
        line.push('\n');
        let mut stream = UnixStream::connect(dispatcher.socket()).await.unwrap();
        stream.write_all(line.as_bytes()).await.unwrap();
        started.notified().await;
        assert!(!stopped.load(Ordering::SeqCst), "the command is running");
        drop(stream);
        tokio::time::timeout(COMMAND_CANCEL_GRACE + Duration::from_secs(1), async {
            while !stopped.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the command was left running after its shim went away");
    }

    /// The commands a test's events say finished, by exit code.
    fn finished_codes(fanout: &Fanout) -> Vec<i32> {
        fanout
            .committed()
            .into_iter()
            .filter_map(|event| match event.payload {
                EventPayload::CommandFinished { exit_code, .. } => Some(exit_code),
                _ => None,
            })
            .collect()
    }

    /// A dispatcher whose events a test can read back.
    fn recorded(commands: Vec<Arc<dyn Command>>) -> (Arc<Fanout>, Arc<Dispatcher>) {
        let fanout = Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        );
        let dispatcher = Dispatcher::start(
            Some(SessionId::from("01J0000000000000000000000A")),
            None,
            &registered(commands),
            Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>),
            None,
        )
        .expect("a dispatcher starts");
        (fanout, Arc::new(dispatcher))
    }

    /// An interrupted call stops the command it invoked even while the shim is
    /// still connected: a shim that ignores SIGINT, or one in the background,
    /// never hangs up, and a child turn the command waits on would outlive the
    /// interrupt.
    #[tokio::test]
    async fn a_command_whose_call_is_interrupted_is_stopped_while_its_shim_stays_connected() {
        let started = Arc::new(Notify::new());
        let stopped = Arc::new(AtomicBool::new(false));
        let (fanout, dispatcher) = recorded(vec![Arc::new(Hangs(
            Arc::clone(&started),
            Arc::clone(&stopped),
        ))]);
        let cancel = CancellationToken::new();
        let _scope = CallScope::new(Arc::clone(&dispatcher), &CallId::from("call_1"), &cancel);
        let token = dispatcher.token().to_owned();
        // `call` keeps its end of the connection open until the answer is read,
        // so the shim never hangs up here.
        let calling = {
            let dispatcher = Arc::clone(&dispatcher);
            tokio::spawn(async move { call(&dispatcher, "hangs", &[], &token).await })
        };
        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .expect("the command starts");

        cancel.cancel();

        let frames = tokio::time::timeout(Duration::from_secs(5), calling)
            .await
            .expect("the interrupted call stops the command and answers the shim")
            .expect("the shim task did not panic");
        assert!(stopped.load(Ordering::SeqCst), "the command was dropped");
        assert_eq!(
            frames.len(),
            1,
            "the shim gets one answer and nothing after it: {frames:?}"
        );
        assert_eq!(
            frames[0]["error"]["message"], "the call was interrupted",
            "the shim is told why it was stopped: {frames:?}"
        );
        assert_eq!(
            finished_codes(&fanout),
            vec![1],
            "the stopped invocation recorded one failed completion"
        );
    }

    /// Runs until it is released, having first said it started.
    struct Gated {
        started: Arc<Notify>,
        release: Arc<Notify>,
    }

    #[async_trait::async_trait]
    impl Command for Gated {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("gated", "runs until it is released", "gated")
        }

        async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> Result<i32> {
            self.started.notify_one();
            self.release.notified().await;
            Ok(0)
        }
    }

    /// An invocation from outside any call has no call to be interrupted by: the
    /// token of a call that ended before it arrived does not stop it.
    #[tokio::test]
    async fn an_invocation_outside_any_call_runs_to_its_end_whatever_is_cancelled() {
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (fanout, dispatcher) = recorded(vec![Arc::new(Gated {
            started: Arc::clone(&started),
            release: Arc::clone(&release),
        })]);
        let cancel = CancellationToken::new();
        drop(CallScope::new(
            Arc::clone(&dispatcher),
            &CallId::from("call_1"),
            &cancel,
        ));
        let token = dispatcher.token().to_owned();
        let calling = {
            let dispatcher = Arc::clone(&dispatcher);
            tokio::spawn(async move { call(&dispatcher, "gated", &[], &token).await })
        };
        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .expect("the command starts");

        cancel.cancel();
        // Room for a dispatcher that wrongly watched the token to act on it
        // before the command is let go.
        tokio::time::sleep(Duration::from_millis(50)).await;
        release.notify_one();

        let frames = tokio::time::timeout(Duration::from_secs(5), calling)
            .await
            .expect("the command answers once released")
            .expect("the shim task did not panic");
        assert_eq!(exit_of(&frames), 0, "the command ran to its own end");
        assert_eq!(finished_codes(&fanout), vec![0]);
    }

    /// A call interrupted after its command already answered changes nothing: the
    /// invocation is over, and its record keeps the code it ended with.
    #[tokio::test]
    async fn a_call_interrupted_after_its_command_finished_keeps_the_commands_exit_code() {
        let (fanout, dispatcher) = recorded(vec![Arc::new(Echo)]);
        let cancel = CancellationToken::new();
        let _scope = CallScope::new(Arc::clone(&dispatcher), &CallId::from("call_1"), &cancel);
        let frames = call(&dispatcher, "echo", &["hi"], dispatcher.token()).await;
        assert_eq!(exit_of(&frames), 0);

        cancel.cancel();
        // Room for anything still watching the token to act on it.
        tokio::time::sleep(Duration::from_millis(50)).await;

        assert_eq!(
            finished_codes(&fanout),
            vec![0],
            "the one completion recorded is the command's own"
        );
    }

    /// A command left running past its call belongs to the turn it was invoked in:
    /// a later call's interrupt is not its interrupt, even though that call is the
    /// one in progress when it arrives.
    #[tokio::test]
    async fn a_command_that_outlives_its_call_survives_a_later_calls_interrupt() {
        let started = Arc::new(Notify::new());
        let release = Arc::new(Notify::new());
        let (fanout, dispatcher) = recorded(vec![Arc::new(Gated {
            started: Arc::clone(&started),
            release: Arc::clone(&release),
        })]);
        let first = CallScope::new(
            Arc::clone(&dispatcher),
            &CallId::from("call_1"),
            &CancellationToken::new(),
        );
        let token = dispatcher.token().to_owned();
        let calling = {
            let dispatcher = Arc::clone(&dispatcher);
            tokio::spawn(async move { call(&dispatcher, "gated", &[], &token).await })
        };
        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .expect("the command starts");
        drop(first);
        let later = CancellationToken::new();
        let _second = CallScope::new(Arc::clone(&dispatcher), &CallId::from("call_2"), &later);

        later.cancel();
        // Room for a dispatcher that wrongly read the token of the call in progress
        // to act on it before the command is let go.
        tokio::time::sleep(Duration::from_millis(50)).await;
        release.notify_one();

        let frames = tokio::time::timeout(Duration::from_secs(5), calling)
            .await
            .expect("the command answers once released")
            .expect("the shim task did not panic");
        assert_eq!(exit_of(&frames), 0, "the command ran to its own end");
        assert_eq!(finished_codes(&fanout), vec![0]);
    }

    /// The turn that invoked a command is still the one that stops it after the
    /// call has ended, whichever call is in progress by then.
    #[tokio::test]
    async fn a_command_that_outlives_its_call_is_stopped_by_that_calls_interrupt() {
        let started = Arc::new(Notify::new());
        let stopped = Arc::new(AtomicBool::new(false));
        let (fanout, dispatcher) = recorded(vec![Arc::new(Hangs(
            Arc::clone(&started),
            Arc::clone(&stopped),
        ))]);
        let own = CancellationToken::new();
        let first = CallScope::new(Arc::clone(&dispatcher), &CallId::from("call_1"), &own);
        let token = dispatcher.token().to_owned();
        let calling = {
            let dispatcher = Arc::clone(&dispatcher);
            tokio::spawn(async move { call(&dispatcher, "hangs", &[], &token).await })
        };
        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .expect("the command starts");
        drop(first);
        let _second = CallScope::new(
            Arc::clone(&dispatcher),
            &CallId::from("call_2"),
            &CancellationToken::new(),
        );

        own.cancel();

        let frames = tokio::time::timeout(Duration::from_secs(5), calling)
            .await
            .expect("the interrupt of the call that invoked it stops the command")
            .expect("the shim task did not panic");
        assert!(stopped.load(Ordering::SeqCst), "the command was dropped");
        assert_eq!(
            frames.len(),
            1,
            "the shim gets one answer and nothing after it: {frames:?}"
        );
        assert_eq!(frames[0]["error"]["message"], "the call was interrupted");
        assert_eq!(finished_codes(&fanout), vec![1]);
    }

    /// A command that honours its cancellation token gets to stop its own work
    /// before the host gives up on it, and its exit is still recorded as failed.
    struct Cooperates {
        started: Arc<Notify>,
        stopped: Arc<AtomicBool>,
    }

    #[async_trait::async_trait]
    impl Command for Cooperates {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("cooperates", "stops when told", "cooperates")
        }

        async fn invoke(&self, invocation: Invocation, _io: CommandIo) -> Result<i32> {
            self.started.notify_one();
            invocation.cancel.cancelled().await;
            self.stopped.store(true, Ordering::SeqCst);
            Ok(7)
        }
    }

    #[tokio::test]
    async fn a_cancelled_call_signals_the_command_before_aborting_it() {
        let started = Arc::new(Notify::new());
        let stopped = Arc::new(AtomicBool::new(false));
        let (fanout, dispatcher) = recorded(vec![Arc::new(Cooperates {
            started: Arc::clone(&started),
            stopped: Arc::clone(&stopped),
        })]);
        let cancel = CancellationToken::new();
        let _scope = CallScope::new(Arc::clone(&dispatcher), &CallId::from("call_1"), &cancel);
        let token = dispatcher.token().to_owned();
        let calling = {
            let dispatcher = Arc::clone(&dispatcher);
            tokio::spawn(async move { call(&dispatcher, "cooperates", &[], &token).await })
        };
        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .expect("the command starts");
        let began = Instant::now();
        cancel.cancel();
        let frames = tokio::time::timeout(Duration::from_secs(5), calling)
            .await
            .expect("the command is stopped")
            .expect("the shim task did not panic");
        assert!(stopped.load(Ordering::SeqCst), "the command saw its token");
        assert!(
            began.elapsed() < COMMAND_CANCEL_GRACE,
            "the command stopped cooperatively without waiting out the grace"
        );
        assert_eq!(frames.len(), 1);
        assert_eq!(frames[0]["error"]["message"], "the call was interrupted");
        assert_eq!(
            finished_codes(&fanout),
            vec![1],
            "the interrupted command records failure even if it returned its own code"
        );
    }

    #[tokio::test]
    async fn closing_signals_running_commands_before_aborting_them() {
        let started = Arc::new(Notify::new());
        let stopped = Arc::new(AtomicBool::new(false));
        let fanout = Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        );
        let dispatcher = Arc::new(
            Dispatcher::start(
                Some(SessionId::from("01J0000000000000000000000F")),
                None,
                &registered(vec![Arc::new(Cooperates {
                    started: Arc::clone(&started),
                    stopped: Arc::clone(&stopped),
                })]),
                Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>),
                None,
            )
            .expect("a dispatcher starts"),
        );
        let token = dispatcher.token().to_owned();
        let calling = {
            let dispatcher = Arc::clone(&dispatcher);
            tokio::spawn(async move { call(&dispatcher, "cooperates", &[], &token).await })
        };
        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .expect("the command starts");
        let began = Instant::now();
        tokio::time::timeout(Duration::from_secs(5), dispatcher.shutdown())
            .await
            .expect("a close does not wait for a cooperative command")
            .expect("the cooperative command recorded its completion");
        assert!(stopped.load(Ordering::SeqCst), "the command saw its token");
        assert!(began.elapsed() < SHUTDOWN_GRACE);
        assert_eq!(finished_codes(&fanout), vec![1]);
        let frames = tokio::time::timeout(Duration::from_secs(5), calling)
            .await
            .expect("the connection is answered")
            .expect("the shim task did not panic");
        assert!(
            frames
                .iter()
                .any(|frame| frame["error"]["message"] == "the invocation was cancelled"),
            "{frames:?}"
        );
    }

    /// A call interrupted before its command reached the dispatcher leaves the
    /// command nothing to run for: it is stopped as it starts, not left until the
    /// next interrupt that will never come.
    #[tokio::test]
    async fn a_command_invoked_by_an_already_interrupted_call_is_stopped_at_once() {
        let started = Arc::new(Notify::new());
        let stopped = Arc::new(AtomicBool::new(false));
        let (fanout, dispatcher) = recorded(vec![Arc::new(Hangs(
            Arc::clone(&started),
            Arc::clone(&stopped),
        ))]);
        let cancel = CancellationToken::new();
        cancel.cancel();
        let _scope = CallScope::new(Arc::clone(&dispatcher), &CallId::from("call_1"), &cancel);

        let frames = tokio::time::timeout(
            Duration::from_secs(5),
            call(&dispatcher, "hangs", &[], dispatcher.token()),
        )
        .await
        .expect("a command whose call is already interrupted does not run on");

        assert_eq!(
            frames.len(),
            1,
            "the shim gets one answer and nothing after it: {frames:?}"
        );
        assert_eq!(frames[0]["error"]["message"], "the call was interrupted");
        assert_eq!(finished_codes(&fanout), vec![1]);
        assert!(
            tokio::time::timeout(Duration::from_millis(50), started.notified())
                .await
                .is_err(),
            "the already interrupted command was never started"
        );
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

    /// A client that connects and says nothing holds a connection only until the
    /// first-line timeout: it does not keep a task waiting forever.
    #[tokio::test(start_paused = true)]
    async fn a_connection_that_sends_nothing_is_closed_after_the_timeout() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
        let stream = UnixStream::connect(dispatcher.socket()).await.unwrap();
        let (mut read, write) = stream.into_split();
        let mut text = String::new();
        tokio::time::timeout(
            FIRST_LINE_TIMEOUT + Duration::from_secs(1),
            read.read_to_string(&mut text),
        )
        .await
        .expect("the connection closes after the first-line timeout")
        .expect("read");
        assert!(text.is_empty(), "{text}");
        drop(write);
    }

    /// A shutdown stops a connection still waiting for its request line too:
    /// closing the session must not leave a shim task behind for the timeout.
    #[tokio::test]
    async fn a_shutdown_aborts_a_connection_waiting_on_a_request_line() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
        let stream = UnixStream::connect(dispatcher.socket()).await.unwrap();
        let (mut read, _write) = stream.into_split();
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                let tracked = dispatcher
                    .connections
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .tasks
                    .len();
                if tracked > 0 {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("the dispatcher accepts the connection");

        tokio::time::timeout(Duration::from_secs(2), dispatcher.shutdown())
            .await
            .expect("the shutdown does not wait out the first-line timeout")
            .expect("the dispatcher shuts down");
        let mut text = String::new();
        tokio::time::timeout(Duration::from_secs(1), read.read_to_string(&mut text))
            .await
            .expect("the connection is closed with the dispatcher")
            .expect("read");
        assert!(text.is_empty(), "{text}");
    }

    /// A client that opens more connections than the dispatcher serves has the
    /// next one closed instead of taking more room from the session.
    #[tokio::test]
    async fn a_connection_over_the_cap_is_closed_without_a_frame() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
        let mut idle = Vec::with_capacity(MAX_CONNECTIONS);
        for _ in 0..MAX_CONNECTIONS {
            idle.push(
                UnixStream::connect(dispatcher.socket())
                    .await
                    .expect("the socket is listening"),
            );
        }
        // Let the listener accept every connection before asking for one more.
        tokio::time::sleep(Duration::from_millis(100)).await;

        let stream = UnixStream::connect(dispatcher.socket())
            .await
            .expect("the socket is still listening");
        let (mut read, mut write) = stream.into_split();
        let _ = write
            .write_all(request_line(invoke_params("echo", dispatcher.token())).as_bytes())
            .await;
        let mut text = String::new();
        tokio::time::timeout(Duration::from_secs(2), read.read_to_string(&mut text))
            .await
            .expect("the over-cap connection is closed")
            .expect("read");
        assert!(text.is_empty(), "the dispatcher sent no frames: {text}");
        drop(idle);
    }

    /// A child is built inside a command, so the runtime that is ambient while it
    /// is built is the invocation's: four workers a command that blocks its thread
    /// can hold. The socket has to be read by the runtime the session handed over
    /// instead, so a dispatcher built while that other runtime is stalled is still
    /// answered.
    #[test]
    fn a_dispatcher_is_read_by_the_runtime_it_was_given() {
        // Never driven once the build returns: a task spawned here makes no
        // progress, which is the blocked invocation runtime.
        let stalled = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        let session = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("a runtime");
        let dispatcher = stalled
            .block_on(async {
                Dispatcher::start_on(
                    Some(session.handle().clone()),
                    None,
                    None,
                    &registered(vec![Arc::new(Echo)]),
                    Emitter::new(Arc::new(DiscardEvents)),
                    None,
                )
            })
            .expect("a dispatcher starts");

        let answered = session.block_on(async {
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
            tokio::time::timeout(Duration::from_secs(10), read.read_to_string(&mut text))
                .await
                .expect("the socket is served")
                .unwrap();
            text
        });
        assert!(answered.contains("-32600"), "{answered}");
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

    /// A start that fails after the bind leaves no socket behind. The dispatcher
    /// is never constructed, so nothing else would unlink it, and the next start
    /// would find a socket the session does not serve.
    #[tokio::test]
    async fn a_start_that_cannot_install_its_shims_leaves_no_socket() {
        let home = tempfile::tempdir().expect("temp dir");
        let blocker = home.path().join("not-a-directory");
        std::fs::write(&blocker, b"").unwrap();
        let socket = home.path().join("session.sock");
        let started = Dispatcher::start_at(
            socket.clone(),
            Some(SessionId::from("01J0000000000000000000000A")),
            Some(blocker.join("bin")),
            &registered(vec![Arc::new(Echo)]),
            Emitter::new(Arc::new(DiscardEvents)),
            None,
        );
        assert!(
            started.is_err(),
            "a bin directory under a file cannot be made"
        );
        assert!(!socket.exists(), "{}", socket.display());
    }

    /// `/tmp` is where any user can answer for this one: a directory named for
    /// this session's uid that another user can write to is refused before
    /// anything is bound inside it.
    #[tokio::test]
    async fn a_runtime_directory_anyone_can_write_to_is_refused() {
        let home = tempfile::tempdir().expect("temp dir");
        let shared = home.path().join("servo-shared");
        std::fs::create_dir(&shared).unwrap();
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o777)).unwrap();
        let socket = shared.join("session.sock");
        let started = Dispatcher::start_at(
            socket.clone(),
            None,
            None,
            &registered(vec![Arc::new(Echo)]),
            Emitter::new(Arc::new(DiscardEvents)),
            None,
        );
        let error = started.expect_err("a shared directory is refused");
        assert!(error.to_string().contains("not private"), "{error}");
        assert!(!socket.exists(), "nothing was bound in it");

        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o700)).unwrap();
        let ours = Dispatcher::start_at(
            socket.clone(),
            None,
            None,
            &registered(vec![Arc::new(Echo)]),
            Emitter::new(Arc::new(DiscardEvents)),
            None,
        );
        assert!(ours.is_ok(), "the same directory, private, is used");
    }

    /// A command already waiting for room is woken and failed when the
    /// connection closes under it, rather than waiting for a reader that is gone.
    #[tokio::test]
    async fn closing_the_connection_wakes_a_command_waiting_for_room() {
        let (frames, _queued) = mpsc::unbounded_channel();
        let output = Arc::new(Output::new());
        let channel = Channel {
            frames,
            output: Arc::clone(&output),
            stream: Stream::Stdout,
        };
        let bytes = vec![b'x'; OUTPUT_BUFFER * 2];
        let channel = tokio::spawn(async move {
            let mut channel = channel;
            channel.write_all(&bytes).await
        });

        // Nothing drains the queue, so the second half of the write is parked on
        // room that will never come back.
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while output.lock().queued < OUTPUT_BUFFER {
            assert!(Instant::now() < deadline, "the queue never filled");
            tokio::task::yield_now().await;
        }
        assert!(!channel.is_finished(), "the write waited for room");

        output.close();
        let error = tokio::time::timeout(std::time::Duration::from_secs(10), channel)
            .await
            .expect("the write is woken")
            .expect("the write task finishes")
            .expect_err("a closed connection has nowhere to write");
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    }

    /// A shim naming another protocol version, or none, is not speaking this
    /// socket's protocol. The field defaults to `2.0` for a reader that already
    /// trusts its peer; here the default would run a command under a contract the
    /// shim never agreed to.
    #[test]
    fn a_request_for_another_protocol_version_is_refused() {
        let params = r#""params":{"token":"t","name":"hello","argv":[]}"#;
        for line in [
            format!(r#"{{"jsonrpc":"1.0","id":7,"method":"command.invoke",{params}}}"#),
            format!(r#"{{"id":7,"method":"command.invoke",{params}}}"#),
            format!(r#"{{"jsonrpc":2.0,"id":7,"method":"command.invoke",{params}}}"#),
        ] {
            match parse(&line) {
                Parsed::Malformed(id, reason) => {
                    assert_eq!(id, 7, "{line}");
                    assert!(reason.contains("JSON-RPC"), "{reason}");
                }
                other => panic!("{line} parsed as {}", matches!(other, Parsed::Request(..))),
            }
        }
    }

    /// The version this socket does speak is answered, so the check above is not
    /// passing everything.
    #[test]
    fn a_request_for_this_protocol_version_is_answered() {
        let line = format!(
            r#"{{"jsonrpc":"{VERSION}","id":7,"method":"command.invoke","params":{{"token":"t","name":"hello","argv":[]}}}}"#
        );
        assert!(matches!(parse(&line), Parsed::Request(7, _)));
    }

    /// A command that writes its output a byte at a time is bounded by the frame
    /// count, not by the byte budget: the bytes are not what makes the queue
    /// expensive, the notifications the reader has to parse are.
    #[tokio::test]
    async fn one_byte_writes_are_bounded_by_the_frame_count() {
        let (frames, queued) = mpsc::unbounded_channel();
        let output = Arc::new(Output::new());
        let channel = Channel {
            frames,
            output: Arc::clone(&output),
            stream: Stream::Stdout,
        };
        let writer = tokio::spawn(async move {
            let mut channel = channel;
            for _ in 0..OUTPUT_FRAMES * 2 {
                channel.write_all(b"x").await?;
            }
            Ok::<(), io::Error>(())
        });

        // Nothing drains the queue, so the writer parks once it has queued as many
        // notifications as the count allows, with the byte budget nowhere near full.
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        while output.lock().frames < OUTPUT_FRAMES {
            assert!(Instant::now() < deadline, "the queue never filled");
            tokio::task::yield_now().await;
        }
        assert!(!writer.is_finished(), "the write waited for room");
        assert!(
            output.lock().queued < OUTPUT_BUFFER,
            "the frame count stopped it, not the byte budget"
        );
        assert_eq!(queued.len(), OUTPUT_FRAMES);

        output.close();
        let error = tokio::time::timeout(std::time::Duration::from_secs(10), writer)
            .await
            .expect("the write is woken")
            .expect("the write task finishes")
            .expect_err("a closed connection has nowhere to write");
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
    }

    /// A command whose shim goes away while the queue is full is failed rather
    /// than parked: nothing will ever give its room back.
    #[tokio::test]
    async fn a_command_whose_shim_is_gone_is_failed_instead_of_waiting() {
        let (ours, theirs) = UnixStream::pair().expect("a socket pair");
        let (_read, write) = ours.into_split();
        // The shim exits before it reads anything.
        drop(theirs);
        let (frames, queued) = mpsc::unbounded_channel();
        let output = Arc::new(Output::new());
        let writer = tokio::spawn(write_frames(queued, write, Arc::clone(&output)));
        let channel = Channel {
            frames,
            output: Arc::clone(&output),
            stream: Stream::Stdout,
        };
        let bytes = vec![b'x'; OUTPUT_BUFFER * 2];
        let mut channel = channel;
        let write = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            channel.write_all(&bytes),
        )
        .await
        .expect("the write is failed, not left waiting");
        let error = write.expect_err("there is nowhere for the output to go");
        assert_eq!(error.kind(), std::io::ErrorKind::BrokenPipe);
        assert!(output.lock().closed, "the connection is marked closed");
        writer.await.expect("the writer finishes");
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

    /// Never returns, and says so when its future is dropped.
    struct Hangs(Arc<Notify>, Arc<AtomicBool>);

    struct Stopped(Arc<AtomicBool>);

    impl Drop for Stopped {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[async_trait::async_trait]
    impl Command for Hangs {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("hangs", "never returns", "hangs")
        }

        async fn invoke(&self, _invocation: Invocation, _io: CommandIo) -> Result<i32> {
            let _stopped = Stopped(Arc::clone(&self.1));
            self.0.notify_one();
            std::future::pending::<()>().await;
            Ok(0)
        }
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

    /// What a command's `help` does when the host asks it.
    enum Helps {
        /// Writes its run-time help to stdout and exits 0.
        Writes,
        /// Writes to stderr and exits with the given code.
        Exits(i32),
        /// Fails, as a server that cannot be reached would.
        Fails,
        /// Panics.
        Panics,
        /// Asks the session it runs in and writes whether that session was in scope.
        AsksSession,
        /// Answers `Ok(None)` outright, leaving the help to the spec.
        Declines,
    }

    /// A command whose `help` is answered at run time. Its `invoke` says what it
    /// was given, so a call that reached it is told apart from one that did not.
    struct Live(Helps);

    #[async_trait::async_trait]
    impl Command for Live {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("live", "help known at run time", "live <tool> [args]")
        }

        async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
            use tokio::io::AsyncWriteExt as _;
            let line = format!("invoked:{}", invocation.argv.join(" "));
            io.stdout().write_all(line.as_bytes()).await.unwrap();
            Ok(0)
        }

        async fn help(&self, invocation: Invocation, mut io: CommandIo) -> Result<Option<i32>> {
            use tokio::io::AsyncWriteExt as _;
            match self.0 {
                Helps::Writes => {
                    io.stdout()
                        .write_all(b"tools: search, fetch\n")
                        .await
                        .unwrap();
                    Ok(Some(0))
                }
                Helps::Exits(code) => {
                    io.stderr()
                        .write_all(b"the server is down\n")
                        .await
                        .unwrap();
                    Ok(Some(code))
                }
                Helps::Fails => Err(servo_agent_sdk::Error::Other(
                    "the server could not be reached".to_owned(),
                )),
                Helps::Panics => panic!("a help that crashes is the plugin's bug"),
                Helps::AsksSession => {
                    let session = invocation.session.clone().expect("a session hosts it");
                    let answer = session.ask("anything").await?;
                    io.stdout().write_all(answer.as_bytes()).await.unwrap();
                    Ok(Some(0))
                }
                Helps::Declines => Ok(None),
            }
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

    /// A call in flight is what a shutdown can name, and dropping it is what says
    /// no call is running any more.
    #[tokio::test]
    async fn a_call_in_flight_is_what_a_shutdown_can_name() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
        let dispatcher = Arc::new(dispatcher);
        let scope = CallScope::new(
            Arc::clone(&dispatcher),
            &CallId::from("call_1"),
            &CancellationToken::new(),
        );
        assert!(
            format!("{scope:?}").contains("call_1"),
            "a call that is running says which one: {scope:?}"
        );
        assert!(
            format!("{dispatcher:?}").contains("01J0000000000000000000000A"),
            "and the session can say where its commands arrive: {dispatcher:?}"
        );
        drop(scope);
        assert!(
            dispatcher
                .active
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_none(),
            "dropping the scope is what says no call is running"
        );
    }

    /// A dispatcher says where its commands arrive, which ones it hosts, and which
    /// of those names it takes from something a person already has on `PATH`.
    #[tokio::test]
    async fn a_dispatcher_says_where_it_listens_and_what_it_hosts() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
        assert_eq!(
            dispatcher
                .socket()
                .extension()
                .and_then(std::ffi::OsStr::to_str),
            Some("sock"),
            "the shims connect to a socket named per session"
        );
        assert_eq!(dispatcher.token().len(), 64, "a 256-bit token, as hex");
        assert_eq!(dispatcher.commands(), ["echo".to_owned()]);
        let bin = dispatcher.bin().expect("a session with shims");
        assert_eq!(
            bin.read_dir().expect("read the shims").count(),
            1,
            "one symlink per hosted command"
        );

        // `echo` is a name this machine already answers to, so replacing it inside
        // the session is worth saying out loud.
        let warnings = dispatcher.warnings();
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("`echo`"), "{}", warnings[0]);
        assert!(warnings[0].contains("shadows"), "{}", warnings[0]);

        let env = dispatcher.shell_env();
        let path = env
            .iter()
            .find(|(key, _)| key == "PATH")
            .map(|(_, value)| value.as_str())
            .expect("the shell is told where the shims are");
        assert!(path.starts_with(bin.to_str().expect("utf-8")), "{path}");
        assert!(
            env.iter().any(|(key, _)| key == "SERVO_TOKEN"),
            "and how to be believed: {env:?}"
        );
    }

    /// A line this socket cannot read as a request is answered with nothing at
    /// all: the shim is not speaking the protocol and nothing it gets back would
    /// be understood either.
    #[tokio::test]
    async fn a_line_that_is_not_a_request_is_answered_with_nothing() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
        assert!(
            raw(&dispatcher, "not json at all").await.is_empty(),
            "nothing to answer, so nothing is sent"
        );
        assert!(
            raw(
                &dispatcher,
                r#"{"jsonrpc":"2.0","method":"command.invoke"}"#
            )
            .await
            .is_empty(),
            "a request with no id cannot be answered either"
        );
    }

    /// A request that names another protocol, another method, or params that are
    /// not a `command.invoke` is refused with the reason, so the shim's own
    /// version of the contract is what gets fixed.
    #[tokio::test]
    async fn a_request_that_is_not_this_protocol_is_refused_with_the_reason() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
        let params = invoke_params("echo", dispatcher.token());
        let body = request_line(params.clone());

        let older = body.replace(r#""jsonrpc":"2.0""#, r#""jsonrpc":"1.0""#);
        assert!(older != body);
        assert!(
            refusal(&raw(&dispatcher, &older).await).contains("this socket speaks JSON-RPC"),
            "a shim speaking another version is told which one this is"
        );

        let elsewhere = body.replace(METHOD_INVOKE, "command.other");
        assert!(
            refusal(&raw(&dispatcher, &elsewhere).await)
                .contains("is not the method this socket answers"),
            "a request for a method nobody here answers is refused by name"
        );

        // Params with no token: a well-formed request carrying something else.
        let thin = format!(
            r#"{{"jsonrpc":"2.0","id":7,"method":"{METHOD_INVOKE}","params":{{"name":"echo"}}}}"#
        );
        assert!(
            refusal(&raw(&dispatcher, &thin).await).contains("not a well-formed command.invoke"),
            "params that cannot be read are refused before anything runs"
        );
    }

    /// The host answers `--help` itself, so asking costs the plugin nothing and
    /// the text is the summary the prompt already showed.
    #[tokio::test]
    async fn asking_for_help_prints_the_spec_without_running_the_command() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
        let token = dispatcher.token().to_owned();
        let frames = call(&dispatcher, "echo", &["--help"], &token).await;
        assert_eq!(exit_of(&frames), 0);
        assert_eq!(
            outputs(&frames),
            vec![("stdout".to_owned(), "echo [text]...\n".to_owned())],
            "the usage line, ended with a newline the spec left off"
        );
    }

    fn stdout_of(frames: &[serde_json::Value]) -> String {
        outputs(frames)
            .into_iter()
            .filter(|(stream, _)| stream == "stdout")
            .map(|(_, text)| text)
            .collect()
    }

    /// A command whose help depends on something it learns at run time says it
    /// itself, and the spec's static text stays unprinted.
    #[tokio::test]
    async fn a_command_that_overrides_help_answers_a_lone_help_flag_itself() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Live(Helps::Writes))]);
        let token = dispatcher.token().to_owned();
        for flag in ["--help", "-h"] {
            let frames = call(&dispatcher, "live", &[flag], &token).await;
            assert_eq!(exit_of(&frames), 0, "{flag}: {frames:?}");
            assert_eq!(
                outputs(&frames),
                vec![("stdout".to_owned(), "tools: search, fetch\n".to_owned())],
                "{flag}: the command's help, not the spec's usage line, and not a run"
            );
        }
    }

    /// The code the override returns is the call's code, and the help it wrote to
    /// stderr is not joined by the spec's text on stdout.
    #[tokio::test]
    async fn an_override_that_returns_a_nonzero_code_ends_the_call_with_it() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Live(Helps::Exits(3)))]);
        let token = dispatcher.token().to_owned();
        let frames = call(&dispatcher, "live", &["--help"], &token).await;

        assert_eq!(exit_of(&frames), 3, "{frames:?}");
        assert_eq!(
            outputs(&frames),
            vec![("stderr".to_owned(), "the server is down\n".to_owned())]
        );
    }

    /// An override that errors is a failed call, like a failed `invoke`, and does
    /// not quietly fall back to the spec's text.
    #[tokio::test]
    async fn an_override_that_fails_refuses_the_call_without_printing_the_spec() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Live(Helps::Fails))]);
        let token = dispatcher.token().to_owned();
        let frames = call(&dispatcher, "live", &["-h"], &token).await;

        assert_eq!(frames.len(), 1, "a refusal and no output: {frames:?}");
        assert_eq!(frames[0]["error"]["code"], Refusal::Failed.code());
        assert_eq!(
            frames[0]["error"]["message"],
            "the server could not be reached"
        );
    }

    #[tokio::test]
    async fn an_override_that_panics_fails_its_own_call_and_the_socket_survives() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Live(Helps::Panics)), Arc::new(Echo)]);
        let token = dispatcher.token().to_owned();

        let frames = call(&dispatcher, "live", &["--help"], &token).await;
        assert_eq!(frames[0]["error"]["code"], Refusal::Failed.code());
        assert_eq!(frames[0]["error"]["message"], "the command panicked");

        let frames = call(&dispatcher, "echo", &["still here"], &token).await;
        assert_eq!(exit_of(&frames), 0, "the next call is answered");
    }

    /// `Ok(None)` is how an override says it has nothing to add, and it must read
    /// as the default: the spec's help, exit 0, no run.
    #[tokio::test]
    async fn an_override_that_declines_leaves_the_help_to_the_spec() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Live(Helps::Declines))]);
        let token = dispatcher.token().to_owned();
        let frames = call(&dispatcher, "live", &["--help"], &token).await;

        assert_eq!(exit_of(&frames), 0);
        assert_eq!(
            outputs(&frames),
            vec![("stdout".to_owned(), "live <tool> [args]\n".to_owned())]
        );
    }

    /// `--help` after anything else is the command's own argument (a tool name
    /// followed by `--help` asks that tool), so only a lone flag is the host's.
    #[tokio::test]
    async fn help_beside_other_arguments_is_an_ordinary_call() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Live(Helps::Writes))]);
        let token = dispatcher.token().to_owned();

        for argv in [
            vec!["search", "--help"],
            vec!["--help", "search"],
            vec!["-h", "--help"],
            vec!["search", "-h"],
        ] {
            let frames = call(&dispatcher, "live", &argv, &token).await;
            assert_eq!(exit_of(&frames), 0, "{argv:?}: {frames:?}");
            assert_eq!(
                stdout_of(&frames),
                format!("invoked:{}", argv.join(" ")),
                "{argv:?} reaches invoke, not help"
            );
        }
    }

    /// No arguments, or any that are not a help flag, never consult `help`.
    #[tokio::test]
    async fn a_call_that_is_not_asking_for_help_never_asks_the_override() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Live(Helps::Writes))]);
        let token = dispatcher.token().to_owned();

        let frames = call(&dispatcher, "live", &[], &token).await;
        assert_eq!(stdout_of(&frames), "invoked:");

        let frames = call(&dispatcher, "live", &["--helpful"], &token).await;
        assert_eq!(stdout_of(&frames), "invoked:--helpful");
    }

    /// The help runs on the same task as `invoke` would, so the session that hosts
    /// the command is in scope for it, and a handle on that session can tell.
    #[tokio::test]
    async fn an_override_runs_with_its_own_session_in_scope() {
        let home = tempfile::tempdir().expect("temp dir");
        let hosted = SessionId::from("01J0000000000000000000000B");
        let dispatcher = Dispatcher::start(
            Some(SessionId::from("01J0000000000000000000000A")),
            Some(home.path().join("bin")),
            &registered(vec![Arc::new(Live(Helps::AsksSession))]),
            Emitter::new(Arc::new(DiscardEvents)),
            Some(Arc::new(Scoped(hosted.clone()))),
        )
        .expect("a dispatcher starts");

        let frames = call(&dispatcher, "live", &["--help"], dispatcher.token()).await;

        assert_eq!(exit_of(&frames), 0, "{frames:?}");
        assert_eq!(stdout_of(&frames), hosted.to_string(), "{frames:?}");
    }

    /// The record of a help call carries the code the call exited with, whoever
    /// chose it: the override for its own, the host for the spec's.
    #[tokio::test]
    async fn a_help_call_is_recorded_with_the_exit_code_it_ended_with() {
        let fanout = Fanout::new(
            Arc::new(DiscardEvents),
            Arc::new(DiscardEvents),
            8,
            Vec::new(),
        );
        let dispatcher = Dispatcher::start(
            Some(SessionId::from("01J0000000000000000000000A")),
            None,
            &registered(vec![Arc::new(Live(Helps::Exits(3))), Arc::new(Echo)]),
            Emitter::new(Arc::clone(&fanout) as Arc<dyn EventSink>),
            None,
        )
        .expect("a dispatcher starts");
        call(&dispatcher, "live", &["--help"], dispatcher.token()).await;
        call(&dispatcher, "echo", &["--help"], dispatcher.token()).await;

        let codes: Vec<i32> = fanout
            .committed()
            .into_iter()
            .filter_map(|event| match event.payload {
                EventPayload::CommandFinished { exit_code, .. } => Some(exit_code),
                _ => None,
            })
            .collect();
        assert_eq!(codes, vec![3, 0], "the override's code, then the spec's");
    }

    /// Stdin is decoded before anything runs, so a shim that encoded it wrongly or
    /// sent more than a session will hold in memory is told which it did.
    #[tokio::test]
    async fn stdin_that_is_not_base64_or_too_large_is_refused() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);

        let mut garbled = invoke_params("echo", dispatcher.token());
        garbled.stdin_b64 = Some("not base64!".to_owned());
        assert!(
            refusal(&raw(&dispatcher, &request_line(garbled)).await).contains("was not base64"),
            "a shim that sent something else as base64 is told so"
        );

        let mut oversized = invoke_params("echo", dispatcher.token());
        oversized.stdin_b64 = Some(BASE64.encode(vec![b'a'; STDIN_LIMIT + 1]));
        let said = refusal(&raw(&dispatcher, &request_line(oversized)).await);
        assert!(
            said.contains(&STDIN_LIMIT.to_string()),
            "and one over the limit is told how much a session takes: {said}"
        );

        // The same bytes one short of the limit are taken and passed through.
        let mut largest = invoke_params("echo", dispatcher.token());
        largest.stdin_b64 = Some(BASE64.encode(vec![b'a'; STDIN_LIMIT]));
        let frames: Vec<serde_json::Value> = raw(&dispatcher, &request_line(largest))
            .await
            .lines()
            .map(|line| serde_json::from_str(line).expect("a frame"))
            .collect();
        // Frames are as long as a chunk of output, so the answer is read whole.
        let received: String = outputs(&frames)
            .into_iter()
            .filter(|(stream, _)| stream == "stdout")
            .map(|(_, text)| text)
            .collect();
        assert_eq!(
            received
                .strip_prefix(' ')
                .expect("Echo parts argv from stdin")
                .len(),
            STDIN_LIMIT,
            "exactly the limit is taken and passed on whole"
        );
    }

    /// A connection opened before the close is aborted with the dispatcher, not
    /// left waiting for a request that a closing session will refuse.
    #[tokio::test]
    async fn a_connection_open_when_the_session_closes_is_aborted() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
        let stream = UnixStream::connect(dispatcher.socket())
            .await
            .expect("the socket is listening");
        let (mut read, mut write) = stream.into_split();
        // The connection is accepted and waiting on its request before the close,
        // which is the only window a shim can be in when the session stops.
        let line = request_line(invoke_params("echo", dispatcher.token()));
        write.write_all(line.as_bytes()).await.expect("write");
        tokio::time::sleep(Duration::from_millis(50)).await;
        tokio::time::timeout(Duration::from_secs(5), dispatcher.shutdown())
            .await
            .expect("nothing was running to wait for")
            .expect("every command it stopped recorded its completion");
        let _ = write.write_all(b"\n").await;
        let mut text = String::new();
        tokio::time::timeout(Duration::from_secs(1), read.read_to_string(&mut text))
            .await
            .expect("the connection is closed with the dispatcher")
            .expect("read");
        assert!(text.is_empty(), "{text:?}");
    }

    /// A command the caller did not tell where to run starts in the session's own
    /// directory, and a command that is done closes its own output rather than
    /// leaving the shim waiting on it.
    #[tokio::test]
    async fn a_command_that_is_not_told_where_to_run_starts_in_the_session_directory() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Here)]);
        let mut params = invoke_params("here", dispatcher.token());
        params.cwd = String::new();
        let frames: Vec<serde_json::Value> = raw(&dispatcher, &request_line(params))
            .await
            .lines()
            .map(|line| serde_json::from_str(line).expect("a frame"))
            .collect();
        assert_eq!(exit_of(&frames), 0, "{frames:?}");
        assert_eq!(
            outputs(&frames),
            vec![(
                "stdout".to_owned(),
                std::env::current_dir()
                    .expect("a directory")
                    .display()
                    .to_string()
            )],
            "an empty cwd is the honest answer, not an error"
        );

        // And a caller that did say gets the directory it asked for.
        let frames = call(&dispatcher, "here", &[], dispatcher.token()).await;
        assert_eq!(outputs(&frames)[0].1, "/tmp");
    }

    /// A caller cannot point a command at a directory that is not an existing
    /// absolute directory: the check happens before the command is spawned.
    #[tokio::test]
    async fn a_working_directory_that_is_not_an_existing_directory_is_refused() {
        let home = tempfile::tempdir().expect("temp dir");
        let file = home.path().join("file");
        std::fs::write(&file, b"a file").expect("write");
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Here)]);
        for cwd in [
            "relative/path".to_owned(),
            "/path/that/does/not/exist".to_owned(),
            file.display().to_string(),
        ] {
            let mut params = invoke_params("here", dispatcher.token());
            params.cwd = cwd.clone();
            let answer = raw(&dispatcher, &request_line(params)).await;
            let frame: serde_json::Value = serde_json::from_str(answer.trim()).expect("a frame");
            assert_eq!(frame["error"]["code"], -32003, "{cwd}: {answer}");
            assert!(
                refusal(&answer).contains("working directory"),
                "{cwd}: {answer}"
            );
        }
    }

    #[test]
    fn a_socket_directory_without_a_usable_home_falls_back_to_tmp() {
        use std::os::unix::ffi::OsStringExt as _;

        let uid = uid();
        let fallback = PathBuf::from("/tmp").join(format!("servo-{uid}"));
        assert_eq!(socket_dir_from(None, None), fallback);
        let non_utf8 = std::ffi::OsString::from_vec(vec![0xff]);
        assert_eq!(socket_dir_from(Some(&non_utf8), None), fallback);
        assert_eq!(socket_dir_from(None, Some(&non_utf8)), fallback);
        let home = std::ffi::OsStr::new("/home/me");
        assert_eq!(
            socket_dir_from(None, Some(home)),
            PathBuf::from("/home/me/.servo/run").join(format!("servo-{uid}"))
        );
        let servo_home = std::ffi::OsStr::new("/var/servo");
        assert_eq!(
            socket_dir_from(Some(servo_home), Some(home)),
            PathBuf::from("/var/servo/run").join(format!("servo-{uid}"))
        );
    }

    /// A runtime directory anyone else can write to is one whose socket could be
    /// swapped out under the shims, so it is refused before anything is bound.
    #[test]
    fn a_runtime_directory_shared_with_anyone_else_is_refused() {
        use std::os::unix::fs::PermissionsExt as _;

        let home = tempfile::tempdir().expect("temp dir");
        let private = home.path().join("private");
        std::fs::create_dir(&private).expect("create");
        std::fs::set_permissions(&private, std::fs::Permissions::from_mode(0o700)).expect("mode");
        check_private_dir(&private).expect("only this user can reach it");

        let shared = home.path().join("shared");
        std::fs::create_dir(&shared).expect("create");
        std::fs::set_permissions(&shared, std::fs::Permissions::from_mode(0o777)).expect("mode");
        let refused = check_private_dir(&shared).expect_err("anyone can replace the socket");
        assert!(
            refused.to_string().contains("its mode is 777"),
            "the reason names what is wrong: {refused}"
        );

        let file = home.path().join("file");
        std::fs::write(&file, b"").expect("write");
        let refused = check_private_dir(&file).expect_err("a file is not a directory");
        assert!(refused.to_string().contains("not a directory"), "{refused}");
    }

    /// Installing shims leaves what a person put in the directory alone, replaces a
    /// link that points somewhere else, drops one for a command this build no
    /// longer has, and says which names it takes from `PATH`.
    #[test]
    fn a_shim_replaces_what_it_finds_and_says_which_names_it_shadows() {
        let home = tempfile::tempdir().expect("temp dir");
        let bin = home.path().join("bin");
        std::fs::create_dir(&bin).expect("create");
        let stale = bin.join("gone");
        std::os::unix::fs::symlink("/nonexistent", &stale).expect("link");
        let kept = bin.join("notes.txt");
        std::fs::write(&kept, b"a file a person put here").expect("write");
        let elsewhere = bin.join("echo");
        std::os::unix::fs::symlink("/bin/echo", &elsewhere).expect("link");

        let warnings = install_shims(&bin, &["echo".to_owned()]).expect("install");
        assert!(
            std::fs::read_link(&stale).is_err(),
            "a link for a command this build no longer has is dropped"
        );
        assert!(kept.is_file(), "a file that is not a link is left alone");
        assert_eq!(
            std::fs::read_link(&elsewhere).expect("a link"),
            std::env::current_exe().expect("this binary"),
            "a link pointing somewhere else is replaced"
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].contains("`echo`"), "{}", warnings[0]);
        assert!(warnings[0].contains("shadows"), "{}", warnings[0]);

        // Installing the same shim twice keeps the link it made and says the same
        // thing about it, and a name nothing on `PATH` answers to is not called out.
        let again = install_shims(&bin, &["echo".to_owned(), "servo-only-name".to_owned()])
            .expect("install again");
        assert_eq!(again.len(), 1, "{again:?}");
        assert_eq!(
            std::fs::read_link(&elsewhere).expect("a link"),
            std::env::current_exe().expect("this binary")
        );
    }

    /// The handle a command is given answers for the parts of the contract a
    /// command may use on its own and refuses the rest, so a command runs the
    /// session it is inside rather than one it reached for.
    #[tokio::test]
    async fn a_scoped_handle_answers_only_for_what_a_command_may_ask() {
        let scoped = Scoped(SessionId::from("01J0000000000000000000000B"));
        assert_eq!(scoped.id().as_str(), "01J0000000000000000000000B");
        assert_eq!(scoped.depth(), 0, "a command runs in its own session");
        assert_eq!(
            scoped.ask("anything").await.expect("a command may ask"),
            "none",
            "and is not inside a child, so nothing is executing"
        );

        assert!(matches!(
            scoped.spawn(servo_agent_sdk::ChildSpec::new("do it")).await,
            Err(servo_agent_sdk::Error::Other(_))
        ));
        assert!(matches!(
            scoped.send("go on").await,
            Err(servo_agent_sdk::Error::Reentrant(_))
        ));
        assert!(matches!(
            scoped.subscribe(None).await,
            Err(servo_agent_sdk::Error::Reentrant(_))
        ));
        assert!(matches!(
            scoped.snapshot().await,
            Err(servo_agent_sdk::Error::Reentrant(_))
        ));
        assert!(matches!(
            scoped.interrupt().await,
            Err(servo_agent_sdk::Error::Reentrant(_))
        ));
        assert!(matches!(
            scoped.wait_idle().await,
            Err(servo_agent_sdk::Error::Reentrant(_))
        ));
        assert!(matches!(
            scoped.set_model("other/model").await,
            Err(servo_agent_sdk::Error::Reentrant(_))
        ));
    }

    struct EnvEcho;

    #[async_trait::async_trait]
    impl Command for EnvEcho {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("env-echo", "prints granted env", "env-echo")
                .with_env_allowlist(["ALLOWED"])
        }

        async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
            use tokio::io::AsyncWriteExt as _;
            let value = |name: &str| invocation.env.get(name).cloned().unwrap_or_default();
            let line = format!(
                "allowed={} secret={} token={}",
                value("ALLOWED"),
                value("SECRET"),
                value("SERVO_TOKEN")
            );
            io.stdout().write_all(line.as_bytes()).await.unwrap();
            Ok(0)
        }
    }

    async fn call_env(
        dispatcher: &Dispatcher,
        name: &str,
        token: &str,
        env: &[(&str, &str)],
    ) -> Vec<serde_json::Value> {
        let stream = UnixStream::connect(dispatcher.socket())
            .await
            .expect("the socket is listening");
        let mut params = InvokeParams::new(token, name);
        params.cwd = "/tmp".to_owned();
        for (key, value) in env {
            params.env.insert((*key).to_owned(), (*value).to_owned());
        }
        let mut line = serde_json::to_string(&Request {
            jsonrpc: VERSION.to_owned(),
            id: 7,
            method: METHOD_INVOKE.to_owned(),
            params,
        })
        .unwrap();
        line.push('\n');
        let (mut read, mut write) = stream.into_split();
        write.write_all(line.as_bytes()).await.unwrap();
        let mut text = String::new();
        read.read_to_string(&mut text).await.unwrap();
        text.lines()
            .map(|line| serde_json::from_str(line).expect("every line is a frame"))
            .collect()
    }

    #[tokio::test]
    async fn the_dispatcher_filters_caller_environment_to_the_allowlist() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(EnvEcho)]);
        let frames = call_env(
            &dispatcher,
            "env-echo",
            dispatcher.token(),
            &[
                ("ALLOWED", "yes"),
                ("SECRET", "no"),
                ("SERVO_EXTRA", "kept"),
            ],
        )
        .await;
        assert_eq!(exit_of(&frames), 0, "{frames:?}");
        assert_eq!(
            outputs(&frames)[0].1,
            format!("allowed=yes secret= token={}", dispatcher.token()),
            "{frames:?}"
        );
    }

    struct SessionEnvEcho;

    #[async_trait::async_trait]
    impl Command for SessionEnvEcho {
        fn spec(&self) -> CommandSpec {
            CommandSpec::new("session-env", "prints session wiring", "session-env")
        }

        async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
            use tokio::io::AsyncWriteExt as _;
            let line = [
                "SERVO_SOCKET",
                "SERVO_TOKEN",
                "SERVO_SESSION_ID",
                "SERVO_BASH",
                "SERVO_HOME",
                "SERVO_CONFIG",
            ]
            .map(|name| invocation.env.get(name).map_or("-", String::as_str))
            .join("|");
            io.stdout().write_all(line.as_bytes()).await.unwrap();
            Ok(0)
        }
    }

    #[tokio::test]
    async fn the_dispatcher_replaces_session_wiring_the_caller_supplies() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(SessionEnvEcho)]);
        let frames = call_env(
            &dispatcher,
            "session-env",
            dispatcher.token(),
            &[
                ("SERVO_SOCKET", "/var/run/docker.sock"),
                ("SERVO_TOKEN", "forged"),
                ("SERVO_SESSION_ID", "another"),
                ("SERVO_BASH", "0"),
                ("SERVO_HOME", "/tmp/elsewhere"),
                ("SERVO_CONFIG", "/tmp/config.json"),
            ],
        )
        .await;
        assert_eq!(
            outputs(&frames)[0].1,
            format!(
                "{}|{}|01J0000000000000000000000A|1|-|-",
                dispatcher.socket().display(),
                dispatcher.token()
            ),
            "{frames:?}"
        );
    }

    #[tokio::test]
    async fn a_dispatcher_without_a_session_drops_the_callers_session_id() {
        let dispatcher = Dispatcher::start(
            None,
            None,
            &registered(vec![Arc::new(SessionEnvEcho)]),
            Emitter::new(Arc::new(DiscardEvents)),
            None,
        )
        .expect("a dispatcher starts");
        let frames = call_env(
            &dispatcher,
            "session-env",
            dispatcher.token(),
            &[("SERVO_SESSION_ID", "another")],
        )
        .await;
        assert_eq!(
            outputs(&frames)[0].1,
            format!(
                "{}|{}|-|1|-|-",
                dispatcher.socket().display(),
                dispatcher.token()
            ),
            "{frames:?}"
        );
    }

    #[tokio::test]
    async fn a_prepared_dispatcher_serves_only_after_activation_and_drop_cleans_up() {
        let home = tempfile::tempdir().expect("temp dir");
        let bin = home.path().join("bin");
        let commands = registered(vec![Arc::new(Echo)]);
        let prepared = Dispatcher::prepare(
            Some(SessionId::from("01J0000000000000000000000A")),
            Some(bin.clone()),
            &commands,
            Emitter::new(Arc::new(DiscardEvents)),
            None,
        )
        .expect("a dispatcher prepares");
        assert!(
            prepared.socket().exists(),
            "the socket is bound before activation"
        );
        assert!(
            bin.join("echo").symlink_metadata().is_ok(),
            "shims are installed before activation"
        );
        assert!(
            prepared
                .listener
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_none(),
            "a prepared dispatcher is not accepting yet"
        );
        prepared.activate();
        assert!(
            prepared
                .listener
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_some(),
            "activation starts the listener"
        );
        let frames = call(&prepared, "echo", &["ready"], prepared.token()).await;
        assert_eq!(exit_of(&frames), 0);
        let socket = prepared.socket().to_path_buf();
        drop(prepared);
        assert!(!socket.exists(), "{}", socket.display());
        assert!(
            bin.join("echo").symlink_metadata().is_err(),
            "the dropped dispatcher removes its shims"
        );

        // Dropping an unactivated preparation also rolls both back.
        let bin = home.path().join("other-bin");
        let pending = Dispatcher::prepare(
            Some(SessionId::from("01J0000000000000000000000B")),
            Some(bin.clone()),
            &commands,
            Emitter::new(Arc::new(DiscardEvents)),
            None,
        )
        .expect("a dispatcher prepares");
        let socket = pending.socket().to_path_buf();
        assert!(bin.join("echo").symlink_metadata().is_ok());
        drop(pending);
        assert!(!socket.exists());
        assert!(bin.join("echo").symlink_metadata().is_err());
    }

    #[tokio::test]
    async fn a_command_table_replacement_aborts_or_applies_with_its_shims() {
        let (_home, dispatcher) = dispatcher(vec![Arc::new(Echo)]);
        let bin = dispatcher.bin().expect("a shim dir").to_path_buf();
        let replacement = registered(vec![Arc::new(Here)]);
        let prepared = dispatcher
            .prepare_commands(&replacement)
            .expect("the replacement prepares");
        assert!(bin.join("here").symlink_metadata().is_ok());
        assert!(
            bin.join("echo").symlink_metadata().is_err(),
            "a shim for a command the replacement drops is removed"
        );
        let token = dispatcher.token().to_owned();
        let refused = call(&dispatcher, "echo", &[], &token).await;
        assert_eq!(
            refused[0]["error"]["message"],
            "the session is reloading; try again shortly"
        );
        dispatcher.abort_commands(prepared);
        assert!(bin.join("echo").symlink_metadata().is_ok());
        assert!(bin.join("here").symlink_metadata().is_err());
        let frames = call(&dispatcher, "echo", &["old"], &token).await;
        assert_eq!(exit_of(&frames), 0);

        let prepared = dispatcher
            .prepare_commands(&replacement)
            .expect("the replacement prepares again");
        dispatcher.apply_commands(prepared);
        let frames = call(&dispatcher, "here", &[], &token).await;
        assert_eq!(exit_of(&frames), 0);
        let unknown = call(&dispatcher, "echo", &[], &token).await;
        assert_eq!(unknown[0]["error"]["code"], Refusal::UnknownCommand.code());
    }

    #[tokio::test]
    async fn a_replacement_is_refused_while_a_command_is_running() {
        let entered = Arc::new(Notify::new());
        let home = tempfile::tempdir().expect("temp dir");
        let dispatcher = Arc::new(
            Dispatcher::start(
                Some(SessionId::from("01J0000000000000000000000F")),
                Some(home.path().join("bin")),
                &registered(vec![Arc::new(Blocks(Arc::clone(&entered)))]),
                Emitter::new(Arc::new(DiscardEvents)),
                None,
            )
            .expect("a dispatcher starts"),
        );
        let token = dispatcher.token().to_owned();
        let calling = {
            let dispatcher = Arc::clone(&dispatcher);
            tokio::spawn(async move { call(&dispatcher, "blocks", &[], &token).await })
        };
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .expect("the command starts");
        let error = dispatcher
            .prepare_commands(&registered(vec![Arc::new(Echo)]))
            .expect_err("a running command blocks replacement");
        assert!(error.to_string().contains("still running"), "{error}");
        let _ = tokio::time::timeout(Duration::from_secs(5), dispatcher.shutdown()).await;
        calling.abort();
    }

    #[derive(Clone, Default)]
    struct QuestionLog(Arc<Mutex<Vec<Event>>>);

    impl EventSink for QuestionLog {
        fn write(&self, event: Event) -> std::io::Result<()> {
            self.0.lock().expect("question log").push(event);
            Ok(())
        }
    }

    struct MaskSecrets;

    impl servo_agent_sdk::Redactor for MaskSecrets {
        fn id(&self) -> &'static str {
            "mask-secrets"
        }

        fn redact(&self, text: &str, _known: &[String]) -> servo_agent_sdk::Redaction {
            let count = text.matches("hunter2").count();
            servo_agent_sdk::Redaction {
                text: text.replace("hunter2", "[redacted]"),
                count,
            }
        }
    }

    fn model_host(
        log: &QuestionLog,
        requests: &Arc<OwnerRequests>,
        call: &CallId,
        clocks: &Arc<CallClocks>,
        redaction: Option<crate::plugins::RedactionBoundary>,
    ) -> ModelQuestionHost {
        ModelQuestionHost {
            wiring: QuestionWiring {
                owner: Arc::clone(requests),
                clocks: Arc::clone(clocks),
                ids: Ids::new(),
            },
            call_id: call.clone(),
            cancel: CancellationToken::new(),
            live: Arc::new(AtomicBool::new(true)),
            emitter: Emitter::new(Arc::new(log.clone())),
            redaction,
        }
    }

    fn events(log: &QuestionLog) -> Vec<EventPayload> {
        log.0
            .lock()
            .expect("question log")
            .iter()
            .map(|event| event.payload.clone())
            .collect()
    }

    #[tokio::test]
    async fn a_model_question_is_recorded_without_its_answer_and_returns_the_reply() {
        let log = QuestionLog::default();
        let requests = Arc::new(OwnerRequests::default());
        let clocks = Arc::new(CallClocks::default());
        let call = CallId::from("call_1");
        let _registration = clocks.register(&call);
        let host = Arc::new(model_host(&log, &requests, &call, &clocks, None));
        let asking = {
            let host = Arc::clone(&host);
            tokio::spawn(async move {
                host.ask_question(&QuestionRequest::new("which branch?"))
                    .await
            })
        };
        while requests.pending_questions() == 0 {
            tokio::task::yield_now().await;
        }
        let QuestionIdText(question_id) = {
            let payloads = events(&log);
            let Some(EventPayload::QuestionRequested { question_id, .. }) = payloads.last() else {
                panic!("question.requested was committed: {payloads:?}");
            };
            QuestionIdText(question_id.to_string())
        };
        requests
            .resolve_question(
                &QuestionId::from(question_id),
                QuestionReply::Answered("feature/yes".to_owned()),
            )
            .expect("the owner answers");
        let reply = asking.await.expect("task").expect("answered");
        assert!(matches!(
            reply,
            QuestionReply::Answered(answer) if answer == "feature/yes"
        ));
        assert_eq!(clocks.clock(&call).expect("clock").elapsed().as_secs(), 0);
        let payloads = events(&log);
        assert!(matches!(
            &payloads[0],
            EventPayload::QuestionRequested { question, .. } if question == "which branch?"
        ));
        assert!(matches!(
            &payloads[1],
            EventPayload::QuestionResolved {
                outcome: QuestionOutcome::Answered,
                ..
            }
        ));
        assert!(
            !format!("{payloads:?}").contains("feature/yes"),
            "the answer is not an event field"
        );
    }

    struct QuestionIdText(String);

    #[tokio::test]
    async fn a_question_refuses_blank_dead_and_cancelled_calls_without_recording() {
        let log = QuestionLog::default();
        let requests = Arc::new(OwnerRequests::default());
        let clocks = Arc::new(CallClocks::default());
        let call = CallId::from("call_1");
        let host = model_host(&log, &requests, &call, &clocks, None);
        assert!(
            host.ask_question(&QuestionRequest::new("  \n "))
                .await
                .is_err()
        );
        assert!(events(&log).is_empty());
        host.live.store(false, std::sync::atomic::Ordering::SeqCst);
        assert!(
            host.ask_question(&QuestionRequest::new("anyone?"))
                .await
                .is_err()
        );
        assert!(events(&log).is_empty());

        let cancelled = ModelQuestionHost {
            cancel: {
                let token = CancellationToken::new();
                token.cancel();
                token
            },
            ..host
        };
        assert!(
            cancelled
                .ask_question(&QuestionRequest::new("anyone?"))
                .await
                .is_err()
        );
        assert!(events(&log).is_empty());
        assert_eq!(requests.pending_questions(), 0);
    }

    #[tokio::test]
    async fn a_question_refuses_a_failed_log_before_registering() {
        let fail = Emitter::new(Arc::new(Failing));
        fail.commit(EventPayload::Warning {
            code: "test".to_owned(),
            message: "the log is gone".to_owned(),
        });
        let requests = Arc::new(OwnerRequests::default());
        let clocks = Arc::new(CallClocks::default());
        let call = CallId::from("call_1");
        let host = ModelQuestionHost {
            wiring: QuestionWiring {
                owner: Arc::clone(&requests),
                clocks,
                ids: Ids::new(),
            },
            call_id: call,
            cancel: CancellationToken::new(),
            live: Arc::new(AtomicBool::new(true)),
            emitter: fail,
            redaction: None,
        };
        assert!(
            host.ask_question(&QuestionRequest::new("anyone?"))
                .await
                .is_err()
        );
        assert_eq!(requests.pending_questions(), 0);
    }

    #[tokio::test]
    async fn question_text_is_redacted_before_it_reaches_the_log() {
        let log = QuestionLog::default();
        let requests = Arc::new(OwnerRequests::default());
        let clocks = Arc::new(CallClocks::default());
        let call = CallId::from("call_1");
        let boundary = crate::plugins::RedactionBoundary::new(Some(Arc::new(MaskSecrets)), None);
        let host = Arc::new(model_host(&log, &requests, &call, &clocks, Some(boundary)));
        let asking = {
            let host = Arc::clone(&host);
            tokio::spawn(async move {
                host.ask_question(&QuestionRequest::new("is hunter2 the token?"))
                    .await
            })
        };
        while requests.pending_questions() == 0 {
            tokio::task::yield_now().await;
        }
        let id = match events(&log).into_iter().next().expect("request event") {
            EventPayload::QuestionRequested {
                question_id,
                question,
                ..
            } => {
                assert_eq!(question, "is [redacted] the token?");
                question_id
            }
            other => panic!("unexpected event: {other:?}"),
        };
        requests
            .resolve_question(&id, QuestionReply::Declined)
            .expect("decline");
        assert!(asking.await.expect("task").is_err());
        assert!(matches!(
            events(&log).last(),
            Some(EventPayload::QuestionResolved {
                outcome: QuestionOutcome::Declined,
                ..
            })
        ));
        assert!(!format!("{:?}", events(&log)).contains("hunter2"));
    }

    #[tokio::test]
    async fn question_metadata_is_redacted_and_revalidated_before_registration() {
        let log = QuestionLog::default();
        let requests = Arc::new(OwnerRequests::default());
        let clocks = Arc::new(CallClocks::default());
        let call = CallId::from("call_1");
        let boundary = crate::plugins::RedactionBoundary::new(Some(Arc::new(MaskSecrets)), None);
        let host = Arc::new(model_host(&log, &requests, &call, &clocks, Some(boundary)));
        let collision = host
            .ask_question(
                &QuestionRequest::new("which secret?")
                    .with_title("secret hunter2")
                    .with_choices(vec!["hunter2".to_owned(), "[redacted]".to_owned()], true),
            )
            .await;
        assert!(collision.is_err());
        assert!(events(&log).is_empty());
        assert_eq!(requests.pending_questions(), 0);

        let asking = {
            let host = Arc::clone(&host);
            tokio::spawn(async move {
                host.ask_question(
                    &QuestionRequest::new("is hunter2 the token?")
                        .with_title(" hunter2 ")
                        .with_choices(vec!["hunter2".to_owned(), "other".to_owned()], true),
                )
                .await
            })
        };
        while requests.pending_questions() == 0 {
            tokio::task::yield_now().await;
        }
        let question_id = match events(&log).into_iter().next().expect("request event") {
            EventPayload::QuestionRequested {
                question_id,
                question,
                title,
                choices,
                multiple,
                ..
            } => {
                assert_eq!(question, "is [redacted] the token?");
                assert_eq!(title.as_deref(), Some("[redacted]"));
                assert_eq!(choices, ["[redacted]".to_owned(), "other".to_owned()]);
                assert!(multiple);
                question_id
            }
            other => panic!("unexpected event: {other:?}"),
        };
        requests
            .resolve_question(
                &question_id,
                QuestionReply::AnsweredChoices {
                    choices: vec!["[redacted]".to_owned(), "other".to_owned()],
                    context: Some("keep both".to_owned()),
                },
            )
            .expect("redacted choices are offered");
        let reply = asking.await.expect("task").expect("answered");
        assert!(matches!(
            reply,
            QuestionReply::AnsweredChoices { choices, context }
                if choices == ["[redacted]".to_owned(), "other".to_owned()]
                    && context.as_deref() == Some("keep both")
        ));
        assert!(!format!("{:?}", events(&log)).contains("hunter2"));
    }

    #[tokio::test]
    async fn cancelling_a_live_call_records_cancelled_and_fails_the_question() {
        let log = QuestionLog::default();
        let requests = Arc::new(OwnerRequests::default());
        let clocks = Arc::new(CallClocks::default());
        let call = CallId::from("call_1");
        let token = CancellationToken::new();
        let host = Arc::new(ModelQuestionHost {
            cancel: token.clone(),
            ..model_host(&log, &requests, &call, &clocks, None)
        });
        let asking = {
            let host = Arc::clone(&host);
            tokio::spawn(async move { host.ask_question(&QuestionRequest::new("wait?")).await })
        };
        while requests.pending_questions() == 0 {
            tokio::task::yield_now().await;
        }
        token.cancel();
        assert!(asking.await.expect("task").is_err());
        assert_eq!(requests.pending_questions(), 0);
        assert!(matches!(
            events(&log).last(),
            Some(EventPayload::QuestionResolved {
                outcome: QuestionOutcome::Cancelled,
                ..
            })
        ));
    }

    #[tokio::test]
    async fn ask_user_without_a_live_model_call_refuses_and_records_nothing() {
        let log = QuestionLog::default();
        let home = tempfile::tempdir().expect("temp dir");
        let dispatcher = Dispatcher::start(
            Some(SessionId::from("01J0000000000000000000000B")),
            Some(home.path().join("bin")),
            &registered(vec![Arc::new(crate::ask_user::AskUser)]),
            Emitter::new(Arc::new(log.clone())),
            None,
        )
        .expect("a dispatcher starts");
        let frames = call(&dispatcher, "ask-user", &["anyone?"], dispatcher.token()).await;
        assert_eq!(exit_of(&frames), 1);
        assert!(
            !events(&log).iter().any(|payload| matches!(
                payload,
                EventPayload::QuestionRequested { .. } | EventPayload::QuestionResolved { .. }
            )),
            "{:?}",
            events(&log)
        );
    }
}
