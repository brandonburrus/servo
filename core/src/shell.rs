//! The shell manager: one `bash -c` per call, wrapped in the rules every executor
//! has to obey.
//!
//! An executor only starts and signals a process. Everything the model can observe
//! about how a command ran is decided here, so a sandboxed and an unsandboxed
//! session behave identically: the timeout and the process-group kill that enforces
//! it, the truncation of long output, the bounded drain that stops `foo &` from
//! holding the call open, and the one-line header a result begins with.
//!
//! Every call starts a fresh `bash`, so nothing survives from the previous one
//! except what a command wrote to disk and what a named shell holds ([`named`]).

mod named;

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::fmt::{self, Write as _};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use servo_agent_sdk::helpers::program;
use servo_agent_sdk::protocol::is_plain;
use servo_agent_sdk::resolve_dir;
use servo_agent_sdk::{
    CallId, Capabilities, Denial, Error, Executor, ExitStatus, FileAccess, Grant, Reaped, Signal,
    SpawnSpec,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWriteExt};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::dispatch::{CallScope, Pass, Root};

use crate::attached_env::{AttachedEnv, Lent};
use crate::background::{Adopted, Background, Berth, JobLog, LogRedaction};
use crate::config::{BashConfig, Config};
use crate::storage::Room;
use crate::supervisor::{GuardFailure, GuardFailureKind, Supervisor};

pub use named::ShellState;
use named::{Channel, Given};
pub(crate) use named::{Kept, NamedShells};

/// How long output keeps being collected once the shell has exited.
///
/// A command that backgrounds a child (`foo &`) hands the pipe to it, so the end of
/// the pipe can arrive much later or never at all. The call is complete when `bash`
/// exits; this window only collects what the child already wrote.
pub const DRAIN: Duration = Duration::from_millis(100);

/// How long a read past [`DRAIN`] gets to show that there is still something to read.
const LATE_WAIT: Duration = Duration::from_millis(5);

/// How many reads past [`DRAIN`] can find something. They are four times what a pipe holds
/// by default, and with [`LATE_WAIT`] they bound what a child that goes on writing can add.
const LATE_READS: usize = 32;

/// How long what a command left in its pipe is still collected.
///
/// [`DRAIN`] bounds the wait for more, and not the time it takes to read what is there: on
/// a busy machine the window can pass while the command's own last words are in the pipe.
pub(crate) struct Closing {
    until: tokio::time::Instant,
    late: usize,
}

impl Closing {
    /// The command has just exited.
    pub(crate) fn new() -> Self {
        Self {
            until: tokio::time::Instant::now() + DRAIN,
            late: 0,
        }
    }

    /// When the collecting ends, unless something is read before.
    pub(crate) fn end(&self) -> tokio::time::Instant {
        self.until.max(tokio::time::Instant::now() + LATE_WAIT)
    }

    /// Something was read. Answers whether to read on.
    pub(crate) fn read(&mut self) -> bool {
        self.late += usize::from(tokio::time::Instant::now() > self.until);
        self.late < LATE_READS
    }
}

/// How long a stopped command gets between SIGINT and SIGKILL.
pub const DEFAULT_GRACE: Duration = Duration::from_secs(2);

/// How much of the pipe is read at a time.
const CHUNK: usize = 8 * 1024;

/// The variable that names the session's own directory.
///
/// Commands get it, and a result names a spilled output through it, so the path
/// the model reads is `$SESSION/outputs/bash-1.txt` rather than an absolute path
/// that says the same thing at four times the width — and, because it is a
/// variable the shell expands, the same text works as a command argument.
pub const SESSION_ENV: &str = "SESSION";

/// The variable that marks a command as one the bash tool spawned.
///
/// The CLI reads it to hide and refuse interfaces meant for a person — an
/// interactive surface, or a command reserved for its owner. It is injected
/// after the strip list, so configuration cannot remove it. This is an implicit
/// guardrail, not containment: a command can still unset it before running
/// `servo`, and the sandbox is what makes a boundary.
pub const BASH_ENV: &str = "SERVO_BASH";

/// The timeout clocks of the calls currently running, keyed by call id.
#[derive(Default)]
pub(crate) struct CallClocks {
    clocks: Mutex<HashMap<CallId, Arc<CallClock>>>,
}

impl CallClocks {
    /// Register the clock for a call that is starting.
    pub(crate) fn register(self: &Arc<Self>, call_id: &CallId) -> ClockRegistration {
        let clock = Arc::new(CallClock::new());
        self.clocks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(call_id.clone(), Arc::clone(&clock));
        ClockRegistration {
            clocks: Arc::clone(self),
            call_id: call_id.clone(),
            clock,
        }
    }

    pub(crate) fn clock(&self, call_id: &CallId) -> Option<Arc<CallClock>> {
        self.clocks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(call_id)
            .cloned()
    }

    /// Pause active timing on every running call, returning the guards that
    /// resume them once dropped.
    pub(crate) fn pause_all(&self) -> Vec<ClockPause> {
        self.clocks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .values()
            .filter_map(|clock| clock.pause())
            .collect()
    }
}

/// Keeps a call's clock registered until the call is over.
pub(crate) struct ClockRegistration {
    clocks: Arc<CallClocks>,
    call_id: CallId,
    clock: Arc<CallClock>,
}

impl ClockRegistration {
    pub(crate) fn clock(&self) -> &CallClock {
        &self.clock
    }

    /// The same clock, for a command that may pause it.
    pub(crate) fn shared(&self) -> Arc<CallClock> {
        Arc::clone(&self.clock)
    }
}

impl Drop for ClockRegistration {
    fn drop(&mut self) {
        self.clocks
            .clocks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.call_id);
    }
}

/// A call's timeout budget, measured only while the call is not waiting on its
/// owner.
///
/// A question pauses the clock; the shell deadline watches this clock instead
/// of wall time so a call is not killed while the owner is deciding. Active
/// timing excludes every pause, and re-arming for a rerun starts a fresh budget.
#[derive(Debug)]
pub(crate) struct CallClock {
    state: Mutex<ClockState>,
    changed: watch::Sender<u64>,
}

#[derive(Debug)]
struct ClockState {
    budget: Duration,
    epoch: u64,
    armed: bool,
    expired: bool,
    pauses: usize,
    /// Active time accumulated before the current running stretch.
    accumulated: Duration,
    /// When the current active stretch began, if the clock is running.
    running_since: Option<Instant>,
}

impl CallClock {
    fn new() -> Self {
        let (changed, _) = watch::channel(0);
        Self {
            state: Mutex::new(ClockState {
                budget: Duration::ZERO,
                epoch: 0,
                armed: false,
                expired: false,
                pauses: 0,
                accumulated: Duration::ZERO,
                running_since: None,
            }),
            changed,
        }
    }

    fn notify(&self) {
        self.changed
            .send_modify(|version| *version = version.wrapping_add(1));
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, ClockState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Start a fresh budget for this run.
    pub(crate) fn arm(&self, budget: Duration) {
        let mut state = self.lock();
        state.budget = budget;
        state.epoch = state.epoch.wrapping_add(1);
        state.armed = true;
        state.expired = false;
        state.pauses = 0;
        state.accumulated = Duration::ZERO;
        state.running_since = Some(Instant::now());
        drop(state);
        self.notify();
    }

    /// Active time this run has taken so far, excluding time paused on a
    /// question.
    pub(crate) fn elapsed(&self) -> Duration {
        let state = self.lock();
        let active = state
            .running_since
            .map_or(Duration::ZERO, |since| since.elapsed());
        state.accumulated + active
    }

    /// Pause active timing, returning a guard that resumes it once.
    ///
    /// `None` when there is no armed run or it has already expired, so a
    /// question asked outside a running call does not disturb the clock.
    pub(crate) fn pause(self: &Arc<Self>) -> Option<ClockPause> {
        let mut state = self.lock();
        if !state.armed || state.expired {
            return None;
        }
        if state.pauses == 0
            && let Some(since) = state.running_since.take()
        {
            state.accumulated += since.elapsed();
        }
        state.pauses += 1;
        let epoch = state.epoch;
        drop(state);
        self.notify();
        Some(ClockPause {
            clock: Arc::clone(self),
            epoch,
            resume: true,
        })
    }

    fn resume(&self, epoch: u64) {
        let mut state = self.lock();
        if state.epoch != epoch || !state.armed || state.pauses == 0 {
            return;
        }
        state.pauses -= 1;
        if state.pauses == 0 && !state.expired {
            state.running_since = Some(Instant::now());
        }
        drop(state);
        self.notify();
    }

    /// Resolve when active time reaches the budget.
    pub(crate) async fn wait_expired(&self) {
        let mut changed = self.changed.subscribe();
        loop {
            let remaining = {
                let mut state = self.lock();
                if !state.armed {
                    return;
                }
                if state.expired {
                    return;
                }
                if state.pauses > 0 {
                    None
                } else {
                    let active = state
                        .running_since
                        .map_or(Duration::ZERO, |since| since.elapsed());
                    let used = state.accumulated + active;
                    if used >= state.budget {
                        state.expired = true;
                        return;
                    }
                    Some(state.budget - used)
                }
            };
            match remaining {
                None => {
                    if changed.changed().await.is_err() {
                        return;
                    }
                }
                Some(left) => {
                    tokio::select! {
                        () = tokio::time::sleep(left) => {}
                        result = changed.changed() => {
                            if result.is_err() {
                                return;
                            }
                        }
                    }
                }
            }
        }
    }
}

/// A pause on a call's timeout clock, resumed exactly once on drop.
pub(crate) struct ClockPause {
    clock: Arc<CallClock>,
    epoch: u64,
    resume: bool,
}

impl Drop for ClockPause {
    fn drop(&mut self) {
        if self.resume {
            self.resume = false;
            self.clock.resume(self.epoch);
        }
    }
}

/// The longest a piece of output waits before a frontend sees it.
///
/// A command that writes continuously would otherwise produce one broadcast per
/// read, which is thousands a second and more than a terminal can draw.
const LIVE_FLUSH: Duration = Duration::from_millis(50);

/// How much output is handed over at once, however fast it arrives.
const LIVE_BYTES: usize = 16 * 1024;

/// Where a command's output goes while it is still running.
///
/// The call is best-effort by design: it carries text a frontend draws and the
/// log never keeps, so a tap that drops a piece loses nothing but the drawing.
/// What the model reads, and what the log records, is the whole output the call
/// returns.
pub trait OutputTap: Send + Sync {
    /// One piece of output, already decoded and coalesced.
    fn output(&self, data: &str);
}

/// What the manager needs that the model does not supply.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShellSettings {
    /// Where a command runs when it names no `dir`.
    pub workspace_root: PathBuf,
    /// The home directory `~` in `dir` expands to.
    pub home: Option<PathBuf>,
    /// The timeout when the model names none.
    pub default_timeout_s: u64,
    /// The ceiling a requested timeout is clamped to.
    pub max_timeout_s: u64,
    /// Output bytes returned inline before truncation.
    pub inline_output_bytes: usize,
    /// Output lines returned inline before truncation.
    pub inline_output_lines: usize,
    /// Most bytes a spilled output saves; more is counted but not written.
    pub max_output_bytes: usize,
    /// Where the full output of a truncated or binary result is saved.
    ///
    /// `None` means nothing is saved, so a result can only name what it left
    /// out. A session sets this to its own `outputs/` directory.
    pub outputs_dir: Option<PathBuf>,
    /// The session's private temporary directory, exported as `TMPDIR`.
    ///
    /// `None` leaves the inherited value in place for tests and callers with no
    /// session.
    pub temp_dir: Option<PathBuf>,
    /// The session's own directory, exported as `$SESSION`.
    ///
    /// `None` means this shell belongs to no session — a test, or the reconcile
    /// that settles a killed servo's commands — so a result names a spilled file
    /// by its path and commands get no `$SESSION`.
    pub session_dir: Option<PathBuf>,
    /// Where a running command's process group is recorded, so a servo killed
    /// mid-command can be reconciled on the next resume.
    ///
    /// `None` means nothing is recorded, and a command that outlives this process
    /// is never accounted for. A session sets this to its own `run/` directory.
    pub guard_dir: Option<PathBuf>,
    /// Variables removed from every command's environment.
    pub strip: Vec<String>,
    /// Variables inherited from the caller's environment; everything else is
    /// withheld unless it is added by servo itself.
    pub env_allow: Vec<String>,
    /// Variables added on top of the caller's environment.
    pub extra_env: Vec<(String, String)>,
    /// How long a stopped command gets between SIGINT and SIGKILL.
    pub grace: Duration,
}

