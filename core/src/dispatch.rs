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

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use servo_agent_sdk::protocol::is_invisible;
use servo_agent_sdk::{
    Asked, AskingAgent, CallId, CommittedPayload, EmptyResult, Error, FileRule, InvocationId,
    InvokeParams, InvokeResult, METHOD_INVOKE, METHOD_OUTPUT, METHOD_SECRET_RESOLVED,
    METHOD_SESSION_RENAME, Notification, OUTPUT_CHUNK, OutputParams, QuestionHost, QuestionId,
    QuestionOutcome, QuestionReply, QuestionRequest, REQUEST_LIMIT, Refusal, RenameParams,
    RenameResult, Request, Response, Result as SdkResult, RpcError, STDIN_LIMIT,
    SecretResolvedParams, SessionId, Stream, VERSION, Warning, joined,
};
use servo_agent_sdk::{
    CallTimeout, Command, CommandIo, CommandSpec, Invocation, RegisteredCommand, SessionOps,
    TimeoutPaused,
};
use subtle::ConstantTimeEq as _;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::mpsc;
use tokio::task::{JoinError, JoinHandle};
use tokio_util::sync::CancellationToken;

use crate::events::Emitter;
use crate::external_command::granted;
use crate::id;
use crate::permissions::{Inherited, METHOD_INHERIT};
use crate::sealed::Sealed;
use crate::session::{Checkpoint, Ids, Nobody, OwnerRequests, Waiting, call_of};
use crate::shell::{BASH_ENV, CallClock, CallClocks};
use crate::socket::{BindError, bind_private, socket_path};
use crate::title::chosen_title;
use crate::tree::Seat;

mod callers;
mod lineage;
mod pictures;

use callers::Callers;
pub(crate) use callers::{Caller, Interrupt, Origin, Pass};
pub(crate) use lineage::Root;
use pictures::Pictures;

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

/// The `bash` call that is running, while it runs, and the token its commands hold.
///
/// A plugin invocation made with that token is recorded against the call, which is
/// what lets a log reader tie a command's output to the tool call that caused it.
///
/// The scope owns the guard: whether the call ends at an exit code, an error or a
/// cancellation, dropping it is what says no call is running.
pub(crate) struct CallScope {
    active: Arc<Mutex<Option<Caller>>>,
    callers: Arc<Callers>,
    pass: Pass,
    /// The places on the line for a command that only the model's own line may use.
    model_only: Arc<Mutex<Vec<crate::permissions::ModelOnlyPlace>>>,
    pictures: Arc<Pictures>,
}

/// A call's clock as a command may use it.
struct Timeout(Arc<CallClock>);

impl CallTimeout for Timeout {
    fn pause(&self) -> Option<TimeoutPaused> {
        self.0.pause().map(TimeoutPaused::new)
    }
}

impl CallScope {
    /// A person's own shell call, which cannot ask the owner questions and which
    /// no permission applies to.
    pub(crate) fn for_owner(
        dispatcher: &Arc<Dispatcher>,
        call_id: &CallId,
        cancel: &CancellationToken,
    ) -> Self {
        Self::start(
            dispatcher,
            Caller::new(Origin::Owner, Some(call_id.clone()), cancel.clone()),
        )
    }

    /// A model bash call, which can ask questions when an owner is attached and is
    /// timed out by `clock`. `settled` are the commands on its line and `approved`
    /// the guarded files it was allowed to touch.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn for_model(
        dispatcher: &Arc<Dispatcher>,
        call_id: &CallId,
        cancel: &CancellationToken,
        clock: Arc<CallClock>,
        settled: Vec<Vec<Option<String>>>,
        model_only: Vec<crate::permissions::ModelOnlyPlace>,
        approved: Vec<FileRule>,
    ) -> Self {
        let mut caller = Caller::new(Origin::Model, Some(call_id.clone()), cancel.clone());
        caller.questions = true;
        caller.clock = Some(clock);
        caller.settled = Arc::new(settled);
        caller.model_only = Arc::new(std::sync::Mutex::new(model_only));
        caller.approved = Arc::new(approved);
        Self::start(dispatcher, caller)
    }

    fn start(dispatcher: &Arc<Dispatcher>, caller: Caller) -> Self {
        let active = Arc::clone(&dispatcher.active);
        *active.lock().unwrap_or_else(PoisonError::into_inner) = Some(caller.clone());
        Self {
            active,
            model_only: Arc::clone(&caller.model_only),
            pictures: Arc::clone(&caller.pictures),
            callers: Arc::clone(&dispatcher.callers),
            pass: dispatcher.issue(caller),
        }
    }

    /// The whole line is about to run once more, so each command on it can be used again.
    pub(crate) fn runs_again(&self) {
        self.pictures.run_again();
        let mut places = self
            .model_only
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        for place in places.iter_mut() {
            place.used = false;
        }
    }

    /// Where the call's commands put pictures for the model.
    pub(crate) fn pictures(&self) -> &Arc<Pictures> {
        &self.pictures
    }

    /// The variables that make this call's commands known as its own.
    pub(crate) fn env(&self) -> &[(String, String)] {
        &self.pass.env
    }

    /// Told which process the call runs as.
    pub(crate) fn root(&self) -> &Root {
        &self.pass.root
    }

    /// Have the call's process go on as a background job, for as long as the answer is
    /// held.
    pub(crate) fn hand_over(&self) -> Pass {
        self.callers.hand_over(&self.pass)
    }
}

impl Drop for CallScope {
    fn drop(&mut self) {
        self.active
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
    }
}

impl fmt::Debug for CallScope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let active = self.active.lock().unwrap_or_else(PoisonError::into_inner);
        f.debug_struct("CallScope")
            .field(
                "call_id",
                &active.as_ref().and_then(|call| call.call_id.as_ref()),
            )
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
    session: Option<Arc<dyn SessionOps>>,
    defer: bool,
}

/// The session's hosted commands, reachable one invocation at a time.
pub struct Dispatcher {
    socket: PathBuf,
    token: String,
    /// What a process that belongs to no call presents.
    no_call: String,
    bin: Option<PathBuf>,
    session_id: Option<SessionId>,
    active: Arc<Mutex<Option<Caller>>>,
    /// Every token given out, by whom it was given to.
    callers: Arc<Callers>,
    /// What settles permission for a command when it is invoked, once a session
    /// has said.
    checkpoint: Sealed<Mutex<Option<Checkpoint>>>,
    closed: Arc<AtomicBool>,
    /// Owner question handling for model calls, installed when the surface can
    /// ask a person and the session has started.
    questions: Arc<Mutex<Option<QuestionWiring>>>,
    warnings: Mutex<Vec<Warning>>,
    /// The commands this session hosts, as the shims name them.
    commands: Mutex<Vec<String>>,
    /// What it hosts besides while an automation's run is at work in the session.
    for_runs: Mutex<ForRuns>,
    /// The commands that come and go. Those that are not there yet are not hosted.
    changing: Mutex<CommandTable>,
    /// The name [`Dispatcher::link_program`] put beside the shims.
    program: OnceLock<String>,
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
    pending: Mutex<Option<(UnixListener, Sealed<Server>)>>,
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

/// The commands that only a run of an automation has.
#[derive(Default)]
struct ForRuns {
    table: CommandTable,
    /// Whether they are hosted now.
    lent: bool,
}

/// A replacement command table whose shims are installed but which is not live yet.
pub struct PreparedCommands {
    table: CommandTable,
    names: Vec<String>,
    warnings: Vec<Warning>,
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
        session: Option<Arc<dyn SessionOps>>,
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
        session: Option<Arc<dyn SessionOps>>,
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