impl ShellSettings {
    /// The defaults from `spec/tech/agent-loop.md`, rooted at `workspace_root`.
    pub fn new(workspace_root: impl Into<PathBuf>) -> Self {
        let bash = BashConfig::default();
        Self {
            workspace_root: workspace_root.into(),
            home: None,
            default_timeout_s: bash.default_timeout_s,
            max_timeout_s: bash.max_timeout_s,
            inline_output_bytes: bash.inline_output_bytes,
            inline_output_lines: bash.inline_output_lines,
            max_output_bytes: bash.max_output_bytes,
            outputs_dir: None,
            temp_dir: None,
            session_dir: None,
            guard_dir: None,
            strip: bash.env_strip,
            env_allow: servo_agent_sdk::default_env_allow(),
            extra_env: Vec::new(),
            grace: DEFAULT_GRACE,
        }
    }

    /// The settings a session runs with: the spec's defaults, plus a withholding
    /// entry for every variable a provider named as its key.
    ///
    /// A command inherits the environment, so without this a `bash -c env` would
    /// hand the model the key servo itself uses.
    #[must_use]
    pub fn from_config(config: &Config, workspace_root: impl Into<PathBuf>) -> Self {
        let mut settings = Self::new(workspace_root);
        settings.default_timeout_s = config.bash.default_timeout_s;
        settings.max_timeout_s = config.bash.max_timeout_s;
        settings.inline_output_bytes = config.bash.inline_output_bytes;
        settings.inline_output_lines = config.bash.inline_output_lines;
        settings.max_output_bytes = config.bash.max_output_bytes;
        settings.strip.extend(config.secret_env_names());
        settings.strip.sort();
        settings.strip.dedup();
        settings.env_allow = config.sandbox.env_allow.clone();
        settings
    }
}

/// One `bash` call, as the model wrote it and as the loop has defaulted it.
#[derive(Clone, Copy, Debug)]
pub struct ShellCall<'a> {
    /// The call's id. It names the file the full output is saved to, and
    /// nothing else.
    pub call_id: &'a str,
    /// The command text, handed to `bash -c`.
    pub command: &'a str,
    /// Where to run it. `None` is the workspace root.
    pub dir: Option<&'a str>,
    /// The requested timeout. `None` is `bash.default_timeout_s`.
    pub timeout_s: Option<u64>,
    /// What this one run is allowed beyond the executor's policy.
    pub grant: Option<&'a Grant>,
    /// How the executor's file rules apply to this run. `None` holds them all.
    pub files: Option<&'a FileAccess>,
    /// Report what the sandbox refused even when the command succeeded, because
    /// `rm guarded || true` hides the refusal it ran into.
    pub watch_files: bool,
    /// Variables this run gets in place of the shell's own of the same name.
    pub env: &'a [(String, String)],
    /// The named shell to run in, as its last command left it. `None` starts clean
    /// and reports nothing.
    pub named: Option<&'a ShellState>,
    /// Told which process the command runs as.
    pub(crate) root: Option<&'a Root>,
    /// Have the command go on as a background job at the default timeout, rather than
    /// kill it. A `timeout_s` of its own still does.
    pub(crate) soft: Option<&'a Handover<'a>>,
}

/// What a command that outlives the default timeout is as a background job.
#[derive(Debug)]
pub(crate) struct Handover<'a> {
    /// What the job is called, redacted.
    pub(crate) label: String,
    /// The command as its record shows it, redacted.
    pub(crate) line: String,
    /// What the commands in it are allowed.
    pub(crate) scope: Option<&'a CallScope>,
}

impl<'a> ShellCall<'a> {
    /// Run `command` as `call_id`, in the workspace, for the default time.
    #[must_use]
    pub fn new(call_id: &'a str, command: &'a str) -> Self {
        Self {
            call_id,
            command,
            dir: None,
            timeout_s: None,
            grant: None,
            files: None,
            watch_files: false,
            env: &[],
            named: None,
            root: None,
            soft: None,
        }
    }
}

/// Why the manager stopped a command itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stop {
    /// The timeout expired.
    Timeout,
    /// The turn was cancelled.
    Cancelled,
}

/// What one call produced.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// What the sandbox refused a command that failed on its own.
    pub denials: Vec<Denial>,
    /// How the shell exited.
    pub status: ExitStatus,
    /// Set when the manager stopped it rather than it finishing on its own.
    pub stopped: Option<Stop>,
    /// Wall time from spawn to exit.
    pub duration: Duration,
    /// The directory the command actually ran in.
    pub cwd: PathBuf,
    /// The output, decoded and cut to the inline limits, still carrying whatever
    /// terminal sequences the command wrote: the surface draws them, and the copy
    /// the model reads is stripped where the result text is built.
    pub output: String,
    /// Set when `output` is a shortened view of what the command wrote.
    pub truncation: Option<Truncation>,
    /// Where the full output was saved, when anything was left out of `output`.
    pub output_path: Option<PathBuf>,
    /// Set when `output` is a shortened view and the full output could not be
    /// saved. The command still ran; `output` carries the reason inline.
    pub output_warning: Option<String>,
    /// Bytes the command wrote, before the inline limits applied.
    pub output_bytes: u64,
    /// Lines the command wrote, before the inline limits applied.
    pub output_lines: u64,
    /// The output was mostly NUL or invalid bytes, so `output` describes it
    /// instead of showing it.
    pub binary: bool,
    /// For a call in a named shell, what it leaves for the next one, or why that
    /// is not known.
    pub state: Option<Result<ShellState, String>>,
    /// The background job the command goes on as. It has not exited, so `status` says
    /// nothing, and `output` is what it wrote until now.
    pub job: Option<String>,
}

impl Outcome {
    /// The one-line header a tool result starts with.
    ///
    /// `exit=0 1.2s` is the common shape; a signal and a timeout appear only when
    /// they happened. A cancelled call never produces a result at all — the loop
    /// ends the turn instead — so cancellation has no spelling here.
    pub fn header(&self) -> String {
        if let Some(job) = &self.job {
            return format!("running job={job} {:.1}s", self.duration.as_secs_f64());
        }
        result_header(
            self.status.code_or_signal(),
            self.status.signal,
            self.stopped == Some(Stop::Timeout),
            self.duration.as_millis() as u64,
        )
    }

    /// The text the model reads: the header, then the output.
    pub fn result(&self) -> String {
        let mut text = self.header();
        if !self.output.is_empty() {
            text.push('\n');
            text.push_str(&self.output);
        }
        text
    }
}

/// How much of a command's output was left out of the result.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Truncation {
    /// Lines dropped from the middle.
    pub omitted_lines: usize,
    /// Bytes dropped from the middle.
    pub omitted_bytes: usize,
}

/// The header a tool result starts with, built from the fields the log records
/// rather than from an [`Outcome`], so a folded result and a live one read the
/// same.
#[must_use]
pub fn result_header(
    exit_code: i32,
    signal: Option<i32>,
    timed_out: bool,
    duration_ms: u64,
) -> String {
    let mut header = format!("exit={exit_code}");
    if let Some(signal) = signal {
        let _ = write!(header, " signal={signal}");
    }
    if timed_out {
        header.push_str(" timeout");
    }
    let _ = write!(header, " {:.1}s", duration_ms as f64 / 1000.0);
    header
}

/// Why a call produced no result at all.
#[derive(Debug)]
pub enum ShellError {
    /// `dir` is not an existing directory, so nothing ran.
    NoSuchDirectory(PathBuf),
    /// The folder a named shell was left in is gone, so nothing ran.
    ShellFolderGone(PathBuf),
    /// The process record could not be written, so the command was stopped
    /// instead of run unrecorded.
    NoProcessRecord { path: PathBuf, error: Error },
    /// The executor could not start, signal, or wait on the process.
    Executor(Error),
}

impl fmt::Display for ShellError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoSuchDirectory(path) => write!(
                f,
                "{} is not a directory, so the command did not run",
                path.display()
            ),
            Self::ShellFolderGone(path) => write!(
                f,
                "{}, the folder this shell is in, no longer exists, so the command did not \
                 run. Pass `dir` to run it somewhere else",
                path.display()
            ),
            Self::NoProcessRecord { path, error } => write!(
                f,
                "the command was launched and then stopped because its process record \
                 could not be written to {}: {error}. It may already have had \
                 effects, so check before running it again",
                path.display()
            ),
            Self::Executor(error) => write!(f, "the command could not be run: {error}"),
        }
    }
}

impl std::error::Error for ShellError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::NoSuchDirectory(_) | Self::ShellFolderGone(_) => None,
            Self::NoProcessRecord { error, .. } | Self::Executor(error) => Some(error),
        }
    }
}

/// What one reconcile pass found.
#[derive(Debug, Default)]
pub struct Reconciled {
    /// Outcomes for records the executor reached a verdict on.
    pub reaped: Vec<Reaped>,
    /// Records whose reconciliation failed, as human-readable lines. Each one
    /// names a command that may still be running, so it has to reach the person
    /// rather than being dropped.
    pub failed: Vec<String>,
}

/// Runs one `bash` call through an executor.
pub struct Shell {
    executor: Arc<dyn Executor>,
    settings: ShellSettings,
    env: Vec<(String, String)>,
    /// The variables in `env` that Servo sets itself, `PATH` aside.
    own: BTreeSet<String>,
    /// The `bash` every command runs in.
    program: String,
    /// What each command has of a surface's environment instead.
    lent: Lent,
    /// The session's background process service, when this shell belongs to a session.
    background: Option<Arc<Background>>,
    /// Whether there is room to save a command's whole output.
    room: Option<Arc<Room>>,
}

impl fmt::Debug for Shell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Shell")
            .field("executor", &self.executor.id())
            .field("settings", &self.settings)
            .finish_non_exhaustive()
    }
}

impl Shell {
    /// This shell for a command a person ran, which carries no agent marker: the
    /// CLI refuses it nothing, and what it prints is redacted like any other
    /// command's (ADR-0074).
    pub(crate) fn for_person(&self) -> Self {
        let mut env = self.env.clone();
        env.retain(|(name, _)| name != BASH_ENV);
        Self {
            executor: Arc::clone(&self.executor),
            settings: self.settings.clone(),
            env,
            own: self.own.clone(),
            program: self.program.clone(),
            lent: self.lent.clone(),
            background: self.background.clone(),
            room: self.room.clone(),
        }
    }

    /// What confines this shell's commands: the executor's live posture.
    #[must_use]
    pub fn posture(&self) -> servo_agent_sdk::SandboxPosture {
        self.executor.posture()
    }

    /// What this shell's commands run in, and the environment they have.
    pub(crate) fn confinement(&self) -> (Arc<dyn Executor>, Vec<(String, String)>) {
        (Arc::clone(&self.executor), self.env.clone())
    }

    /// The `bash` its commands run in.
    pub(crate) fn program(&self) -> &str {
        &self.program
    }

    /// Keep the variables `names` out of every command from here on.
    pub(crate) fn withhold(&mut self, names: Vec<String>) {
        // The environment is already built, so it is what has to lose them.
        self.env.retain(|(name, _)| !names.contains(name));
        self.lent.withhold(&names);
        if let Some(background) = &self.background {
            background.withhold(&names);
        }
        self.settings.strip.extend(names);
        self.settings.strip.sort();
        self.settings.strip.dedup();
    }

    /// A shell over `executor`, with the environment servo was started with.
    pub fn new(executor: Arc<dyn Executor>, settings: ShellSettings) -> Self {
        Self::with_env(executor, settings, crate::env::inherited())
    }

    /// A shell over `executor` with an explicit base environment.
    ///
    /// A test passes its own so a variable on the machine running the tests cannot
    /// change the result; a session passes what it inherited.
    pub fn with_env(
        executor: Arc<dyn Executor>,
        settings: ShellSettings,
        base: impl IntoIterator<Item = (String, String)>,
    ) -> Self {
        // Before Servo runs anything itself for this session, which it must not take from
        // where the session's commands can write.
        let writable = executor.posture().writable_paths;
        let own = [
            Some(settings.workspace_root.clone()),
            settings.temp_dir.clone(),
        ];
        program::keep_out(writable.into_iter().chain(own.into_iter().flatten()));

        // The session's own variables and the bash-tool marker go in with the
        // caller's extras rather than after the environment is built, so a strip
        // cannot take `$SESSION` away from a result that names a file through it
        // or `SERVO_BASH` away from the CLI it guards.
        let mut extra = settings.extra_env.clone();
        if let Some(dir) = &settings.session_dir {
            extra.push((SESSION_ENV.to_owned(), dir.display().to_string()));
        }
        if let Some(dir) = &settings.temp_dir {
            extra.push(("TMPDIR".to_owned(), dir.display().to_string()));
        }
        extra.push((BASH_ENV.to_owned(), "1".to_owned()));
        let env = command_env(base, &settings.env_allow, &settings.strip, &extra);
        let work = settings.workspace_root.clone();
        let lent = Lent::of(|name| {
            servo_agent_sdk::env_allowed(name, &settings.env_allow)
                && !settings.strip.iter().any(|stripped| stripped == name)
                && !extra.iter().any(|(set, _)| set == name)
        });
        let background = settings
            .session_dir
            .as_deref()
            .map(|dir| Background::new(executor.clone(), env.clone(), settings.grace, dir));
        let own = extra
            .into_iter()
            .map(|(name, _)| name)
            .chain(QUIET.iter().map(|(name, _)| (*name).to_owned()))
            .filter(|name| name != "PATH")
            .collect();
        Self {
            executor,
            settings,
            env,
            own,
            program: find_bash(std::env::var_os("PATH").as_deref(), &work),
            lent,
            background,
            room: None,
        }
    }

    /// Save no whole output while `room` says that the disk is full.
    pub(crate) fn set_room(&mut self, room: Arc<Room>) {
        self.room = Some(room);
    }

    /// Have the commands and jobs that start from now on reach the person where the surfaces
    /// of `attached` are.
    pub(crate) fn lent_by(&mut self, attached: AttachedEnv) {
        self.lent.lent_by(attached);
        if let Some(background) = &self.background {
            background.lend(self.lent.clone());
        }
    }

    /// The `PATH` this shell's commands are found on.
    pub(crate) fn path(&self) -> Option<&str> {
        self.env
            .iter()
            .rev()
            .find(|(name, _)| name == "PATH")
            .map(|(_, value)| value.as_str())
    }

    /// The `PATH` a command in the named shell `state` is found on.
    pub(crate) fn path_in(&self, state: &ShellState) -> Option<String> {
        self.given(&self.env)
            .env_in(state, Path::new("/"))
            .into_iter()
            .find(|(name, _)| name == "PATH")
            .map(|(_, value)| value)
    }

    /// The environment of a command that starts now, before it is anything of its own.
    fn env_now(&self) -> Vec<(String, String)> {
        self.lent.over(self.env.clone())
    }

    /// What a named shell is given of `env`, which is the [`env_now`](Self::env_now) of a
    /// command. What a surface lends is given anew to each one, so no shell keeps it.
    fn given<'a>(&'a self, env: &'a [(String, String)]) -> Given<'a> {
        let bin = self.settings.session_dir.as_ref().and_then(|dir| {
            let first = self.path()?.split(':').next()?;
            (Path::new(first) == dir.join("bin")).then_some(first)
        });
        Given {
            env,
            own: &self.own,
            strip: &self.settings.strip,
            bin,
        }
    }

    /// Where a call that names `dir` starts, in the named shell `state` if any.
    ///
    /// `dir` is relative to the workspace in a named shell too, and `~` in it is the
    /// shell's.
    pub(crate) fn start_dir(&self, dir: Option<&str>, state: Option<&ShellState>) -> PathBuf {
        if let (None, Some(folder)) = (dir, state.and_then(ShellState::folder)) {
            return folder.to_path_buf();
        }
        let home = match state {
            Some(state) => state.home(self.settings.home.as_deref()),
            None => self.settings.home.clone(),
        };
        resolve_dir(&self.settings.workspace_root, dir, home.as_deref())
    }

    /// The session's background process service, when this shell belongs to a
    /// session.
    #[must_use]
    pub fn background(&self) -> Option<Arc<Background>> {
        self.background.clone()
    }

    /// Adopt a background service that survived a reload, updating its
    /// configuration from this shell without disturbing its live jobs.
    pub(crate) fn adopt_background(&mut self, existing: Option<Arc<Background>>) {
        if let Some(background) = existing {
            background.reconfigure(self.executor.clone(), self.env.clone(), self.settings.grace);
            background.lend(self.lent.clone());
            self.background = Some(background);
        }
    }

    /// What one call needs to know: the directory it runs in and how long it gets.
    pub fn settings(&self) -> &ShellSettings {
        &self.settings
    }

    /// The narrow grant the executor offers for `denials`.
    pub(crate) fn grant_for(&self, denials: &[Denial]) -> Option<Capabilities> {
        self.executor.grant_for(denials)
    }

    /// The timeout a call actually gets, after the clamp.
    ///
    /// The same number `run` enforces, so the log records the budget that was in
    /// force rather than the one the model asked for.
    #[must_use]
    pub fn applied_timeout_s(&self, requested: Option<u64>) -> u64 {
        applied_timeout(
            requested,
            self.settings.default_timeout_s,
            self.settings.max_timeout_s,
        )
    }

    /// Run one call and wait for it.
    ///
    /// `cancel` is the turn's token. When it fires the command is stopped the same
    /// way a timeout stops it, and the outcome says so.
    pub async fn run(
        &self,
        call: ShellCall<'_>,
        cancel: &CancellationToken,
    ) -> Result<Outcome, ShellError> {
        self.run_with(call, cancel, None).await
    }

    /// Run one call, handing its output to `live` as it arrives.
    ///
    /// The tap sees the same bytes the call collects, decoded and coalesced, and
    /// it sees them while the command is still running. Everything else is what
    /// [`Shell::run`] does.
    pub async fn run_with(
        &self,
        call: ShellCall<'_>,
        cancel: &CancellationToken,
        live: Option<&dyn OutputTap>,
    ) -> Result<Outcome, ShellError> {
        self.run_with_clock_and_redaction(call, cancel, live, None, None)
            .await
    }

    /// Run one call with the session's redaction active for any spilled output.
    pub(crate) async fn run_with_redaction(
        &self,
        call: ShellCall<'_>,
        cancel: &CancellationToken,
        live: Option<&dyn OutputTap>,
        redaction: Option<&crate::plugins::RedactionPass>,
    ) -> Result<Outcome, ShellError> {
        self.run_with_clock_and_redaction(call, cancel, live, redaction, None)
            .await
    }

    /// Run one call with a timeout clock that pauses while a question waits.
    #[cfg(test)]
    pub(crate) async fn run_with_clock(
        &self,
        call: ShellCall<'_>,
        cancel: &CancellationToken,
        live: Option<&dyn OutputTap>,
        clock: Option<&CallClock>,
    ) -> Result<Outcome, ShellError> {
        self.run_with_clock_and_redaction(call, cancel, live, None, clock)
            .await
    }

    /// Whether a call can start a program, and not only one of the session's commands.
    pub(crate) fn runs_programs(&self) -> bool {
        self.executor.runs_programs()
    }