    /// Check every invocation against the owner's permissions from here on.
    pub(crate) fn install_checkpoint(&self, checkpoint: Checkpoint) {
        *self
            .checkpoint
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(checkpoint);
    }

    /// Give `caller` a token of its own.
    pub(crate) fn issue(&self, caller: Caller) -> Pass {
        // With no token nothing the process starts can reach the session, which
        // is the right failure for a system that cannot make one.
        let token = mint_token().unwrap_or_default();
        let pass = Pass::new(vec![(TOKEN_ENV.to_owned(), token.clone())], &caller);
        if !token.is_empty() {
            self.callers.admit(token, caller);
        }
        pass
    }

    /// The `bash` call named `call_id`, while it runs.
    pub(crate) fn running_call(&self, call_id: &CallId) -> Option<Caller> {
        self.callers.running(call_id)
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
        session: Option<Arc<dyn SessionOps>>,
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
        session: Option<Arc<dyn SessionOps>>,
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
        session: Option<Arc<dyn SessionOps>>,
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
        let no_call = mint_token()?;

        let listener = bind_private(&socket).map_err(|error| unbound(&socket, error))?;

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
        let callers = Arc::new(Callers::default());
        let checkpoint = Sealed::new(Mutex::new(None));
        let host_env = wiring(&socket, &token, session_id.as_ref());
        let state = Sealed::new(Server {
            host_env,
            table: Arc::clone(&table),
            gate: Arc::clone(&gate),
            reloading: Arc::clone(&reloading),
            token: token.clone(),
            no_call: no_call.clone(),
            active: Arc::clone(&active),
            callers: Arc::clone(&callers),
            checkpoint: checkpoint.clone(),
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
            no_call,
            bin,
            session_id,
            commands: Mutex::new(commands),
            for_runs: Mutex::default(),
            changing: Mutex::default(),
            program: OnceLock::new(),
            table,
            gate,
            reloading,
            active,
            callers,
            checkpoint,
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
        // Counted before the connections go: aborting one drops its command's
        // place in the map, on another worker, so a later read can miss it.
        let unrecorded = self.running.unrecorded();
        // Invocations stop before the connections go, because the connection is
        // what records the cancelled command's completion. What is left waiting
        // on a request line or a reply has nothing to finish and is stopped now,
        // so closing the dispatcher does not leave tasks behind its listener.
        self.connections.stop();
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
    pub fn warnings(&self) -> Vec<Warning> {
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
        let old = self.shimmed(&self.commands.lock().unwrap_or_else(PoisonError::into_inner));
        let warnings = match &self.bin {
            Some(bin) => match install_shims(bin, &self.shimmed(&names)) {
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
        // The shims of these were kept, so they are in the new table too.
        let for_runs = self.for_runs();
        if for_runs.lent {
            for (name, command) in &for_runs.table {
                let hosted = prepared.table.entry(name.clone());
                hosted.or_insert_with(|| command.clone());
            }
        }
        drop(for_runs);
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

    /// Set aside the commands that the session has only while an automation's run is at work
    /// in it. [`commands`](Self::commands) never names them, because the prompt doesn't and
    /// an agent can't have them.
    pub fn keep_for_runs(&self, commands: &[RegisteredCommand]) {
        let lent = self.for_runs().lent;
        if lent {
            self.end_loan();
        }
        self.for_runs().table = command_table(commands);
        if lent {
            self.lend();
        }
    }

    /// Set aside the commands that the session is to have once they are
    /// [`available`](Command::available).
    pub fn keep_for_later(&self, commands: &[RegisteredCommand]) {
        *self.changing() = command_table(commands);
    }

    /// Host those of the commands that come and go which are there by now, and say of each
    /// one whether it is. One that is gone stays hosted, to say so itself when it is run.
    pub(crate) fn take_in(&self) -> Vec<(CommandSpec, bool)> {
        let _gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        let mut changing = self.changing();
        let mut came = Vec::new();
        {
            let mut table = self.table.lock().unwrap_or_else(PoisonError::into_inner);
            for (name, command) in table.iter().filter(|(_, (_, it))| !it.available()) {
                changing.insert(name.clone(), command.clone());
            }
            for (name, command) in changing.iter().filter(|(_, (_, it))| it.available()) {
                if !table.contains_key(name) {
                    table.insert(name.clone(), command.clone());
                    came.push(name.clone());
                }
            }
        }
        if !came.is_empty() {
            let mut hosted = self.commands();
            hosted.append(&mut came);
            hosted.sort();
            self.shim(&hosted);
            *self.commands.lock().unwrap_or_else(PoisonError::into_inner) = hosted;
        }
        let changing = changing.values();
        changing
            .map(|(spec, command)| (spec.clone(), command.available()))
            .collect()
    }

    fn changing(&self) -> std::sync::MutexGuard<'_, CommandTable> {
        self.changing.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Host the commands that are for runs until [`end_loan`](Self::end_loan), and give back
    /// those that the session did not have already.
    pub(crate) fn lend(&self) -> Vec<CommandSpec> {
        let _gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        let hosted = self.commands();
        let lent: Vec<CommandSpec> = {
            let mut for_runs = self.for_runs();
            for_runs.table.retain(|name, _| !hosted.contains(name));
            for_runs.lent = true;
            let mut table = self.table.lock().unwrap_or_else(PoisonError::into_inner);
            let commands = for_runs.table.iter();
            commands
                .map(|(name, command)| {
                    table.insert(name.clone(), command.clone());
                    command.0.clone()
                })
                .collect()
        };
        if !lent.is_empty() {
            self.shim(&hosted);
        }
        lent
    }

    /// Host the commands that are for runs no longer.
    pub(crate) fn end_loan(&self) {
        let _gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        let lent = {
            let mut for_runs = self.for_runs();
            let mut table = self.table.lock().unwrap_or_else(PoisonError::into_inner);
            if !std::mem::take(&mut for_runs.lent) {
                return;
            }
            for name in for_runs.table.keys() {
                table.remove(name);
            }
            !for_runs.table.is_empty()
        };
        if lent {
            self.shim(&self.commands());
        }
    }

    /// Have the shim directory hold what is hosted now. Without a shim a command is only not
    /// found, so a folder that cannot be written fails nothing.
    fn shim(&self, hosted: &[String]) {
        if let Some(bin) = &self.bin {
            let _ = install_shims(bin, &self.shimmed(hosted));
        }
    }

    fn for_runs(&self) -> std::sync::MutexGuard<'_, ForRuns> {
        self.for_runs.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether this session hosts a command called `name`.
    pub(crate) fn hosts(&self, name: &str) -> bool {
        self.table
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(name)
    }

    /// The commands this session hosts, by the name a line calls each by.
    pub(crate) fn hosted(&self) -> BTreeMap<String, Arc<dyn Command>> {
        self.table
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .iter()
            .map(|(name, (_, command))| (name.clone(), Arc::clone(command)))
            .collect()
    }

    /// Put the running executable in the shim directory as `name`, so the
    /// session's shell finds the version it is running under. It stays through
    /// every reload and goes with the shims. Without a shim directory, nothing is
    /// done.
    pub fn link_program(&self, name: &str) -> io::Result<()> {
        let Some(bin) = &self.bin else {
            return Ok(());
        };
        self.program.get_or_init(|| name.to_owned());
        let hosted = self.commands();
        install_shims(bin, &self.shimmed(&hosted)).map(|_| ())
    }

    /// The name the running program is linked under, once it is.
    pub(crate) fn program(&self) -> Option<&str> {
        self.program.get().map(String::as_str)
    }

    /// What the shim directory holds: the hosted commands, what a run has besides, and the
    /// program.
    fn shimmed(&self, hosted: &[String]) -> Vec<String> {
        let for_runs = self.for_runs();
        let lent = for_runs.table.keys().filter(|_| for_runs.lent);
        let all = hosted.iter().chain(lent).chain(self.program.get());
        all.cloned().collect()
    }

    /// The environment the session's shell runs with, so a command is reachable
    /// by name and a shim knows where to connect.
    ///
    /// Its token belongs to no call. A call or a job puts its own in place of it, so
    /// what is left with it is a process that a plugin runs.
    #[must_use]
    pub fn shell_env(&self) -> Vec<(String, String)> {
        let mut env = Vec::with_capacity(4);
        if let Some(bin) = &self.bin {
            let inherited = std::env::var_os("PATH");
            env.push(("PATH".to_owned(), path_with(bin, inherited.as_deref())));
        }
        env.extend(wiring(
            &self.socket,
            &self.no_call,
            self.session_id.as_ref(),
        ));
        env
    }
}

const SESSION_ID_ENV: &str = "SERVO_SESSION_ID";
const TOKEN_ENV: &str = "SERVO_TOKEN";

/// The variables that tell a command which session it belongs to.
fn wiring(socket: &Path, token: &str, session_id: Option<&SessionId>) -> Vec<(String, String)> {
    let mut env = vec![
        ("SERVO_SOCKET".to_owned(), socket.display().to_string()),
        (TOKEN_ENV.to_owned(), token.to_owned()),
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
    /// Those that have not sent their request line.
    silent: BTreeSet<u64>,
}

/// A connection's place in [`Connections`], removed when its task ends.
struct ConnectionSlot {
    connections: Arc<Connections>,
    id: u64,
}

impl ConnectionSlot {
    fn heard(&self) {
        self.connections
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .silent
            .remove(&self.id);
    }
}

impl Drop for ConnectionSlot {
    fn drop(&mut self) {
        let mut state = self
            .connections
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        state.tasks.remove(&self.id);
        state.silent.remove(&self.id);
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
        state.silent.insert(id);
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

    /// Stop the oldest connection that has yet to send its request, if any.
    fn drop_silent(&self) -> bool {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(id) = state.silent.pop_first() else {
            return false;
        };
        let task = state.tasks.get(&id).cloned().flatten();
        drop(state);
        task.is_some_and(|task| {
            task.abort();
            true
        })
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
    no_call: String,
    active: Arc<Mutex<Option<Caller>>>,
    callers: Arc<Callers>,
    checkpoint: Sealed<Mutex<Option<Checkpoint>>>,
    questions: Arc<Mutex<Option<QuestionWiring>>>,
    closed: Arc<AtomicBool>,
    emitter: Emitter,
    session: Option<Arc<dyn SessionOps>>,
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
    /// The answer to a nested run that asks what it may do.
    Inherited(Box<Response<Inherited>>),
    /// The answer to a request about the session itself.
    Session(Box<Response<serde_json::Value>>),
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
                params: OutputParams::new(this.stream, BASE64.encode(chunk)),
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

async fn accept(listener: UnixListener, server: Sealed<Server>) {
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
        let permit = match Arc::clone(&slots).try_acquire_owned() {
            Ok(permit) => permit,
            // A shim sends its request as it connects, so the connection that has
            // been silent longest gives way.
            Err(_) if server.connections.drop_silent() => {
                let Ok(permit) = Arc::clone(&slots).acquire_owned().await else {
                    return;
                };
                permit
            }
            // The shim is refused by the close, as if the session were gone;
            // holding this connection would only take room from the next one.
            Err(_) => {
                drop(stream);
                continue;
            }
        };
        let Some(slot) = server.connections.enter() else {
            drop(stream);
            continue;
        };
        let id = slot.id;
        let serving = server.clone();
        let connection = tokio::spawn(async move {
            let _permit = permit;
            // A connection's failure is the shim's: it is already gone, or it went
            // away. Nothing about it may stop the session.
            let _ = serve(stream, serving, &slot).await;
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
async fn serve(
    stream: UnixStream,
    server: Sealed<Server>,
    slot: &ConnectionSlot,
) -> io::Result<()> {
    let peer = stream
        .peer_cred()
        .ok()
        .and_then(|peer| peer.pid())
        .and_then(|pid| u32::try_from(pid).ok());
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
    slot.heard();

    // Every path closes the frame stream and waits for the writer, so the shim
    // sees a whole answer and not a truncated one.
    let result = match read {
        // A connection that says nothing costs nothing.
        Ok(0) => Ok(()),
        Err(error) => Err(error),
        Ok(_) => match precheck(&line, |token| server.caller(token)) {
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
            Precheck::Inherit(id) => {
                reply(&frames, server.inherited(id));
                Ok(())
            }
            Precheck::Authorized(caller) => {
                // Only the processes a call started may use what it was allowed,
                // whoever has come by its token.
                let caller = if caller.has_privileges() && !caller.root.started_by(peer).await {
                    caller.ended()
                } else {
                    *caller
                };
                match parse(&line) {
                    Parsed::Request(id, request) => {
                        // A shim that disconnects has nothing left to read, so the one
                        // thing its command is still running for is gone.
                        let hung_up = hung_up(reader.into_inner().into_inner());
                        server
                            .invoke(id, &request.params, &caller, (&frames, &output), hung_up)
                            .await
                    }
                    Parsed::Session(id, request) => {
                        reply(&frames, server.about_session(id, request, &caller).await);
                        Ok(())
                    }
                    Parsed::Malformed(id, reason) => {
                        reply(&frames, refuse(id, Refusal::Malformed, reason));
                        Ok(())
                    }
                    // Nothing to answer, so nothing to send: the shim is not following
                    // the protocol and will report its own failure.
                    Parsed::Unreadable => Ok(()),
                }
            }
        },
    };

    drop(frames);
    let _ = writer.await;
    result
}

/// The live model call's question host, backed by the session's shared owner
/// registry.
struct ModelQuestionHost {
    /// Whether the words of the question are the model's, as `ask-user` puts them, and not a
    /// plugin's.
    from_model: bool,
    wiring: QuestionWiring,
    call_id: CallId,
    /// The agent whose call it is. The rest is then of the session above, whose owner is
    /// asked, but for the clocks.
    asker: Option<Asker>,
    cancel: Interrupt,
    live: Arc<AtomicBool>,
    emitter: Emitter,
    redaction: Option<crate::plugins::RedactionBoundary>,
    /// Told what the owner answers, which shows a reviewer what they want.
    permissions: Option<Arc<crate::permissions::Permissions>>,
}

/// What a command may ask the owner.
struct Asks {
    /// Its questions are the model's own words.
    as_model: bool,
    /// It may ask when an agent runs it.
    for_agents: bool,
}

/// An agent that asks the owner of the session above it.
struct Asker {
    agent: AskingAgent,
    /// The slot it works in, which it gives back while it waits. It takes one again before it
    /// next asks the model.
    seat: Option<Seat>,
    /// What the session above knows as secrets.
    above: crate::plugins::RedactionBoundary,
}

impl ModelQuestionHost {
    /// What the log that has the question calls the call.
    fn recorded_call(&self) -> CallId {
        match &self.asker {
            Some(asker) => call_of(&asker.agent, &self.call_id),
            None => self.call_id.clone(),
        }
    }

    /// What takes the secrets out of the question: those the session knows, and for an agent
    /// those of the session above as well.
    fn boundaries(&self) -> impl Iterator<Item = &crate::plugins::RedactionBoundary> {
        let above = self.asker.as_ref().map(|asker| &asker.above);
        self.redaction.iter().chain(above)
    }
}

/// What the owner answered, in words.
fn answer_text(reply: &QuestionReply) -> String {
    match reply {
        QuestionReply::Answered(answer) => answer.clone(),
        QuestionReply::AnsweredChoices { choices, context } => {
            let mut said = choices.clone();
            said.extend(context.clone());
            said.join("\n")
        }
        _ => String::new(),
    }
}

/// Whether any text of `request` holds a character that is not drawn, or that a
/// terminal would act on.
fn holds_unseen(request: &QuestionRequest) -> bool {
    let unseen = |c: char| !matches!(c, '\n' | '\r' | '\t') && (c.is_control() || is_invisible(c));
    std::iter::once(&request.question)
        .chain(&request.title)
        .chain(&request.choices)
        .any(|text| text.chars().any(unseen))
}

#[async_trait::async_trait]
impl QuestionHost for ModelQuestionHost {
    async fn ask_question(&self, request: &QuestionRequest) -> SdkResult<Asked> {
        let mut request = request.clone().validate()?;
        // The owner has to be able to read all of what they answer.
        if holds_unseen(&request) {
            return Err(Error::Invalid(
                "a question, its title, and its choices cannot hold invisible or control \
                 characters"
                    .to_owned(),
            ));
        }
        if self.cancel.is_cancelled() {
            return Ok(Asked::Cancelled);
        }
        if !self.live.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(Asked::Nobody(
                "no live model call can ask the user a question".to_owned(),
            ));
        }
        if self.wiring.owner.never_waits() {
            return Ok(Asked::Nobody(
                "nobody is there to answer a question during this run".to_owned(),
            ));
        }
        if self.emitter.failure().is_some() {
            return Err(Error::Invalid(
                "the session log cannot record a question".to_owned(),
            ));
        }
        let mut agent = self.asker.as_ref().map(|asker| asker.agent.clone());
        for pass in self.boundaries().filter_map(|boundary| boundary.pass()) {
            if let Some(agent) = &mut agent {
                pass.text(&mut agent.label);
            }
            pass.text(&mut request.question);
            if let Some(title) = request.title.as_mut() {
                pass.text(title);
            }
            for choice in &mut request.choices {
                pass.text(choice);
            }
            for line in &mut request.look.lines {
                for text in line.texts_mut() {
                    pass.text(text);
                }
            }
            if let Some(page) = request.page.as_mut() {
                for text in page.texts_mut() {
                    pass.text(text);
                }
            }
        }
        let request = request.validate()?;
        let question_id = QuestionId::new(self.wiring.ids.next("q"));
        let call_id = self.recorded_call();
        let pause = self
            .wiring
            .clocks
            .clock(&self.call_id)
            .and_then(|clock| clock.pause());
        let release: Option<Box<dyn FnOnce() + Send>> =
            pause.map(|pause| Box::new(move || drop(pause)) as Box<dyn FnOnce() + Send>);
        let (mut receiver, attempt) = self.wiring.owner.begin_question_with_choices(
            question_id.clone(),
            call_id.clone(),
            &request,
            self.emitter.clone(),
            release,
        )?;
        let asked = request.question.clone();
        let requested = attempt.request(CommittedPayload::QuestionRequested {
            question_id: question_id.clone(),
            call_id,
            question: request.question,
            title: request.title,
            choices: request.choices,
            multiple: request.multiple,
            allow_blank: request.allow_blank,
            own_words: request.own_words,
            look: request.look,
            page: request.page,
            agent,
        });
        if !requested {
            return Err(Error::Invalid(
                "the session log cannot record a question".to_owned(),
            ));
        }

        self.waits_for_answer();
        let request = Waiting::Question(&question_id);
        let reply = tokio::select! {
            biased;
            () = self.cancel.cancelled() => {
                attempt.finish(QuestionOutcome::Cancelled);
                return Ok(Asked::Cancelled);
            }
            reply = self.wiring.owner.wait(request, &mut receiver) => reply,
        };
        match reply {
            Ok(Ok(
                reply @ (QuestionReply::Answered(_) | QuestionReply::AnsweredChoices { .. }),
            )) => {
                attempt.finish(QuestionOutcome::Answered);
                if let Some(permissions) = self.permissions.as_ref().filter(|_| self.from_model) {
                    permissions.history().answered(asked, answer_text(&reply));
                }
                Ok(Asked::Answered(reply))
            }
            Ok(Ok(QuestionReply::Secret(secret))) => {
                // Known to the redactor before the command has it, which can print it.
                for redaction in self.boundaries() {
                    redaction.add_seeds([secret.expose_secret(), secret.expose_secret().trim()]);
                }
                attempt.finish(QuestionOutcome::Answered);
                Ok(Asked::Answered(QuestionReply::Secret(secret)))
            }
            Ok(Err(Nobody)) => {
                attempt.finish(QuestionOutcome::Declined);
                Ok(Asked::Nobody(Nobody::WHY.to_owned()))
            }
            Ok(Ok(QuestionReply::Declined)) => {
                attempt.finish(QuestionOutcome::Declined);
                Ok(Asked::Declined)
            }
            Ok(Ok(QuestionReply::Unavailable)) => {
                attempt.finish(QuestionOutcome::Declined);
                Ok(Asked::Nobody(
                    "nobody can answer a question on this surface: ask it in your reply instead"
                        .to_owned(),
                ))
            }
            Ok(Ok(QuestionReply::Cancelled)) | Err(_) => {
                attempt.finish(QuestionOutcome::Cancelled);
                Ok(Asked::Cancelled)
            }
            Ok(Ok(_)) => {
                attempt.finish(QuestionOutcome::Declined);
                Err(Error::Invalid(
                    "the user returned an unknown reply".to_owned(),
                ))
            }
        }
    }

    fn waits_for_answer(&self) {
        if let Some(seat) = self.asker.as_ref().and_then(|asker| asker.seat.as_ref()) {
            seat.release();
        }
    }
}

impl Server {
    /// What a nested run may do, which is what this session may.
    fn inherited(&self, id: u64) -> Frame {
        let checkpoint = self
            .checkpoint
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match checkpoint {
            Some(checkpoint) => {
                let gate = &checkpoint.gate;
                let mut inherited = gate
                    .permissions
                    .inherited(&checkpoint.around.workspace, &gate.reviews.session);
                inherited.read_only = gate.read_only;
                Frame::Inherited(Box::new(Response {
                    jsonrpc: VERSION.to_owned(),
                    id,
                    result: Some(inherited),
                    error: None,
                }))
            }
            None => refuse(id, Refusal::Failed, "the session holds no permissions yet"),
        }
    }

    /// Hold an invocation against the owner's permissions, because a script can
    /// call a command that no line showed. Answers what the shim is told when it
    /// may not run.
    async fn check(
        &self,
        (params, stdin): (&InvokeParams, &[u8]),
        caller: &Caller,
        call: Option<&Interrupt>,
        shutdown: &CancellationToken,
        mut hung_up: Pin<&mut impl Future<Output = ()>>,
    ) -> Result<(), String> {
        let checkpoint = self
            .checkpoint
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let Some(checkpoint) = checkpoint else {
            return Ok(());
        };
        let cancel = CancellationToken::new();
        let mut argv = vec![params.name.clone()];
        argv.extend(params.argv.iter().cloned());
        let mut admitted = std::pin::pin!(checkpoint.admit(
            caller,
            (&argv, stdin),
            Path::new(&params.cwd),
            &cancel
        ));
        let interrupted = async {
            match call {
                Some(call) => call.cancelled().await,
                None => std::future::pending().await,
            }
        };
        let mut interrupted = std::pin::pin!(interrupted);
        // Whatever ends the wait, the question still has to record its answer.
        loop {
            tokio::select! {
                biased;
                () = &mut interrupted, if !cancel.is_cancelled() => cancel.cancel(),
                () = shutdown.cancelled(), if !cancel.is_cancelled() => cancel.cancel(),
                // The wait on the command is over whatever was decided, and it must
                // not be waited on again.
                admitted = &mut admitted => return match admitted {
                    Ok(()) if cancel.is_cancelled() => {
                        Err("the invocation was cancelled".to_owned())
                    }
                    admitted => admitted,
                },
                () = hung_up.as_mut(), if !cancel.is_cancelled() => cancel.cancel(),
            }
        }
    }

    async fn invoke(
        &self,
        id: u64,
        params: &InvokeParams,
        caller: &Caller,
        (frames, output): (&mpsc::UnboundedSender<Frame>, &Arc<Output>),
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

        let Some((spec, command, tracked)) = self.admit(id, &params.name, frames) else {
            return Ok(());
        };

        let invocation_id = id::new_invocation_id();
        // The call's token is taken with its id, here at the start: an invocation
        // left running in the background is stopped by the turn it was invoked
        // in, and by no later one.
        let (active, boundary) = self.call_context(caller);
        let call_id = active.as_ref().and_then(|call| call.call_id.clone());
        let call = active.as_ref().map(|call| call.cancel.clone());
        self.record_invoked(params, call_id.clone(), &invocation_id, boundary.as_ref());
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
        let mut hung_up = std::pin::pin!(hung_up);
        let wants_help = wants_help(&params.argv);
        if let Err(refusal) = self
            .check(
                (params, stdin.as_deref().unwrap_or_default()),
                caller,
                call.as_ref(),
                &tracked.cancel,
                hung_up.as_mut(),
            )
            .await
        {
            self.finish(&invocation_id, 1, started, tracked);
            reply(frames, refuse(id, Refusal::Failed, refusal));
            return Ok(());
        }
        let exit_code = if let Some(help) = spec.subcommand_help(&params.argv) {
            emit(frames, Stream::Stdout, help_text(help));
            0
        } else {
            // A process a person's own command started does not carry the marker;
            // everything else is marked whatever its caller sent, including a
            // process the model left running while the person's command runs.
            let person =
                self.by_person(caller, &params.token) && !params.env.contains_key(BASH_ENV);
            let invocation =
                match invocation_for(params, stdin, self.session.clone(), &spec, &self.host_env)
                    .map(|invocation| marked(invocation, person))
                {
                    Ok(mut invocation) => {
                        if let Some(clock) = active.as_ref().and_then(|call| call.clock.clone()) {
                            invocation = invocation.with_timeout(Arc::new(Timeout(clock)));
                        }
                        invocation
                            .with_cancel(tracked.cancel.clone())
                            .with_call_id(call_id)
                    }
                    Err(error) => {
                        self.finish(&invocation_id, 1, started, tracked);
                        reply(frames, refuse(id, Refusal::Failed, error));
                        return Ok(());
                    }
                };
            if let Some(why) = already_stopped(call.as_ref(), &tracked.cancel) {
                self.finish(&invocation_id, 1, started, tracked);
                if let Some(message) = why.refusal() {
                    reply(frames, refuse(id, Refusal::Failed, message));
                }
                return Ok(());
            }
            let asks = Asks {
                as_model: params.name == crate::ask_user::SPEC_NAME,
                for_agents: command.asks_for_agents(),
            };
            let io = self.command_io(asks, active.as_ref(), boundary.as_ref(), frames, output);
            let mut ran = self.spawn_command(command, invocation, io, wants_help);
            // Named before it is waited on, so a shutdown that arrives while it
            // runs stops it and lets it record its own completion.
            self.running.hand(tracked.id, ran.abort_handle());
            let joined = match wait_for(&mut ran, call.as_ref(), &tracked.cancel, hung_up).await {
                End::Joined(joined) => joined,
                End::Stopped(why) => {
                    stop_command(&mut ran, &tracked.cancel).await;
                    self.finish(&invocation_id, 1, started, tracked);
                    if let Some(message) = why.refusal() {
                        reply(frames, refuse(id, Refusal::Failed, message));
                    }
                    return Ok(());
                }
            };
            match exit_of(joined) {
                Ok(Some(code)) => code,
                Ok(None) => {
                    emit(frames, Stream::Stdout, help_text(&spec.help));
                    0
                }
                Err(message) => {
                    self.finish(&invocation_id, 1, started, tracked);
                    reply(frames, refuse(id, Refusal::Failed, message));
                    return Ok(());
                }
            }
        };
        self.finish(&invocation_id, exit_code, started, tracked);
        reply(frames, answer(id, exit_code));
        Ok(())
    }

    /// Answer a request about the session itself. No command runs and nothing is
    /// recorded but what the request itself changes.
    async fn about_session(&self, id: u64, request: SessionRequest, caller: &Caller) -> Frame {
        if self.closed.load(Ordering::SeqCst) {
            return refuse(id, Refusal::Busy, "the session is closing");
        }
        let answered = match request {
            // The session's own token is the host's, which speaks between calls too.
            SessionRequest::Rename(ref params)
                if !caller.is_live() && !self.is_own(&params.token) =>
            {
                Err("the command that asked for this is over".to_owned())
            }
            SessionRequest::Rename(params) => self
                .rename(&params.title)
                .await
                .map(|title| serde_json::to_value(RenameResult::new(title))),
            SessionRequest::SecretResolved(params) => {
                // Learning a value makes it one that output is checked against,
                // which would let a model test its guesses at it (ADR-0074).
                if self.by_person(caller, &params.token) {
                    self.learn_secret(&params.name)
                        .await
                        .map(|()| serde_json::to_value(EmptyResult::new()))
                } else {
                    Err("only a `!` command that is running can name a secret".to_owned())
                }
            }
        };
        match answered {
            Ok(Ok(result)) => Frame::Session(Box::new(Response {
                jsonrpc: VERSION.to_owned(),
                id,
                result: Some(result),
                error: None,
            })),
            Ok(Err(error)) => refuse(id, Refusal::Failed, error.to_string()),
            Err(message) => refuse(id, Refusal::Failed, message),
        }
    }

    /// Name the session, and say the name as it is now held.
    async fn rename(&self, title: &str) -> Result<String, String> {
        let Some(session) = &self.session else {
            return Err("this session cannot be renamed".to_owned());
        };
        session
            .rename(title)
            .await
            .map_err(|error| error.to_string())?;
        // What the handle stores is the redacted name, cleaned the same way.
        chosen_title(&session.redact_text(title)).map_err(|refusal| refusal.to_string())
    }

    /// Have the session read `name`, so it redacts the value that is about to be
    /// printed (ADR-0074). Nothing about the value goes back.
    async fn learn_secret(&self, name: &str) -> Result<(), String> {
        let boundary = self
            .redaction
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        match boundary {
            Some(boundary) => boundary.learn_secret(name).await,
            None => Err("this session redacts nothing".to_owned()),
        }
    }

    /// Look up a command and count it as running, or refuse the invocation.
    fn admit(
        &self,
        id: u64,
        name: &str,
        frames: &mpsc::UnboundedSender<Frame>,
    ) -> Option<(CommandSpec, Arc<dyn Command>, Tracked)> {
        // Admission and lookup share the reload gate, so a table replacement can
        // neither slip between the lookup and the running count nor start while
        // this invocation is already in flight. Admitted before the invocation is
        // recorded, so an invocation the log says started is one a shutdown can
        // already see.
        let _gate = self.gate.lock().unwrap_or_else(PoisonError::into_inner);
        if self.closed.load(Ordering::SeqCst) {
            reply(frames, refuse(id, Refusal::Busy, "the session is closing"));
            return None;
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
            return None;
        }
        let table = self.table.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((spec, command)) = table.get(name) else {
            drop(table);
            reply(
                frames,
                refuse(
                    id,
                    Refusal::UnknownCommand,
                    format!("{name} is not a command this session hosts"),
                ),
            );
            return None;
        };
        let spec = spec.clone();
        let command = Arc::clone(command);
        drop(table);
        let Some(tracked) = self.running.enter() else {
            reply(frames, refuse(id, Refusal::Busy, "the session is closing"));
            return None;
        };
        Some((spec, command, tracked))
    }

    /// Who holds `token`, or `None` when nobody was given it.
    fn caller(&self, token: &str) -> Option<Caller> {
        if self.token.as_bytes().ct_eq(token.as_bytes()).into() {
            // The session's own token never reaches a command, so what presents
            // it is the host, speaking for whatever call is running.
            return Some(
                self.active
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .clone()
                    .map_or_else(Caller::nobody, |caller| Caller {
                        // The host is not what the call started.
                        root: Root::any(),
                        ..caller
                    }),
            );
        }
        if self.no_call.as_bytes().ct_eq(token.as_bytes()).into() {
            return Some(Caller::nobody());
        }
        self.callers.find(token)
    }

    /// Whether `caller` is the person's command that is running, and says so with
    /// the token that command was given: the session's own speaks for any call. A job it
    /// started is the person's too, has no call, and is not that command.
    fn by_person(&self, caller: &Caller, given: &str) -> bool {
        caller.origin == Origin::Owner
            && caller.call_id.is_some()
            && caller.is_live()
            && !self.is_own(given)
    }

    /// Whether `given` is the session's own token, which no command is handed.
    fn is_own(&self, given: &str) -> bool {
        self.token.as_bytes().ct_eq(given.as_bytes()).into()
    }

    /// The call `caller` speaks for while it runs, and the redaction in force.
    fn call_context(
        &self,
        caller: &Caller,
    ) -> (Option<Caller>, Option<crate::plugins::RedactionBoundary>) {
        // A process that outlived its call speaks for no call: what runs now is
        // not what started it.
        let active = Some(caller.clone()).filter(Caller::is_live);
        let boundary = self
            .redaction
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        (active, boundary)
    }

    /// Record that a command was asked for, its name and arguments redacted.
    fn record_invoked(
        &self,
        params: &InvokeParams,
        call_id: Option<CallId>,
        invocation_id: &InvocationId,
        boundary: Option<&crate::plugins::RedactionBoundary>,
    ) {
        let mut name = params.name.clone();
        let mut argv = params.argv.clone();
        if let Some(pass) = boundary.and_then(|boundary| boundary.pass()) {
            pass.text(&mut name);
            for argument in &mut argv {
                pass.text(argument);
            }
        }
        self.emitter.commit(CommittedPayload::CommandInvoked {
            call_id,
            invocation_id: invocation_id.clone(),
            name,
            argv,
        });
    }

    /// The command's output channels, with someone to ask when the call it runs
    /// inside may ask.
    fn command_io(
        &self,
        asks: Asks,
        active: Option<&Caller>,
        boundary: Option<&crate::plugins::RedactionBoundary>,
        frames: &mpsc::UnboundedSender<Frame>,
        output: &Arc<Output>,
    ) -> CommandIo {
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
        let io = match active {
            Some(call) => io.with_picture_host(Arc::clone(&call.pictures) as _),
            None => io,
        };
        let host = active.filter(|call| call.questions).and_then(|active| {
            let call_id = active.call_id.clone()?;
            let checkpoint = self
                .checkpoint
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let own = self
                .questions
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clone();
            let (wiring, emitter, asker) = match (own, &checkpoint) {
                (Some(wiring), _) => (wiring, self.emitter.clone(), None),
                (None, Some(checkpoint)) if asks.for_agents => {
                    let gate = &checkpoint.gate;
                    let agent = gate.agent.clone()?;
                    let desk = gate.permissions.question_desk()?;
                    let wiring = QuestionWiring {
                        owner: desk.owner,
                        clocks: Arc::clone(&checkpoint.clocks),
                        ids: desk.ids,
                    };
                    let asker = Asker {
                        agent,
                        seat: gate.seat.clone(),
                        above: desk.redaction,
                    };
                    (wiring, desk.emitter, Some(asker))
                }
                _ => return None,
            };
            Some(Arc::new(ModelQuestionHost {
                from_model: asks.as_model,
                wiring,
                call_id,
                asker,
                cancel: active.cancel.clone(),
                live: Arc::clone(&active.live),
                emitter,
                redaction: boundary.cloned(),
                permissions: checkpoint.map(|checkpoint| checkpoint.gate.permissions),
            }) as Arc<dyn QuestionHost>)
        });
        match host {
            Some(host) => io.with_question_host(host),
            None => io,
        }
    }

    /// Start the command on a task of its own.
    ///
    /// The future is spawned rather than awaited so a plugin that panics fails
    /// its own invocation instead of the connection or the session.
    ///
    /// The session the command runs inside is in scope for its task, so a handle
    /// on that same session refuses to be asked from in here rather than
    /// queueing a turn behind the command that is waiting for it.
    ///
    /// It runs on the invocation runtime rather than this one, so a command that
    /// blocks its thread leaves the caller's deadline pollable.
    ///
    /// A lone `--help` goes to the command first, so a command whose help depends
    /// on something it only learns at run time can say it; `None` leaves the
    /// answer to the spec.
    fn spawn_command(
        &self,
        command: Arc<dyn Command>,
        invocation: Invocation,
        io: CommandIo,
        wants_help: bool,
    ) -> JoinHandle<SdkResult<Option<i32>>> {
        let running_in = self.session.as_ref().map(|session| session.id());
        invocations().spawn(async move {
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
        })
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
        self.emitter.commit(CommittedPayload::CommandFinished {
            invocation_id: invocation_id.clone(),
            exit_code,
            duration_ms: started.elapsed().as_millis() as u64,
        });
        drop(tracked);
    }
}

/// Why an invocation was stopped before its command returned.
enum Stopped {
    HungUp,
    CallInterrupted,
    Shutdown,
}

impl Stopped {
    /// What the shim is told, when it is still there to be told.
    fn refusal(&self) -> Option<&'static str> {
        match self {
            Self::HungUp => None,
            Self::CallInterrupted => Some("the call was interrupted"),
            Self::Shutdown => Some("the invocation was cancelled"),
        }
    }
}

/// What a command's task answered.
type Joined = Result<SdkResult<Option<i32>>, JoinError>;

/// How the wait on a command ended.
enum End {
    Joined(Joined),
    Stopped(Stopped),
}

/// What already stops an invocation from starting, if anything does.
fn already_stopped(call: Option<&Interrupt>, shutdown: &CancellationToken) -> Option<Stopped> {
    if call.is_some_and(Interrupt::is_cancelled) {
        return Some(Stopped::CallInterrupted);
    }
    shutdown.is_cancelled().then_some(Stopped::Shutdown)
}

/// Wait for a command to return, or for the first thing that stops it.
async fn wait_for(
    ran: &mut JoinHandle<SdkResult<Option<i32>>>,
    call: Option<&Interrupt>,
    shutdown: &CancellationToken,
    hung_up: impl Future<Output = ()>,
) -> End {
    // An interrupted call stops the command as well as a shim that hung up does:
    // a shim that ignores SIGINT, or that was put in the background, never hangs
    // up, and a child turn the command waits on would outlive the interrupt
    // until the shell's SIGKILL, or forever. An invocation from outside any call
    // has nothing to interrupt it.
    let interrupted = async {
        match call {
            Some(cancel) => cancel.cancelled().await,
            None => std::future::pending().await,
        }
    };
    tokio::select! {
        biased;
        () = interrupted => End::Stopped(Stopped::CallInterrupted),
        () = shutdown.cancelled() => End::Stopped(Stopped::Shutdown),
        joined = ran => End::Joined(joined),
        () = hung_up => End::Stopped(Stopped::HungUp),
    }
}

/// Give a command a bounded chance to stop its children and return after it sees
/// `invocation.cancel`; one that ignores cancellation is aborted after that.
async fn stop_command(ran: &mut JoinHandle<SdkResult<Option<i32>>>, cancel: &CancellationToken) {
    cancel.cancel();
    if tokio::time::timeout(COMMAND_CANCEL_GRACE, &mut *ran)
        .await
        .is_err()
    {
        ran.abort();
        let _ = ran.await;
    }
}

/// The exit code a finished command's task answered, `None` for help left to the
/// spec, or why there is none.
fn exit_of(joined: Joined) -> Result<Option<i32>, String> {
    match joined {
        Ok(Ok(code)) => Ok(code),
        Ok(Err(error)) => Err(error.to_string()),
        Err(join) if join.is_cancelled() => Err("the invocation was cancelled".to_owned()),
        Err(_) => Err("the command panicked".to_owned()),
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
            Frame::Inherited(response) => (serde_json::to_string(&response), None),
            Frame::Session(response) => (serde_json::to_string(&response), None),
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

fn answer(id: u64, exit_code: i32) -> Frame {
    Frame::Reply(Box::new(Response {
        jsonrpc: VERSION.to_owned(),
        id,
        result: Some(InvokeResult::new(exit_code)),
        error: None,
    }))
}

fn emit(frames: &mpsc::UnboundedSender<Frame>, stream: Stream, bytes: Vec<u8>) {
    // Help is written before the command runs, so it takes no room: the command
    // it is for has not been given the other end of the stream yet.
    let frame = Frame::Output {
        params: OutputParams::new(stream, BASE64.encode(bytes)),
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
    Authorized(Box<Caller>),
    /// A nested run asks what the session it was started from may do.
    Inherit(u64),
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
fn precheck(line: &str, holder: impl FnOnce(&str) -> Option<Caller>) -> Precheck {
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
    let Some(caller) = holder(given) else {
        return Precheck::Unauthorized(id);
    };
    if auth.jsonrpc != Some(VERSION) {
        return Precheck::Malformed(id, format!("this socket speaks JSON-RPC {VERSION}"));
    }
    match auth.method {
        Some(METHOD_INVOKE | METHOD_SESSION_RENAME | METHOD_SECRET_RESOLVED) => {}
        Some(METHOD_INHERIT) if caller.is_live() => return Precheck::Inherit(id),
        Some(METHOD_INHERIT) => return Precheck::Unauthorized(id),
        Some(other) => {
            return Precheck::Malformed(
                id,
                format!("{other} is not the method this socket answers"),
            );
        }
        None => {
            return Precheck::Malformed(
                id,
                "the request is not a well-formed command.invoke".to_owned(),
            );
        }
    }
    Precheck::Authorized(Box::new(caller))
}

enum SessionRequest {
    Rename(RenameParams),
    SecretResolved(SecretResolvedParams),
}

/// What one connection's line turned out to be.
enum Parsed {
    Request(u64, Request<InvokeParams>),
    /// A request about the session rather than a command it hosts.
    Session(u64, SessionRequest),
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
    if let Some(method @ (METHOD_SESSION_RENAME | METHOD_SECRET_RESOLVED)) =
        raw.get("method").and_then(serde_json::Value::as_str)
    {
        let params = raw.get("params").cloned().unwrap_or_default();
        let request = if method == METHOD_SESSION_RENAME {
            serde_json::from_value(params).map(SessionRequest::Rename)
        } else {
            serde_json::from_value(params).map(SessionRequest::SecretResolved)
        };
        return match request {
            Ok(request) => Parsed::Session(id, request),
            Err(_) => Parsed::Malformed(id, format!("the request is not a well-formed {method}")),
        };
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
            format!("{} is not the method this socket answers", request.method),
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

/// Whether the invocation asked for the command's own help, and not that of one of
/// its subcommands.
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
    session: Option<Arc<dyn SessionOps>>,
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
                "the working directory {} is not absolute",
                params.cwd
            ));
        }
        let metadata = std::fs::metadata(&path).map_err(|error| {
            format!(
                "the working directory {} is unavailable: {error}",
                params.cwd
            )
        })?;
        if !metadata.is_dir() {
            return Err(format!(
                "the working directory {} is not a directory",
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
    // What an external command starts speaks for whoever invoked it, so it holds
    // that token and not the session's.
    env.insert(TOKEN_ENV.to_owned(), params.token.clone());
    let mut invocation = Invocation::new(params.argv.clone(), cwd).with_env(env);
    if let Some(stdin) = stdin {
        invocation = invocation.with_stdin(stdin);
    }
    if let Some(session) = session {
        invocation = invocation
            .with_read_only(session.read_only())
            .with_session(session);
    }
    Ok(invocation)
}

/// `invocation` with the marker that says its output reaches a model, unless a
/// person ran it.
fn marked(mut invocation: Invocation, person: bool) -> Invocation {
    if person {
        invocation.env.remove(BASH_ENV);
    } else {
        invocation.env.insert(BASH_ENV.to_owned(), "1".to_owned());
    }
    invocation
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

/// What a dispatcher whose `socket` could not be bound says about it.
fn unbound(socket: &Path, error: BindError) -> DispatchError {
    let dir = socket.parent().unwrap_or(Path::new("")).display();
    let socket = socket.display();
    match error {
        BindError::Folder(error) => DispatchError::new(
            format!("the runtime directory {dir} could not be made: {error}"),
            "a session needs a place for its socket; check $SERVO_HOME",
        ),
        BindError::NotPrivate(error) => DispatchError::new(
            format!("the runtime directory {dir} is not private to this user: {error}"),
            "remove it, or point $SERVO_HOME at a directory only you own",
        ),
        BindError::Bind(error) => DispatchError::new(
            format!("the dispatcher socket {socket} could not be bound: {error}"),
            "this is where a session's plugin commands arrive; check the runtime directory",
        ),
        BindError::Restrict(error) => DispatchError::new(
            format!("the dispatcher socket {socket} could not be restricted to this user: {error}"),
            "the runtime directory has to allow owner-only socket permissions",
        ),
    }
}

/// One symlink per command, named after it and pointing at this executable.
///
/// Returns the commands whose name a binary on `PATH` already answers to: a shim
/// using one of those shadows that binary inside the session.
fn install_shims(bin: &Path, names: &[String]) -> io::Result<Vec<Warning>> {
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

    let mut shadowed = Vec::new();
    let on_path = names_read_ahead();
    let may_be_on_path = |name: &str| {
        let names = on_path.as_ref();
        names.is_none_or(|names| names.contains(OsStr::new(name)))
    };
    for name in names {
        let link = bin.join(name);
        let current = std::fs::read_link(&link).ok();
        if current.as_deref() != Some(exe.as_path()) {
            let _ = std::fs::remove_file(&link);
            std::os::unix::fs::symlink(&exe, &link)?;
        }
        // The program finding itself on `PATH` is what was asked for.
        if exe.file_name() != Some(OsStr::new(name))
            && may_be_on_path(name)
            && let Some(found) = find_on_path(name)
        {
            shadowed.push((name, found));
        }
    }
    Ok(shadows(&shadowed).into_iter().collect())
}

/// The warning of the commands that take the place of a program inside sessions, each with
/// that program.
fn shadows(shadowed: &[(&String, PathBuf)]) -> Option<Warning> {
    match shadowed {
        [] => None,
        [(name, found)] => Some(Warning::new(
            format!(
                "the {name} command shadows {} inside sessions",
                found.display()
            ),
            "rename the command, or disable the plugin that hosts it in config",
        )),
        many => {
            let each: Vec<String> = many
                .iter()
                .map(|(name, found)| format!("{name} ({})", found.display()))
                .collect();
            Some(Warning::new(
                format!(
                    "{} commands shadow programs inside sessions: {}",
                    many.len(),
                    joined(&each)
                ),
                "rename the commands, or disable the plugins that host them in config",
            ))
        }
    }
}

/// How long after it was made a list of the names on `PATH` still counts.
const NAMES_STAY: Duration = Duration::from_secs(2);

/// Being made on a thread of its own: when it began, and every name on `PATH`.
type NamesAhead = (Instant, std::thread::JoinHandle<HashSet<OsString>>);

static NAMES_ON_PATH: Mutex<Option<NamesAhead>> = Mutex::new(None);

/// Read which names are on `PATH`, for a process that is about to open a session and still
/// waits to hear which.
pub fn read_path_ahead() {
    let began = Instant::now();
    let path = std::env::var_os("PATH").unwrap_or_default();
    let reading = std::thread::Builder::new().spawn(move || {
        std::env::split_paths(&path)
            .filter_map(|dir| std::fs::read_dir(dir).ok())
            .flat_map(|entries| entries.flatten().map(|entry| entry.file_name()))
            .collect()
    });
    let mut ahead = NAMES_ON_PATH.lock().unwrap_or_else(PoisonError::into_inner);
    *ahead = reading.ok().map(|reading| (began, reading));
}

/// What [`read_path_ahead`] read, once, unless that is too long ago.
fn names_read_ahead() -> Option<HashSet<OsString>> {
    let mut ahead = NAMES_ON_PATH.lock().unwrap_or_else(PoisonError::into_inner);
    let (began, reading) = ahead.take()?;
    (began.elapsed() < NAMES_STAY).then(|| reading.join().ok())?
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
pub(crate) mod tests;