    /// Run one call with both the session's redaction and its timeout clock.
    pub(crate) async fn run_with_clock_and_redaction(
        &self,
        call: ShellCall<'_>,
        cancel: &CancellationToken,
        live: Option<&dyn OutputTap>,
        redaction: Option<&crate::plugins::RedactionPass>,
        clock: Option<&CallClock>,
    ) -> Result<Outcome, ShellError> {
        // A folder to start in, and a shell that keeps it, are for programs.
        let has_shell = self.runs_programs();
        let call = ShellCall {
            named: call.named.filter(|_| has_shell),
            dir: call.dir.filter(|_| has_shell),
            ..call
        };
        let cwd = self.start_dir(call.dir, call.named);
        if !cwd.is_dir() {
            let left_there =
                call.dir.is_none() && call.named.is_some_and(|state| state.folder().is_some());
            return Err(if left_there {
                ShellError::ShellFolderGone(cwd)
            } else {
                ShellError::NoSuchDirectory(cwd)
            });
        }
        let budget = Duration::from_secs(self.applied_timeout_s(call.timeout_s));

        let given = self.env_now();
        let env = self.env_for(&given, &call, &cwd);
        // A command whose state cannot be kept still runs, and its result says so.
        let channel = call.named.map(|_| self.channel());
        let command = match &channel {
            Some(Ok(channel)) => channel.script(call.command),
            _ => call.command.to_owned(),
        };
        let mut child = self.start_child(&call, command, env.clone(), &cwd).await?;
        let mut output = child.output();
        let started = Instant::now();
        if let Some(clock) = clock {
            clock.arm(budget);
        }

        let mut capture = Capture::new(
            self.settings.inline_output_bytes,
            self.settings.inline_output_lines,
            self.settings.max_output_bytes as u64,
            self.settings.outputs_dir.clone(),
            redaction.cloned(),
        );
        capture.room = self.room.clone();
        let mut live = Live::new(live);
        let deadline = async move {
            match clock {
                Some(clock) => clock.wait_expired().await,
                None => tokio::time::sleep(budget).await,
            }
        };
        let ended = run_to_exit(
            &mut child,
            output.as_mut(),
            &mut capture,
            cancel,
            &mut live,
            deadline,
        )
        .await?;
        let soft = call.soft.filter(|_| call.timeout_s.is_none());
        if let (Ended::Stopped(Stop::Timeout), Some(soft)) = (&ended, soft) {
            let ran = clock.map_or_else(|| started.elapsed(), CallClock::elapsed);
            if let Some(berth) = self.berth(&mut child, soft, ran).await {
                live.flush(true);
                return Ok(self
                    .go_on(berth, (child, output), capture, (soft, channel), (ran, cwd))
                    .await);
            }
        }
        let (status, stopped) = match ended {
            Ended::Exited(status) => (status, None),
            Ended::Stopped(stop) => (
                self.stop_reading(&mut child, output.as_mut(), &mut capture, &mut live)
                    .await?,
                Some(stop),
            ),
        };
        // A granted command takes its whole group with it: a child left in the
        // background would keep what was granted for this one run. An error
        // means the group is already empty.
        if call.grant.is_some() {
            let _ = child.signal_group(Signal::Kill);
        }
        drain(output.as_mut(), &mut capture, &mut live).await;
        // Whatever the tap was still holding is the last thing the command wrote,
        // so it goes out before the call reports: a frontend that draws the result
        // after the output cannot end up with the output arriving behind it.
        live.flush(true);
        let duration = clock.map_or_else(|| started.elapsed(), CallClock::elapsed);

        let outcome = self
            .outcome(
                &mut child,
                capture,
                (status, stopped),
                duration,
                cwd,
                call.watch_files,
            )
            .await;
        let outcome = Outcome {
            state: match (call.named, channel) {
                (Some(before), Some(channel)) => Some(
                    Self::state_after(channel, before, self.given(&given), &env, &call, &outcome)
                        .await,
                ),
                _ => None,
            },
            ..outcome
        };
        // The record is the last thing the call lets go of: everything else it
        // does has finished, so a killed servo that finds the record still here
        // has the whole call to reconcile and not a half-written one. A record
        // left behind by a call that returned an error above names a group that
        // was already stopped or waited on, and the next resume reads it as such.
        // A `kill -9` between the save and this delete is the one window left,
        // and recovery's no-verdict note is what covers it.
        child.disarm();
        Ok(outcome)
    }

    /// The job that a command which reached the default timeout can go on as. `None` when
    /// it cannot, and then it is stopped as any other.
    async fn berth(
        &self,
        child: &mut Supervisor,
        soft: &Handover<'_>,
        ran: Duration,
    ) -> Option<Berth<'_>> {
        let adopted = Adopted {
            label: soft.label.clone(),
            line: soft.line.clone(),
            ran,
        };
        self.background.as_ref()?.berth(child, adopted).await.ok()
    }

    /// Have the command go on as the job of `berth`, whose log starts with what it has
    /// written already.
    async fn go_on(
        &self,
        mut berth: Berth<'_>,
        (child, output): (Supervisor, Box<dyn AsyncRead + Send + Unpin>),
        capture: Capture,
        (soft, channel): (&Handover<'_>, Option<Result<Channel, String>>),
        (ran, cwd): (Duration, PathBuf),
    ) -> Outcome {
        let id = berth.id().to_owned();
        let path = berth.log_path();
        // The child is still this call's here, so one that is dropped stops it.
        let (log, redaction) = berth.log();
        let view = capture.hand_over(log, redaction).await;
        // What a command in a named shell reports has to have somewhere to go, or it
        // would wait there when it ends.
        let held: (Option<Pass>, _) = (soft.scope.map(CallScope::hand_over), channel);
        let named = held.1.is_some();
        berth.take(child, output, Box::new(held));
        let shortened = view.binary || view.truncation.is_some();
        Outcome {
            denials: Vec::new(),
            status: ExitStatus::new(None, None),
            stopped: None,
            duration: ran,
            cwd,
            output: view.text(Some(&self.named(&path)), None),
            truncation: view.truncation,
            output_path: shortened.then_some(path),
            output_warning: None,
            output_bytes: view.bytes,
            output_lines: view.lines,
            binary: view.binary,
            state: named.then(|| Err(format!("the command became job {id}"))),
            job: Some(id),
        }
    }

    /// The pipe a command in a named shell reports through, in the session's scratch
    /// directory, which is the one place a sandbox lets every command write.
    fn channel(&self) -> Result<Channel, String> {
        let dir = self.settings.temp_dir.as_deref();
        dir.ok_or_else(|| "this session has no folder for its report".to_owned())
            .and_then(|dir| {
                Channel::open(dir)
                    .map_err(|error| format!("the pipe for its report could not be made: {error}"))
            })
    }

    /// What a command in a named shell leaves for the next one, or why that is not
    /// known.
    async fn state_after(
        channel: Result<Channel, String>,
        before: &ShellState,
        given: Given<'_>,
        sent: &[(String, String)],
        call: &ShellCall<'_>,
        outcome: &Outcome,
    ) -> Result<ShellState, String> {
        let channel = channel?;
        // It was stopped partway, so what it says is where it happened to be.
        match outcome.stopped {
            Some(Stop::Timeout) => return Err("the command timed out".to_owned()),
            Some(Stop::Cancelled) => return Err("the command was interrupted".to_owned()),
            None => {}
        }
        let Some(report) = channel.report().await? else {
            return Err(match outcome.status.signal {
                Some(_) => "the command was killed",
                None => "the command did not report it, as after `exec` or its own exit trap",
            }
            .to_owned());
        };
        given.state_after(report, sent, call.env, before)
    }

    /// The environment `call` runs with in `cwd`: what it is `given`, with its own in place
    /// of the variables it names.
    fn env_for(
        &self,
        given: &[(String, String)],
        call: &ShellCall<'_>,
        cwd: &Path,
    ) -> Vec<(String, String)> {
        let own = call.env;
        let mut env = match call.named {
            Some(state) => self.given(given).env_in(state, cwd),
            None => given.to_vec(),
        };
        env.retain(|(name, _)| !own.iter().any(|(replaced, _)| replaced == name));
        env.extend(own.iter().cloned());
        env
    }

    /// Spawn the call's `bash` in `cwd` and record its process group.
    async fn start_child(
        &self,
        call: &ShellCall<'_>,
        command: String,
        env: Vec<(String, String)>,
        cwd: &Path,
    ) -> Result<Supervisor, ShellError> {
        // Whatever the executor has to wait for before a spawn, waited for here
        // rather than inside the synchronous spawn, on a runtime that is also
        // drawing a surface.
        self.executor.prepare().await;
        if let Some(root) = call.root {
            root.starting();
        }
        let child = self
            .executor
            .spawn(
                SpawnSpec::new(&self.program, cwd.to_path_buf())
                    // The last word is what its messages call the shell.
                    .with_args(vec!["-c".to_owned(), command, "bash".to_owned()])
                    .with_env(env)
                    .with_command_id(Some(call.call_id.to_owned()))
                    .with_grant(call.grant.cloned())
                    .with_files(call.files.cloned().unwrap_or_default()),
            )
            .map_err(ShellError::Executor)?;
        let pid = child.process_id();
        // The record is written as the very first thing after `spawn` returns:
        // before any output is read, before the child is asked for anything else,
        // and before stdin could be written. That ordering is the invariant, not an
        // accident -- until the record exists a killed servo has no way to find this
        // group. The shell cannot close the gap between `spawn` returning and the
        // write landing without a supervisor process, so it keeps that gap to one
        // write and nothing else.
        let child = Supervisor::start(child, self.settings.guard_dir.as_deref())
            .await
            .map_err(unrecorded)?;
        if let Some(root) = call.root {
            root.started(pid);
        }
        Ok(child)
    }

    /// What a command that has exited or been stopped reports.
    #[allow(clippy::too_many_arguments)]
    async fn outcome(
        &self,
        child: &mut Supervisor,
        capture: Capture,
        (status, stopped): (ExitStatus, Option<Stop>),
        duration: Duration,
        cwd: PathBuf,
        watch_files: bool,
    ) -> Outcome {
        let finished = capture.finish().await;
        let view = finished.view;
        let output_path = finished.path;
        let output_warning = finished.warning;
        // The shell is told where the file is; the model is told how to name it.
        let named = output_path.as_deref().map(|path| self.named(path));
        let denials = if stopped.is_none() && (watch_files || !status.success()) {
            child.denials().await
        } else {
            Vec::new()
        };
        Outcome {
            denials,
            status,
            stopped,
            duration,
            cwd,
            output: view.text(named.as_deref(), output_warning.as_deref()),
            truncation: view.truncation,
            output_path,
            output_warning,
            output_bytes: view.bytes,
            output_lines: view.lines,
            binary: view.binary,
            state: None,
            job: None,
        }
    }

    /// Save the whole output as `outputs/bash-<n>.txt` so the model can read
    /// what the inline limits left out.
    ///
    /// The name is the sequence, not the call id: an id is long, model-supplied,
    /// and would have to be reduced to characters a file name can hold, while a
    /// counted name is short on screen, the same width every time, and cannot
    /// name a path outside the directory at all. An existing file is never
    /// overwritten, so every earlier result's path still points at what it saw.
    ///
    /// `Ok(None)` means no output directory was configured, so nothing is saved
    /// and the result simply names nothing. An `Err` means the caller asked for a
    /// spill and storage failed; that is reported, not swallowed.
    #[cfg(test)]
    async fn save(&self, raw: &[u8]) -> std::io::Result<Option<PathBuf>> {
        let Some(dir) = self.settings.outputs_dir.as_ref() else {
            return Ok(None);
        };
        tokio::fs::create_dir_all(dir).await?;
        create_new_file(dir, SPILL_STEM, raw).await.map(Some)
    }

    /// `text` whole when it fits the inline limits, and its two ends around a marker
    /// when it does not, with the whole of it saved as `outputs/<stem>-<n>.txt`.
    ///
    /// The same cut a command's output gets, for words that did not come from one.
    /// The caller has already scrubbed them.
    pub(crate) async fn shortened(&self, stem: &str, text: &str) -> String {
        let mut view = ViewBuffer::new(
            self.settings.inline_output_bytes,
            self.settings.inline_output_lines,
        );
        if !view.push_str(text) {
            return text.to_owned();
        }
        let full = self.room.as_ref().and_then(|room| room.full());
        let (saved, warning) = match (full, self.settings.outputs_dir.as_ref()) {
            (_, None) => (None, None),
            (Some(why), _) => (
                None,
                Some(format!("full output was not saved, because {why}")),
            ),
            (None, Some(dir)) => match create_new_file(dir, stem, text.as_bytes()).await {
                Ok(path) => (Some(self.named(&path)), None),
                Err(error) => (
                    None,
                    Some(format!("full output could not be saved: {error}")),
                ),
            },
        };
        let lines = view.lines();
        view.into_view(text.len() as u64, lines)
            .text(saved.as_deref(), warning.as_deref())
    }

    /// How a result names a spilled output: through `$SESSION` when the file is
    /// inside the session's own directory, by its whole path when it is not.
    ///
    /// The path itself is still what [`Outcome::output_path`] reports, because a
    /// frontend opens the file and an environment variable is not a path. This is
    /// only the text the model reads, and there it can be a form the shell
    /// expands: `$SESSION/outputs/bash-1.txt` says where the file is in fewer
    /// than half the cells and works as an argument to the next command.
    fn named(&self, path: &Path) -> String {
        self.settings.session_dir.as_ref().map_or_else(
            || path.display().to_string(),
            |dir| match path.strip_prefix(dir) {
                // No shell is there to expand it, and `read` takes it like this.
                Ok(rest) if !self.runs_programs() => rest.display().to_string(),
                Ok(rest) => format!("${SESSION_ENV}/{}", rest.display()),
                Err(_) => path.display().to_string(),
            },
        )
    }

    /// Stop whatever a previous servo process left running in this session.
    ///
    /// A command keeps its own process group and that group outlives the servo that
    /// started it, so a resumed session can find the previous run's command still
    /// writing to the workspace. Every record a call left behind is handed back to
    /// the executor, which is the only part of the harness that can tell its own
    /// group from a process that inherited the number.
    ///
    /// A record the executor could not read or act on is a command that may still
    /// be running, so it is named in [`Reconciled::failed`] for the caller to say
    /// out loud. It does not fail the resume: one unreadable record must not make
    /// the session unusable. A record that does not parse is not a failure here:
    /// the executor deletes it and reports `Gone`, because nothing in it names a
    /// group it is responsible for.
    ///
    /// Called once, before a resumed session runs anything, on a shell built from
    /// the session alone: the records are under its `run/` directory and faithful
    /// to the executor that wrote them, so the config, the prompt and the model
    /// play no part and a failure in any of them cannot come first. A live session
    /// has no records to reconcile: its calls delete theirs when they finish.
    pub fn reconcile(&self) -> Reconciled {
        self.reconcile_with(|_, _| ControlFlow::Continue(()))
    }

    /// [`Shell::reconcile`], handing each verdict and the record it settled to
    /// `keep` the moment it is reached.
    ///
    /// The executor deletes the record it settled as part of settling it, so a
    /// verdict only collected at the end of the pass is lost if the process dies
    /// before the pass returns. A caller that has to persist each one does it in
    /// `keep`, which runs before the next record is touched; the window shrinks
    /// from the whole pass to one verdict. It cannot be closed entirely from here:
    /// the executor's own deletion happens before `keep` is called.
    ///
    /// The record's path is handed over with the verdict because the deletion
    /// leaves nothing else to match it against later: `Gone` names no process,
    /// so the name of the file that produced it is the verdict's only identity.
    ///
    /// `ControlFlow::Break` stops the pass, and a caller that cannot keep one
    /// verdict should use it: once a verdict has nowhere durable to go, carrying
    /// on would settle records whose verdicts it could not record either. The
    /// records the pass never reached are left untouched on disk — settling a
    /// record deletes it, so a record that is never reached is never lost — and a
    /// later resume can still settle them. The verdicts already reached are
    /// returned as usual, so the caller can say both what it settled and what it
    /// left for the next attempt.
    pub fn reconcile_with(
        &self,
        mut keep: impl FnMut(&Path, &Reaped) -> ControlFlow<()>,
    ) -> Reconciled {
        let Some(dir) = self.settings.guard_dir.as_ref() else {
            return Reconciled::default();
        };
        let entries = match std::fs::read_dir(dir) {
            Ok(entries) => entries,
            // Nothing was ever recorded here, so there is nothing to reconcile.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Reconciled::default();
            }
            Err(error) => {
                return Reconciled {
                    reaped: Vec::new(),
                    failed: vec![format!("{}: {error}", dir.display())],
                };
            }
        };
        let mut found = Reconciled::default();
        for entry in entries {
            let entry = match entry {
                Ok(entry) => entry,
                Err(error) => {
                    found.failed.push(format!("{}: {error}", dir.display()));
                    continue;
                }
            };
            let path = entry.path();
            if path.extension().and_then(std::ffi::OsStr::to_str) != Some("guard") {
                continue;
            }
            match self.executor.reap(&path) {
                Ok(reaped) => {
                    let stop = keep(&path, &reaped);
                    found.reaped.push(reaped);
                    if stop.is_break() {
                        break;
                    }
                }
                Err(error) => found.failed.push(format!("{}: {error}", path.display())),
            }
        }
        found
    }

    /// [`Shell::stop`], with the output the command writes while it is shutting
    /// down still read and handed on as it arrives.
    ///
    /// A command that traps SIGINT to clean up can take the whole grace period,
    /// and it usually says something while it does. Waiting on the stop alone
    /// would hold that until the call was already returning, which is the one
    /// window where a frontend sees nothing at all.
    async fn stop_reading(
        &self,
        child: &mut Supervisor,
        output: &mut (dyn AsyncRead + Send + Unpin),
        capture: &mut Capture,
        live: &mut Live<'_>,
    ) -> Result<ExitStatus, ShellError> {
        let stopping = child.stop(self.settings.grace);
        tokio::pin!(stopping);
        let mut chunk = [0u8; CHUNK];
        let mut open = true;
        loop {
            tokio::select! {
                biased;
                status = stopping.as_mut() => return status.map_err(ShellError::Executor),
                _ = live.waiting(), if live.holding() => live.flush(false),
                read = output.read(&mut chunk), if open => match read {
                    Ok(0) | Err(_) => open = false,
                    Ok(count) => {
                        capture.push(&chunk[..count]).await;
                        live.push(&chunk[..count]);
                    }
                },
            }
        }
    }
}

/// Map a failed record to the shell's error naming the path it tried.
fn unrecorded(failure: GuardFailure) -> ShellError {
    let error = match failure.kind {
        GuardFailureKind::Reserve(error) => Error::Process(error.to_string()),
        GuardFailureKind::Record(error) => *error,
    };
    ShellError::NoProcessRecord {
        path: failure.path,
        error,
    }
}

/// How a call ended before the manager took over.
enum Ended {
    /// The shell exited on its own.
    Exited(ExitStatus),
    /// The manager is stopping it.
    Stopped(Stop),
}

/// Read output until the shell exits, the budget expires, or the turn is cancelled.
async fn run_to_exit(
    child: &mut Supervisor,
    output: &mut (dyn AsyncRead + Send + Unpin),
    capture: &mut Capture,
    cancel: &CancellationToken,
    live: &mut Live<'_>,
    deadline: impl std::future::Future<Output = ()>,
) -> Result<Ended, ShellError> {
    tokio::pin!(deadline);
    // What a pipe holds. A command that writes a lot wakes this once per pipe, not once
    // per eighth of it.
    let mut chunk = vec![0; 8 * CHUNK];
    // Once the pipe ends there is nothing left to read; the shell may still be
    // running, so the wait stays armed and the read does not.
    let mut open = true;
    loop {
        tokio::select! {
            biased;
            _ = cancel.cancelled() => return Ok(Ended::Stopped(Stop::Cancelled)),
            _ = &mut deadline => return Ok(Ended::Stopped(Stop::Timeout)),
            status = child.wait() => {
                return status.map(Ended::Exited).map_err(ShellError::Executor);
            }
            _ = live.waiting(), if live.holding() => live.flush(false),
            read = output.read(&mut chunk), if open => match read {
                Ok(0) | Err(_) => open = false,
                Ok(count) => {
                    capture.push(&chunk[..count]).await;
                    live.push(&chunk[..count]);
                }
            },
        }
    }
}

/// Collect what is already buffered, then stop listening.
async fn drain(
    output: &mut (dyn AsyncRead + Send + Unpin),
    capture: &mut Capture,
    live: &mut Live<'_>,
) {
    let mut closing = Closing::new();
    let window = tokio::time::sleep_until(closing.end());
    tokio::pin!(window);
    let mut chunk = [0u8; CHUNK];
    loop {
        tokio::select! {
            biased;
            // The pipe closing is what this waits for, but output that arrives while
            // it is closing is still output: it goes out on the same timer as a
            // running call's does instead of waiting the window out.
            _ = live.waiting(), if live.holding() => live.flush(false),
            read = output.read(&mut chunk) => match read {
                Ok(0) | Err(_) => return,
                Ok(count) => {
                    capture.push(&chunk[..count]).await;
                    live.push(&chunk[..count]);
                    if !closing.read() {
                        return;
                    }
                    window.as_mut().reset(closing.end());
                }
            },
            _ = &mut window => return,
        }
    }
}

/// A command's live output, coalesced so a fast command does not flood a frontend.
///
/// Output is held until either a piece is worth drawing on its own
/// ([`LIVE_BYTES`]) or the wait has run out ([`LIVE_FLUSH`]), so a command that
/// writes slowly still shows what it wrote and one that writes quickly shows it in
/// pieces a terminal can keep up with. Nothing here is part of the record: the log
/// keeps the whole output the call returns.
struct Live<'a> {
    tap: Option<&'a dyn OutputTap>,
    pending: Vec<u8>,
    at: Instant,
}

impl<'a> Live<'a> {
    fn new(tap: Option<&'a dyn OutputTap>) -> Self {
        Self {
            tap,
            pending: Vec::new(),
            at: Instant::now(),
        }
    }

    fn push(&mut self, bytes: &[u8]) {
        if self.tap.is_none() {
            return;
        }
        self.pending.extend_from_slice(bytes);
        if self.pending.len() >= LIVE_BYTES {
            self.flush(false);
        }
    }

    /// Whether anything is waiting to go out; the wait is only armed for a tap.
    fn holding(&self) -> bool {
        self.tap.is_some() && !self.pending.is_empty()
    }

    /// Sleep until the oldest held piece is due.
    fn waiting(&self) -> tokio::time::Sleep {
        tokio::time::sleep_until((self.at + LIVE_FLUSH).into())
    }

    /// Hand the held output to the tap.
    ///
    /// `force` decodes whatever is left even if it is not valid text, which is
    /// what the end of the call needs: bytes that never became a character are
    /// gone with the command, and holding them back would hide the tail of a
    /// command that wrote something that is not UTF-8.
    fn flush(&mut self, force: bool) {
        self.at = Instant::now();
        if self.pending.is_empty() {
            return;
        }
        let Some(tap) = self.tap else {
            self.pending.clear();
            return;
        };
        let text = if force {
            let text = String::from_utf8_lossy(&self.pending).into_owned();
            self.pending.clear();
            text
        } else {
            take_text(&mut self.pending)
        };
        if !text.is_empty() {
            tap.output(&text);
        }
    }
}

/// Take the text a byte buffer holds, keeping a character split across the edge.
///
/// A read can end in the middle of a multi-byte character, and decoding that half
/// would draw a replacement character for a letter that is about to arrive. The
/// partial sequence stays behind for the next piece; only invalid bytes are
/// replaced.
pub(crate) fn take_text(pending: &mut Vec<u8>) -> String {
    let split = pending.len() - incomplete_tail(pending);
    let text = String::from_utf8_lossy(&pending[..split]).into_owned();
    pending.drain(..split);
    text
}

/// How many trailing bytes could still become a character.
///
/// The first invalid byte on its own says nothing about the end of the buffer, so
/// the scan steps over each definite error and keeps looking: `\xff` followed by a
/// half-written `é` holds back the `é` alone, and the next read completes it
/// instead of drawing two replacement characters.
fn incomplete_tail(bytes: &[u8]) -> usize {
    let mut at = 0;
    while at < bytes.len() {
        match std::str::from_utf8(&bytes[at..]) {
            Ok(_) => return 0,
            // The rest is the beginning of a character that has not arrived.
            Err(error) => match error.error_len() {
                None => return bytes.len() - at - error.valid_up_to(),
                Some(len) => at += error.valid_up_to() + len,
            },
        }
    }
    0
}

/// The timeout one call actually gets, in seconds.
///
/// `0` means "as short as possible", not "no limit", and nothing exceeds
/// `bash.max_timeout_s`. A config whose default is above its ceiling keeps the
/// default, because a default the user chose should not silently shrink.
pub(crate) fn applied_timeout(requested: Option<u64>, default_s: u64, max_s: u64) -> u64 {
    let ceiling = max_s.max(1);
    let fallback = default_s.clamp(1, ceiling);
    requested.unwrap_or(fallback).clamp(1, ceiling)
}

/// What keeps a command non-interactive. One that pages its output would wait for a
/// keypress nobody can send.
const QUIET: [(&str, &str); 3] = [("PAGER", "cat"), ("GIT_PAGER", "cat"), ("TERM", "dumb")];

/// The `bash` that Servo's own `path` finds, for every command over the folder `work`.
///
/// Left to the command's environment, a program called `bash` in a virtual
/// environment would run in its place once a named shell has activated one. Nor may it be one
/// that a command wrote, because an approved command runs in it without the sandbox.
fn find_bash(path: Option<&std::ffi::OsStr>, work: &Path) -> String {
    let fallback = std::ffi::OsStr::new("/usr/bin:/bin");
    [path.unwrap_or(fallback), fallback]
        .into_iter()
        .find_map(|path| program::find_on("bash", path, work).ok())
        .and_then(|file| file.into_os_string().into_string().ok())
        .unwrap_or_else(|| "bash".to_owned())
}

/// The environment one command sees.
///
/// The caller's environment, restricted to `allow`, minus every variable the
/// harness withholds, plus the pager and terminal variables that keep a command
/// non-interactive, plus the session's own. Sorted, so a spawn does not depend
/// on hash order.
pub fn command_env(
    base: impl IntoIterator<Item = (String, String)>,
    allow: &[String],
    strip: &[String],
    extra: &[(String, String)],
) -> Vec<(String, String)> {
    let mut env: BTreeMap<String, String> = base
        .into_iter()
        .filter(|(name, _)| servo_agent_sdk::env_allowed(name, allow))
        .collect();
    for name in strip {
        env.remove(name);
    }
    for (name, value) in QUIET {
        env.insert(name.to_owned(), value.to_owned());
    }
    for (name, value) in extra {
        env.insert(name.clone(), value.clone());
    }
    env.into_iter().collect()
}

/// How many numbered names a spill tries before giving up.
///
/// Each attempt costs one `open`, so this only bounds a directory another writer
/// is filling at the same time; it is far above what one session writes.
const SPILL_ATTEMPTS: u32 = 1000;

/// The stem every spilled command output is named with: `bash-1.txt`, `bash-2.txt`, …
const SPILL_STEM: &str = "bash";

/// The highest `<stem>-<n>.txt` in `dir`, or 0 when there is none.
///
/// The sequence restarts at nothing and never reuses a number, so the file a
/// result names keeps holding that result; a name that is not
/// `<stem>-<digits>.txt` is left alone rather than counted.
async fn next_spill_number(dir: &Path, stem: &str) -> std::io::Result<u32> {
    let mut entries = tokio::fs::read_dir(dir).await?;
    let mut highest = 0;
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name();
        let Some(number) = name
            .to_str()
            .and_then(|name| name.strip_prefix(stem))
            .and_then(|rest| rest.strip_prefix('-'))
            .and_then(|rest| rest.strip_suffix(".txt"))
            .and_then(|digits| digits.parse::<u32>().ok())
        else {
            continue;
        };
        highest = highest.max(number);
    }
    Ok(highest)
}

/// Write `raw` to the first free `<stem>-<n>.txt` in `dir`, counting up from the
/// highest number already there.
///
/// `create_new` makes the choice and the creation one step, so two spills racing
/// for the same number cannot both win it, and an existing file is never
/// replaced.
async fn create_new_file(dir: &Path, stem: &str, raw: &[u8]) -> std::io::Result<PathBuf> {
    let (path, mut handle) = open_new_file(dir, stem).await?;
    if let Err(error) = handle.write_all(raw).await {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(error);
    }
    // `write_all` only queues the last chunk; `flush` waits for it to land,
    // so the path this returns already holds the whole output.
    if let Err(error) = handle.flush().await {
        let _ = tokio::fs::remove_file(&path).await;
        return Err(error);
    }
    Ok(path)
}

async fn open_new_file(dir: &Path, stem: &str) -> std::io::Result<(PathBuf, tokio::fs::File)> {
    let mut number = next_spill_number(dir, stem).await?;
    for _ in 0..SPILL_ATTEMPTS {
        number = number.saturating_add(1);
        let path = dir.join(format!("{stem}-{number}.txt"));
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create_new(true);
        // Owner-only: a command's output can hold anything, and a session's files
        // are 0600 for the same reason. `mode` applies only when the file is
        // created, which `create_new` makes true for every handle that succeeds.
        #[cfg(unix)]
        options.mode(0o600);
        match options.open(&path).await {
            Ok(handle) => return Ok((path, handle)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        format!("no free number for {stem}-<n>.txt after {SPILL_ATTEMPTS} attempts"),
    ))
}

/// A private file with no name, for bytes no redactor has passed yet.
///
/// What is written here goes when the last handle does, however the process
/// ends, so a killed run leaves none of it in the session.
async fn open_unnamed_file(dir: &Path) -> std::io::Result<tokio::fs::File> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    for attempt in 0..64u32 {
        let path = dir.join(format!(
            ".bash-raw-{}-{serial}-{attempt}.tmp",
            std::process::id()
        ));
        let mut options = tokio::fs::OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        match options.open(&path).await {
            Ok(handle) => {
                tokio::fs::remove_file(&path).await?;
                return Ok(handle);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "no free spill temporary file",
    ))
}

async fn write_capped(
    file: &mut tokio::fs::File,
    mut data: &[u8],
    written: &mut u64,
    cap: u64,
    capped: &mut bool,
) -> std::io::Result<()> {
    if *written >= cap {
        if !data.is_empty() {
            *capped = true;
        }
        return Ok(());
    }
    let room = cap - *written;
    if data.len() as u64 > room {
        data = &data[..room as usize];
        *capped = true;
    }
    if !data.is_empty() {
        file.write_all(data).await?;
        *written += data.len() as u64;
    }
    Ok(())
}

/// Write what `file` holds, which is at `path`, to the log of a job.
async fn copy_into(
    log: &mut JobLog,
    file: Option<tokio::fs::File>,
    path: &Path,
    mut redaction: Option<&mut LogRedaction>,
) -> std::io::Result<()> {
    if let Some(mut file) = file {
        file.flush().await?;
    }
    let mut file = tokio::fs::File::open(path).await?;
    let mut chunk = vec![0; 8 * CHUNK];
    while !log.is_full() {
        let count = file.read(&mut chunk).await?;
        if count == 0 {
            break;
        }
        log.write(&chunk[..count], redaction.as_deref_mut()).await;
    }
    Ok(())
}

/// A spilled output, saved as it arrives.
///
/// With a redaction pass active the named file only ever holds what the pass
/// released, and the raw bytes wait in an unnamed one until the pass has seen
/// the whole output and found nothing.
struct Spill {
    path: PathBuf,
    /// Where the raw bytes go: the named file when nothing redacts them.
    raw: Option<tokio::fs::File>,
    raw_written: u64,
    raw_capped: bool,
    redacted: Option<RedactedSpill>,
    failed: Option<String>,
    cap: u64,
}

struct RedactedSpill {
    file: tokio::fs::File,
    stream: Box<dyn servo_agent_sdk::RedactionStream>,
    written: u64,
    capped: bool,
    changed: bool,
}

impl Spill {
    async fn start(
        dir: &Path,
        cap: u64,
        pass: Option<&crate::plugins::RedactionPass>,
        raw_prefix: &[u8],
        pre_text: &str,
    ) -> std::io::Result<Self> {
        tokio::fs::create_dir_all(dir).await?;
        let (path, named) = open_new_file(dir, SPILL_STEM).await?;
        let opened = async {
            let (raw, redacted) = match pass {
                None => (named, None),
                Some(pass) => (
                    open_unnamed_file(dir).await?,
                    Some(RedactedSpill {
                        file: named,
                        stream: pass.bounded_stream(),
                        written: 0,
                        capped: false,
                        changed: false,
                    }),
                ),
            };
            let mut spill = Self {
                path: path.clone(),
                raw: Some(raw),
                raw_written: 0,
                raw_capped: false,
                redacted,
                failed: None,
                cap,
            };
            spill.push_raw(raw_prefix).await;
            spill.push_text(pre_text).await;
            match spill.failed.take() {
                Some(error) => Err(std::io::Error::other(error)),
                None => Ok(spill),
            }
        }
        .await;
        if opened.is_err() {
            let _ = tokio::fs::remove_file(&path).await;
        }
        opened
    }

    async fn push_raw(&mut self, raw: &[u8]) {
        if self.failed.is_some() || raw.is_empty() {
            return;
        }
        if self.redacted.as_ref().is_some_and(|red| red.changed) {
            return;
        }
        let result = match self.raw.as_mut() {
            Some(file) => {
                write_capped(
                    file,
                    raw,
                    &mut self.raw_written,
                    self.cap,
                    &mut self.raw_capped,
                )
                .await
            }
            None => Ok(()),
        };
        if let Err(error) = result {
            self.fail(error).await;
        }
    }

    async fn push_text(&mut self, text: &str) {
        if self.failed.is_some() || text.is_empty() {
            return;
        }
        let Some(red) = self.redacted.as_mut() else {
            return;
        };
        let output = red.stream.push(text);
        if !red.capped
            && let Err(error) = write_capped(
                &mut red.file,
                output.as_bytes(),
                &mut red.written,
                self.cap,
                &mut red.capped,
            )
            .await
        {
            self.fail(error).await;
            return;
        }
        red.changed |= red.stream.changed();
    }

    async fn fail(&mut self, error: std::io::Error) {
        if self.failed.is_none() {
            self.failed = Some(error.to_string());
        }
        self.raw = None;
        self.redacted = None;
        let _ = tokio::fs::remove_file(&self.path).await;
    }

    /// Move the saved output into `log`, which goes on from the end of it. `decoder` holds
    /// the bytes of a character that has not arrived whole.
    async fn hand_over(
        mut self,
        decoder: Vec<u8>,
        log: &mut JobLog,
        redaction: &mut Option<LogRedaction>,
    ) {
        let (file, capped, resumed) = match self.redacted.take() {
            // The file has only what the pass let through, and it still holds the rest.
            Some(red) => {
                let resumed = LogRedaction::resume(red.stream, decoder);
                (Some(red.file), red.capped, Some(resumed))
            }
            None => (self.raw.take(), self.raw_capped, None),
        };
        let through = match resumed {
            Some(_) => None,
            None => redaction.as_mut(),
        };
        if let Err(error) = copy_into(log, file, &self.path, through).await {
            log.gap(&format!("some output is missing here: {error}"))
                .await;
        }
        if resumed.is_some() {
            *redaction = resumed;
        }
        if capped {
            log.gap(&format!(
                "some output is missing here: its save was capped at {} bytes",
                self.cap
            ))
            .await;
        }
        let _ = tokio::fs::remove_file(&self.path).await;
    }

    async fn finish(mut self) -> Result<(PathBuf, bool), std::io::Error> {
        if let Some(error) = self.failed {
            return Err(std::io::Error::other(error));
        }
        let result = self.finish_inner().await;
        if result.is_err() {
            let _ = tokio::fs::remove_file(&self.path).await;
        }
        result
    }

    async fn finish_inner(&mut self) -> Result<(PathBuf, bool), std::io::Error> {
        let dir = self
            .path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));
        let Some(mut raw) = self.raw.take() else {
            return Err(std::io::Error::other("the spill file is closed"));
        };
        raw.flush().await?;
        let Some(mut red) = self.redacted.take() else {
            raw.sync_all().await?;
            crate::durable::sync_dir(dir)?;
            return Ok((self.path.clone(), self.raw_capped));
        };
        // Asked even past the cap: whether anything was redacted has to cover
        // the whole output before the raw bytes may take the file's place.
        let output = red.stream.finish();
        write_capped(
            &mut red.file,
            output.as_bytes(),
            &mut red.written,
            self.cap,
            &mut red.capped,
        )
        .await?;
        let changed = red.changed || red.stream.changed();
        let capped = if changed {
            red.capped
        } else {
            // Nothing to redact, so the file holds the command's own bytes:
            // the redacted text stands in for bytes that are not UTF-8.
            red.file.flush().await?;
            raw.rewind().await?;
            red.file.set_len(0).await?;
            red.file.rewind().await?;
            tokio::io::copy(&mut raw, &mut red.file).await?;
            self.raw_capped
        };
        red.file.flush().await?;
        red.file.sync_all().await?;
        crate::durable::sync_dir(dir)?;
        Ok((self.path.clone(), capped))
    }
}

enum SpillState {
    Inactive,
    Active(Box<Spill>),
    Disabled,
}

/// Bounded command output: streaming counts, bounded inline head/tail, and an
/// incremental spill capped by `bash.max_output_bytes`.
struct Capture {
    cap: u64,
    outputs_dir: Option<PathBuf>,
    room: Option<Arc<Room>>,
    redaction: Option<crate::plugins::RedactionPass>,
    decoder: Vec<u8>,
    raw_bytes: u64,
    chars: u64,
    junk: u64,
    view: ViewBuffer,
    raw_prefix: Vec<u8>,
    pending_redact: String,
    spill: SpillState,
    warning: Option<String>,
}

struct FinishedCapture {
    view: View,
    path: Option<PathBuf>,
    warning: Option<String>,
}

impl Capture {
    fn new(
        max_bytes: usize,
        max_lines: usize,
        cap: u64,
        outputs_dir: Option<PathBuf>,
        redaction: Option<crate::plugins::RedactionPass>,
    ) -> Self {
        Self {
            cap,
            outputs_dir,
            room: None,
            redaction,
            decoder: Vec::new(),
            raw_bytes: 0,
            chars: 0,
            junk: 0,
            view: ViewBuffer::new(max_bytes, max_lines),
            raw_prefix: Vec::new(),
            pending_redact: String::new(),
            spill: SpillState::Inactive,
            warning: None,
        }
    }

    async fn push(&mut self, raw: &[u8]) {
        for piece in raw.chunks(CHUNK) {
            self.raw_bytes += piece.len() as u64;
            match &mut self.spill {
                SpillState::Active(spill) => spill.push_raw(piece).await,
                SpillState::Inactive => self.raw_prefix.extend_from_slice(piece),
                SpillState::Disabled => {}
            }
            self.decoder.extend_from_slice(piece);
            let text = take_text(&mut self.decoder);
            self.consume_text(&text).await;
        }
    }

    async fn consume_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        if is_plain(text) {
            self.chars += text.len() as u64;
        } else {
            let junk = ['\0', char::REPLACEMENT_CHARACTER];
            self.chars += text.chars().count() as u64;
            self.junk += text.matches(junk).count() as u64;
        }
        if matches!(self.spill, SpillState::Inactive) {
            self.pending_redact.push_str(text);
        }
        let triggered = self.view.push_str(text);
        match &mut self.spill {
            SpillState::Active(spill) => spill.push_text(text).await,
            // Starting the spill feeds it everything pending, this text included.
            SpillState::Inactive if triggered => self.start_spill().await,
            SpillState::Inactive | SpillState::Disabled => {}
        }
    }

    async fn start_spill(&mut self) {
        let Some(dir) = self.outputs_dir.clone() else {
            self.spill = SpillState::Disabled;
            self.raw_prefix.clear();
            self.pending_redact.clear();
            return;
        };
        if let Some(why) = self.room.as_ref().and_then(|room| room.full()) {
            self.warning = Some(format!("full output was not saved, because {why}"));
            self.spill = SpillState::Disabled;
            self.raw_prefix.clear();
            self.pending_redact.clear();
            return;
        }
        let raw_prefix = std::mem::take(&mut self.raw_prefix);
        let pre_text = std::mem::take(&mut self.pending_redact);
        match Spill::start(
            &dir,
            self.cap,
            self.redaction.as_ref(),
            &raw_prefix,
            &pre_text,
        )
        .await
        {
            Ok(spill) => self.spill = SpillState::Active(Box::new(spill)),
            Err(error) => {
                self.warning = Some(format!("full output could not be saved: {error}"));
                self.spill = SpillState::Disabled;
            }
        }
    }

    /// Move what was collected into the log of the job that the command goes on as, and
    /// have `redaction` go on from there. Answers what the model is shown of it.
    async fn hand_over(self, log: &mut JobLog, redaction: &mut Option<LogRedaction>) -> View {
        let binary = self.junk * 100 > self.chars;
        let lines = self.view.lines();
        let mut view = self.view.into_view(self.raw_bytes, lines);
        match self.spill {
            SpillState::Inactive => log.write(&self.raw_prefix, redaction.as_mut()).await,
            SpillState::Active(spill) if spill.failed.is_none() => {
                spill.hand_over(self.decoder, log, redaction).await;
            }
            SpillState::Active(_) | SpillState::Disabled => {
                let kept = view.text(
                    None,
                    Some("not kept, because the full output was not saved"),
                );
                log.write(kept.as_bytes(), redaction.as_mut()).await;
                log.write(&self.decoder, redaction.as_mut()).await;
                log.mark_truncated();
            }
        }
        if binary {
            view.binary = true;
            view.truncation = None;
            view.head.clear();
            view.tail.clear();
        } else if let Some(pass) = &self.redaction {
            // What is still to come can make a secret of the last words.
            let end = match view.truncation {
                Some(_) => &mut view.tail,
                None => &mut view.head,
            };
            end.truncate(pass.stream(end).consumed);
        }
        view
    }

    async fn finish(mut self) -> FinishedCapture {
        let tail = String::from_utf8_lossy(&self.decoder).into_owned();
        self.decoder.clear();
        self.consume_text(&tail).await;

        let binary = self.junk * 100 > self.chars;
        let truncated = self.view.is_truncated() && !binary;
        if (binary || truncated) && matches!(self.spill, SpillState::Inactive) {
            self.start_spill().await;
        }
        let (path, spill_warning) = match std::mem::replace(&mut self.spill, SpillState::Disabled) {
            SpillState::Active(spill) => match spill.finish().await {
                Ok((path, capped)) => {
                    let warning =
                        capped.then(|| format!("full output save capped at {} bytes", self.cap));
                    (Some(path), warning)
                }
                Err(error) => (
                    None,
                    Some(format!("full output could not be saved: {error}")),
                ),
            },
            SpillState::Inactive | SpillState::Disabled => (None, None),
        };
        if self.warning.is_none() {
            self.warning = spill_warning;
        }
        let lines = self.view.lines();
        let view = if binary {
            View {
                binary: true,
                truncation: None,
                head: String::new(),
                tail: String::new(),
                bytes: self.raw_bytes,
                lines,
            }
        } else {
            self.view.into_view(self.raw_bytes, lines)
        };
        FinishedCapture {
            view,
            path,
            warning: self.warning,
        }
    }
}

enum ViewBuffer {
    Exact {
        text: String,
        total_bytes: u64,
        total_lines: u64,
        active_line: bool,
        max_bytes: usize,
        max_lines: usize,
    },
    Cut(StreamCut),
}

impl ViewBuffer {
    fn new(max_bytes: usize, max_lines: usize) -> Self {
        Self::Exact {
            text: String::new(),
            total_bytes: 0,
            total_lines: 0,
            active_line: false,
            max_bytes,
            max_lines,
        }
    }

    fn is_truncated(&self) -> bool {
        matches!(self, Self::Cut(_))
    }

    fn lines(&self) -> u64 {
        match self {
            Self::Exact {
                total_lines,
                active_line,
                ..
            } => *total_lines + u64::from(*active_line),
            Self::Cut(cut) => cut.lines(),
        }
    }

    /// Feed decoded text; returns true when the output first crosses the inline
    /// limits and a spill should begin.
    fn push_str(&mut self, text: &str) -> bool {
        match self {
            Self::Exact {
                text: exact,
                total_bytes,
                total_lines,
                active_line,
                max_bytes,
                max_lines,
            } => {
                exact.push_str(text);
                *total_bytes += text.len() as u64;
                for ch in text.chars() {
                    *active_line = true;
                    if ch == '\n' {
                        *total_lines += 1;
                        *active_line = false;
                    }
                }
                let lines = *total_lines + u64::from(*active_line);
                let exceeded = *total_bytes > *max_bytes as u64 || lines > *max_lines as u64;
                if !exceeded {
                    return false;
                }
                let max_bytes = *max_bytes;
                let max_lines = *max_lines;
                let exact = std::mem::take(exact);
                *self = Self::Cut(StreamCut::from_exact(&exact, max_bytes, max_lines));
                true
            }
            Self::Cut(cut) => {
                cut.feed(text);
                false
            }
        }
    }

    fn into_view(self, bytes: u64, lines: u64) -> View {
        match self {
            Self::Exact { text, .. } => View {
                binary: false,
                truncation: None,
                head: text,
                tail: String::new(),
                bytes,
                lines,
            },
            Self::Cut(cut) => {
                let (head, tail, truncation) = cut.finish();
                View {
                    binary: false,
                    truncation: Some(truncation),
                    head,
                    tail,
                    bytes,
                    lines,
                }
            }
        }
    }
}

struct KeptLine {
    len: u64,
    text: String,
}

struct StreamCut {
    head_budget_bytes: u64,
    head_budget_lines: u64,
    tail_budget_bytes: u64,
    tail_budget_lines: u64,
    head: String,
    head_lines: u64,
    head_open: bool,
    head_cur: String,
    tail: VecDeque<KeptLine>,
    tail_bytes: u64,
    tail_cur_len: u64,
    tail_cur: String,
    tail_overflow: bool,
    total_bytes: u64,
    total_lines: u64,
    active_line: bool,
}

impl StreamCut {
    fn from_exact(text: &str, max_bytes: usize, max_lines: usize) -> Self {
        let head_budget_lines = (max_lines * 2 / 5) as u64;
        let tail_budget_lines = (max_lines - head_budget_lines as usize) as u64;
        let head_budget_bytes = (max_bytes * 2 / 5) as u64;
        let tail_budget_bytes = max_bytes as u64 - head_budget_bytes;
        let mut cut = Self {
            head_budget_bytes,
            head_budget_lines,
            tail_budget_bytes,
            tail_budget_lines,
            head: String::new(),
            head_lines: 0,
            head_open: head_budget_lines > 0,
            head_cur: String::new(),
            tail: VecDeque::new(),
            tail_bytes: 0,
            tail_cur_len: 0,
            tail_cur: String::new(),
            tail_overflow: false,
            total_bytes: 0,
            total_lines: 0,
            active_line: false,
        };
        cut.feed(text);
        cut
    }

    fn feed(&mut self, text: &str) {
        for piece in text.split_inclusive('\n') {
            let len = piece.len() as u64;
            self.total_bytes += len;
            self.active_line = true;
            if self.head_open {
                if self.head.len() as u64 + self.head_cur.len() as u64 + len
                    <= self.head_budget_bytes
                {
                    self.head_cur.push_str(piece);
                } else {
                    self.head_open = false;
                    self.head_cur.clear();
                }
            }
            self.tail_cur_len += len;
            if !self.tail_overflow {
                if self.tail_cur_len <= self.tail_budget_bytes {
                    self.tail_cur.push_str(piece);
                } else {
                    self.tail_overflow = true;
                    self.tail_cur.clear();
                }
            }
            if piece.ends_with('\n') {
                self.total_lines += 1;
                self.active_line = false;
                self.finish_line();
            }
        }
    }

    fn finish_line(&mut self) {
        if self.head_open && self.head_lines < self.head_budget_lines {
            self.head.push_str(&self.head_cur);
            self.head_lines += 1;
            if self.head_lines == self.head_budget_lines {
                self.head_open = false;
            }
        }
        self.head_cur.clear();

        let len = self.tail_cur_len;
        let overflow = self.tail_overflow;
        if overflow || len > self.tail_budget_bytes {
            self.tail.clear();
            self.tail_bytes = 0;
        } else {
            let text = std::mem::take(&mut self.tail_cur);
            self.tail.push_back(KeptLine { len, text });
            self.tail_bytes += len;
            while self.tail.len() as u64 > self.tail_budget_lines
                || self.tail_bytes > self.tail_budget_bytes
            {
                let Some(dropped) = self.tail.pop_front() else {
                    break;
                };
                self.tail_bytes -= dropped.len;
            }
        }
        self.tail_cur_len = 0;
        self.tail_cur.clear();
        self.tail_overflow = false;
    }

    fn lines(&self) -> u64 {
        self.total_lines + u64::from(self.active_line)
    }

    fn finish(mut self) -> (String, String, Truncation) {
        if self.active_line {
            self.total_lines += 1;
            self.active_line = false;
            self.finish_line();
        }
        let kept_tail = self.tail.len() as u64;
        let mut tail = String::new();
        for line in &self.tail {
            tail.push_str(&line.text);
        }
        let omitted_lines = self.total_lines.saturating_sub(self.head_lines + kept_tail) as usize;
        let omitted_bytes =
            self.total_bytes
                .saturating_sub(self.head.len() as u64 + self.tail_bytes) as usize;
        (
            self.head,
            tail,
            Truncation {
                omitted_lines,
                omitted_bytes,
            },
        )
    }
}

/// A command's output once it has been classified and cut to the inline limits.
///
/// The marker line is written last, by [`View::text`], because it names the file
/// the full output went to and that is only known after the save.
struct View {
    /// The bytes were mostly NUL or invalid UTF-8, so they are described rather
    /// than shown.
    binary: bool,
    /// Lines dropped from the middle, when the output was cut.
    truncation: Option<Truncation>,
    /// The text before the marker.
    head: String,
    /// The text after the marker.
    tail: String,
    /// Bytes the command wrote.
    bytes: u64,
    /// Lines the command wrote.
    lines: u64,
}

impl View {
    /// Whether the model is seeing less than the command wrote.
    #[cfg(test)]
    fn left_something_out(&self) -> bool {
        self.binary || self.truncation.is_some()
    }

    /// The text the surface reads, naming `spill` when the full output was saved.
    fn text(&self, spill: Option<&str>, warning: Option<&str>) -> String {
        let saved = match (spill, warning) {
            (Some(path), Some(reason)) => format!("; full output: {path}; {reason}"),
            (Some(path), None) => format!("; full output: {path}"),
            (None, Some(reason)) => format!("; {reason}"),
            (None, None) => String::new(),
        };
        if self.binary {
            return format!("[binary output, {} bytes{saved}]", self.bytes);
        }
        let Some(dropped) = self.truncation else {
            return self.head.clone();
        };
        let mut out = self.head.clone();
        if !out.is_empty() && !out.ends_with('\n') {
            out.push('\n');
        }
        let _ = writeln!(
            out,
            "[… {} lines / {} bytes omitted{saved}]",
            dropped.omitted_lines, dropped.omitted_bytes
        );
        out.push_str(&self.tail);
        out
    }
}

/// Classify the raw bytes and cut them to the inline limits.
///
/// Output that is more than 1% NULs or invalid bytes is classed as binary and
/// reported by size, so a binary file cannot eat the context window.
///
/// The text kept here still carries the sequences a program wrote to colour it: a
/// surface draws those, and the copy the model reads is stripped where the result
/// is built. Stripping here would leave the transcript with no colour of its own.
#[cfg(test)]
fn view(raw: &[u8], max_bytes: usize, max_lines: usize) -> View {
    let lossy = String::from_utf8_lossy(raw);
    // Classification and the line total are about what the command wrote, so they
    // read the text before anything is taken out of it: a line that was nothing
    // but a colour reset is still a line the command ended, and a NUL is junk
    // whether or not the text around it survives being read.
    let junk = lossy
        .chars()
        .filter(|character| *character == '\0' || *character == char::REPLACEMENT_CHARACTER)
        .count();
    let lines = lossy.split_inclusive('\n').count() as u64;
    if junk * 100 > lossy.chars().count() {
        return View {
            binary: true,
            truncation: None,
            head: String::new(),
            tail: String::new(),
            bytes: raw.len() as u64,
            lines,
        };
    }
    let text = lossy.as_ref();
    let (head, tail, truncation) = cut(text, max_bytes, max_lines);

    View {
        binary: false,
        truncation,
        head,
        tail,
        bytes: raw.len() as u64,
        lines,
    }
}

/// Shorten output to the inline limits, keeping both ends.
///
/// The budget goes 40% to the beginning and 60% to the end: a command's own name and
/// arguments are at the top, and what went wrong is almost always at the bottom.
/// The two halves come back apart so the marker can be written between them.
#[cfg(test)]
fn cut(text: &str, max_bytes: usize, max_lines: usize) -> (String, String, Option<Truncation>) {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    if lines.len() <= max_lines && text.len() <= max_bytes {
        return (text.to_owned(), String::new(), None);
    }

    let head_lines = max_lines * 2 / 5;
    let tail_lines = max_lines - head_lines;
    let head_bytes = max_bytes * 2 / 5;
    let tail_bytes = max_bytes - head_bytes;

    let mut head = String::new();
    let mut kept_head = 0;
    for line in lines.iter().take(head_lines) {
        if head.len() + line.len() > head_bytes {
            break;
        }
        head.push_str(line);
        kept_head += 1;
    }

    let mut tail: Vec<&str> = Vec::new();
    let mut tail_len = 0;
    for line in lines.iter().rev().take(tail_lines) {
        if tail_len + line.len() > tail_bytes {
            break;
        }
        tail.push(line);
        tail_len += line.len();
    }
    let kept_tail = tail.len();
    tail.reverse();

    let truncation = Truncation {
        omitted_lines: lines.len().saturating_sub(kept_head + kept_tail),
        omitted_bytes: text.len().saturating_sub(head.len() + tail_len),
    };
    let mut out_tail = String::new();
    for line in tail {
        out_tail.push_str(line);
    }
    (head, out_tail, Some(truncation))
}

#[cfg(test)]
mod tests;
