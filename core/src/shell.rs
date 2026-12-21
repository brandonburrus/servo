//! The shell manager: one `bash -c` per call, wrapped in the rules every executor
//! has to obey.
//!
//! An executor only starts and signals a process. Everything the model can observe
//! about how a command ran is decided here, so a sandboxed and an unsandboxed
//! session behave identically: the timeout and the process-group kill that enforces
//! it, the truncation of long output, the bounded drain that stops `foo &` from
//! holding the call open, and the one-line header a result begins with.
//!
//! A call carries no state. Every one starts a fresh `bash`, so nothing survives
//! from the previous call except what a command wrote to disk.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt::{self, Write as _};
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use servo_agent_sdk::resolve_dir;
use servo_agent_sdk::{
    CallId, Capabilities, Denial, Error, Executor, ExitStatus, Grant, Reaped, Signal, SpawnSpec,
    Stdin,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::background::Background;
use crate::config::{BashConfig, Config};
use crate::supervisor::{GuardFailure, GuardFailureKind, Supervisor};

/// How long output keeps being collected once the shell has exited.
///
/// A command that backgrounds a child (`foo &`) hands the pipe to it, so the end of
/// the pipe can arrive much later or never at all. The call is complete when `bash`
/// exits; this window only collects what the child already wrote.
pub const DRAIN: Duration = Duration::from_millis(100);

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
pub(crate) struct CallClock {
    state: Mutex<ClockState>,
    changed: watch::Sender<u64>,
}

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
}

impl Outcome {
    /// The one-line header a tool result starts with.
    ///
    /// `exit=0 1.2s` is the common shape; a signal and a timeout appear only when
    /// they happened. A cancelled call never produces a result at all — the loop
    /// ends the turn instead — so cancellation has no spelling here.
    pub fn header(&self) -> String {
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
                "`{}` is not a directory, so the command did not run",
                path.display()
            ),
            Self::NoProcessRecord { path, error } => write!(
                f,
                "the command was launched and then stopped because its process record \
                 could not be written to `{}`: {error}. It may already have had \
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
            Self::NoSuchDirectory(_) => None,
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
    /// The session's background process service, when this shell belongs to a session.
    background: Option<Arc<Background>>,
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
    /// What confines this shell's commands: the executor's live posture.
    #[must_use]
    pub fn posture(&self) -> servo_agent_sdk::SandboxPosture {
        self.executor.posture()
    }

    /// Keep the variables `names` out of every command from here on.
    pub(crate) fn withhold(&mut self, names: Vec<String>) {
        // The environment is already built, so it is what has to lose them.
        self.env.retain(|(name, _)| !names.contains(name));
        if let Some(background) = &self.background {
            background.withhold(&names);
        }
        self.settings.strip.extend(names);
        self.settings.strip.sort();
        self.settings.strip.dedup();
    }

    /// A shell over `executor`, with the environment servo was started with.
    pub fn new(executor: Arc<dyn Executor>, settings: ShellSettings) -> Self {
        Self::with_env(executor, settings, crate::env::vars())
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
        let background = settings
            .session_dir
            .as_deref()
            .map(|dir| Background::new(executor.clone(), env.clone(), settings.grace, dir));
        Self {
            executor,
            settings,
            env,
            background,
        }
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

    /// Run one call with both the session's redaction and its timeout clock.
    pub(crate) async fn run_with_clock_and_redaction(
        &self,
        call: ShellCall<'_>,
        cancel: &CancellationToken,
        live: Option<&dyn OutputTap>,
        redaction: Option<&crate::plugins::RedactionPass>,
        clock: Option<&CallClock>,
    ) -> Result<Outcome, ShellError> {
        let cwd = resolve_dir(
            &self.settings.workspace_root,
            call.dir,
            self.settings.home.as_deref(),
        );
        if !cwd.is_dir() {
            return Err(ShellError::NoSuchDirectory(cwd));
        }
        let budget = Duration::from_secs(self.applied_timeout_s(call.timeout_s));

        // Whatever the executor has to wait for before a spawn, waited for here
        // rather than inside the synchronous spawn, on a runtime that is also
        // drawing a surface.
        self.executor.prepare().await;
        let child = self
            .executor
            .spawn(SpawnSpec {
                program: "bash".to_owned(),
                args: vec!["-c".to_owned(), call.command.to_owned()],
                cwd: cwd.clone(),
                env: self.env.clone(),
                stdin: Stdin::Null,
                command_id: Some(call.call_id.to_owned()),
                grant: call.grant.cloned(),
            })
            .map_err(ShellError::Executor)?;
        // The record is written as the very first thing after `spawn` returns:
        // before any output is read, before the child is asked for anything else,
        // and before stdin could be written. That ordering is the invariant, not an
        // accident -- until the record exists a killed servo has no way to find this
        // group. The shell cannot close the gap between `spawn` returning and the
        // write landing without a supervisor process, so it keeps that gap to one
        // write and nothing else.
        let mut child = Supervisor::start(child, self.settings.guard_dir.as_deref())
            .await
            .map_err(unrecorded)?;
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
        let mut live = Live::new(live);
        let deadline = async move {
            match clock {
                Some(clock) => clock.wait_expired().await,
                None => tokio::time::sleep(budget).await,
            }
        };
        let (status, stopped) = match run_to_exit(
            &mut child,
            output.as_mut(),
            &mut capture,
            cancel,
            &mut live,
            deadline,
        )
        .await?
        {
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

        let finished = capture.finish().await;
        let view = finished.view;
        let output_path = finished.path;
        let output_warning = finished.warning;
        // The shell is told where the file is; the model is told how to name it.
        let named = output_path.as_deref().map(|path| self.named(path));
        let denials = if stopped.is_none() && !status.success() {
            child.denials().await
        } else {
            Vec::new()
        };
        let outcome = Outcome {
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
        create_new_file(dir, raw).await.map(Some)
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
    let mut chunk = [0u8; CHUNK];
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
    let window = tokio::time::sleep(DRAIN);
    tokio::pin!(window);
    let mut chunk = [0u8; CHUNK];
    loop {
        tokio::select! {
            biased;
            _ = &mut window => return,
            // The pipe closing is what this waits for, but output that arrives while
            // it is closing is still output: it goes out on the same timer as a
            // running call's does instead of waiting the window out.
            _ = live.waiting(), if live.holding() => live.flush(false),
            read = output.read(&mut chunk) => match read {
                Ok(0) | Err(_) => return,
                Ok(count) => {
                    capture.push(&chunk[..count]).await;
                    live.push(&chunk[..count]);
                }
            },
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
fn take_text(pending: &mut Vec<u8>) -> String {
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
fn applied_timeout(requested: Option<u64>, default_s: u64, max_s: u64) -> u64 {
    let ceiling = max_s.max(1);
    let fallback = default_s.clamp(1, ceiling);
    requested.unwrap_or(fallback).clamp(1, ceiling)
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
    // A command that pages its output would wait for a keypress nobody can send.
    for (name, value) in [("PAGER", "cat"), ("GIT_PAGER", "cat"), ("TERM", "dumb")] {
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

/// The stem every spilled output is named with: `bash-1.txt`, `bash-2.txt`, …
const SPILL_STEM: &str = "bash";

/// One past the highest `bash-<n>.txt` in `dir`, or 1 when there is none.
///
/// The sequence restarts at nothing and never reuses a number, so the file a
/// result names keeps holding that result; a name that is not
/// `bash-<digits>.txt` is left alone rather than counted.
async fn next_spill_number(dir: &Path) -> std::io::Result<u32> {
    let mut entries = tokio::fs::read_dir(dir).await?;
    let mut highest = 0;
    while let Some(entry) = entries.next_entry().await? {
        let name = entry.file_name();
        let Some(number) = name
            .to_str()
            .and_then(|name| name.strip_prefix(SPILL_STEM))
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

/// Write `raw` to the first free `bash-<n>.txt` in `dir`, counting up from the
/// highest number already there.
///
/// `create_new` makes the choice and the creation one step, so two spills racing
/// for the same number cannot both win it, and an existing file is never
/// replaced.
#[cfg(test)]
async fn create_new_file(dir: &Path, raw: &[u8]) -> std::io::Result<PathBuf> {
    let (path, mut handle) = open_new_file(dir).await?;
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

async fn open_new_file(dir: &Path) -> std::io::Result<(PathBuf, tokio::fs::File)> {
    let mut number = next_spill_number(dir).await?;
    for _ in 0..SPILL_ATTEMPTS {
        number = number.saturating_add(1);
        let path = dir.join(format!("{SPILL_STEM}-{number}.txt"));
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
        format!("no free number for {SPILL_STEM}-<n>.txt after {SPILL_ATTEMPTS} attempts"),
    ))
}

/// A private temporary path beside a spill, used until the redacted copy is
/// known to be the one to keep.
async fn open_spill_temp(dir: &Path) -> std::io::Result<(PathBuf, tokio::fs::File)> {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let serial = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    for attempt in 0..64u32 {
        let path = dir.join(format!(
            ".bash-redacted-{}-{serial}-{attempt}.tmp",
            std::process::id()
        ));
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create_new(true);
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
        "no free redacted spill temporary file",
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

/// The raw file a spill is streaming into, plus the redacted copy when a
/// redaction pass is active.
struct Spill {
    path: PathBuf,
    file: Option<tokio::fs::File>,
    raw_written: u64,
    raw_capped: bool,
    redacted: Option<RedactedSpill>,
    failed: Option<String>,
    cap: u64,
}

struct RedactedSpill {
    path: PathBuf,
    file: Option<tokio::fs::File>,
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
        let (path, mut file) = open_new_file(dir).await?;
        let mut raw_written = 0;
        let mut raw_capped = false;
        if let Err(error) = write_capped(
            &mut file,
            raw_prefix,
            &mut raw_written,
            cap,
            &mut raw_capped,
        )
        .await
        {
            let _ = tokio::fs::remove_file(&path).await;
            return Err(error);
        }
        let redacted = if let Some(pass) = pass {
            let (red_path, mut red_file) = match open_spill_temp(dir).await {
                Ok(file) => file,
                Err(error) => {
                    let _ = tokio::fs::remove_file(&path).await;
                    return Err(error);
                }
            };
            let mut stream = pass.bounded_stream();
            let mut written = 0;
            let mut capped = false;
            let mut changed = false;
            let output = stream.push(pre_text);
            if let Err(error) = write_capped(
                &mut red_file,
                output.as_bytes(),
                &mut written,
                cap,
                &mut capped,
            )
            .await
            {
                let _ = tokio::fs::remove_file(&path).await;
                let _ = tokio::fs::remove_file(&red_path).await;
                return Err(error);
            }
            changed |= stream.changed();
            Some(RedactedSpill {
                path: red_path,
                file: Some(red_file),
                stream,
                written,
                capped,
                changed,
            })
        } else {
            None
        };
        Ok(Self {
            path,
            file: Some(file),
            raw_written,
            raw_capped,
            redacted,
            failed: None,
            cap,
        })
    }

    async fn push_raw(&mut self, raw: &[u8]) {
        if self.failed.is_some() || raw.is_empty() {
            return;
        }
        if self.redacted.as_ref().is_some_and(|red| red.changed) {
            return;
        }
        let result = match self.file.as_mut() {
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
            && let Some(file) = red.file.as_mut()
            && let Err(error) = write_capped(
                file,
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
        self.file = None;
        let _ = tokio::fs::remove_file(&self.path).await;
        if let Some(red) = self.redacted.as_mut() {
            red.file = None;
            let _ = tokio::fs::remove_file(&red.path).await;
        }
    }

    async fn finish(mut self) -> Result<(PathBuf, bool), std::io::Error> {
        if let Some(error) = self.failed {
            return Err(std::io::Error::other(error));
        }
        let result = self.finish_inner().await;
        if result.is_err() {
            let _ = tokio::fs::remove_file(&self.path).await;
            if let Some(red) = self.redacted.as_ref() {
                let _ = tokio::fs::remove_file(&red.path).await;
            }
        }
        result
    }

    async fn finish_inner(&mut self) -> Result<(PathBuf, bool), std::io::Error> {
        if let Some(red) = self.redacted.as_mut() {
            if !red.capped && red.file.is_some() {
                let output = red.stream.finish();
                if let Some(file) = red.file.as_mut() {
                    write_capped(
                        file,
                        output.as_bytes(),
                        &mut red.written,
                        self.cap,
                        &mut red.capped,
                    )
                    .await?;
                }
            }
            red.changed |= red.stream.changed();
            if let Some(file) = red.file.as_mut() {
                file.flush().await?;
                file.sync_all().await?;
            }
        }
        if let Some(file) = self.file.as_mut() {
            file.flush().await?;
            file.sync_all().await?;
        }
        let dir = self
            .path
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));
        if let Some(red) = self.redacted.as_mut() {
            if red.changed {
                red.file = None;
                self.file = None;
                let _ = tokio::fs::remove_file(&self.path).await;
                if let Err(error) = tokio::fs::rename(&red.path, &self.path).await {
                    let _ = tokio::fs::remove_file(&red.path).await;
                    return Err(error);
                }
                let _ = tokio::fs::remove_file(&red.path).await;
                crate::durable::sync_dir(dir, crate::durable::SyncMode::Data)?;
                return Ok((self.path.clone(), red.capped));
            }
            red.file = None;
            let _ = tokio::fs::remove_file(&red.path).await;
            self.redacted = None;
        }
        self.file = None;
        crate::durable::sync_dir(dir, crate::durable::SyncMode::Data)?;
        Ok((self.path.clone(), self.raw_capped))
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
        for ch in text.chars() {
            self.chars += 1;
            if ch == '\0' || ch == char::REPLACEMENT_CHARACTER {
                self.junk += 1;
            }
        }
        let active_before = matches!(self.spill, SpillState::Active(_));
        if !active_before && matches!(self.spill, SpillState::Inactive) {
            self.pending_redact.push_str(text);
        }
        let triggered = self.view.push_str(text);
        if matches!(self.spill, SpillState::Active(_)) {
            let spill = match &mut self.spill {
                SpillState::Active(spill) => spill,
                _ => unreachable!(),
            };
            if active_before {
                spill.push_text(text).await;
            } else {
                let pending = std::mem::take(&mut self.pending_redact);
                let raw = std::mem::take(&mut self.raw_prefix);
                spill.push_raw(&raw).await;
                spill.push_text(&pending).await;
            }
        } else if triggered && matches!(self.spill, SpillState::Inactive) {
            self.start_spill().await;
            if let SpillState::Active(spill) = &mut self.spill {
                spill.push_text(text).await;
            }
        }
    }

    async fn start_spill(&mut self) {
        let Some(dir) = self.outputs_dir.clone() else {
            self.spill = SpillState::Disabled;
            self.raw_prefix.clear();
            self.pending_redact.clear();
            return;
        };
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
        for ch in text.chars() {
            let len = ch.len_utf8() as u64;
            self.total_bytes += len;
            self.active_line = true;
            if self.head_open {
                if self.head.len() as u64 + self.head_cur.len() as u64 + len
                    <= self.head_budget_bytes
                {
                    self.head_cur.push(ch);
                } else {
                    self.head_open = false;
                    self.head_cur.clear();
                }
            }
            self.tail_cur_len += len;
            if !self.tail_overflow {
                if self.tail_cur_len <= self.tail_budget_bytes
                    && self.tail_cur.len() as u64 + len <= self.tail_budget_bytes
                {
                    self.tail_cur.push(ch);
                } else {
                    self.tail_overflow = true;
                    self.tail_cur.clear();
                }
            }
            if ch == '\n' {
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
mod tests {
    use std::path::Path;

    use async_trait::async_trait;
    use servo_agent_sdk::ExecChild;

    use super::*;
    use crate::exec::LocalExecutor;

    /// A shell that runs in `root` with only `PATH` inherited, so the machine
    /// running the test cannot change what these assert.
    fn shell(root: &Path) -> Shell {
        Shell::with_env(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(root),
            [(
                "PATH".to_owned(),
                std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_owned()),
            )],
        )
    }

    fn call(command: &str, timeout_s: u64) -> ShellCall<'_> {
        ShellCall {
            call_id: "call_test",
            command,
            dir: None,
            timeout_s: Some(timeout_s),
            grant: None,
        }
    }

    #[test]
    fn a_timeout_below_the_floor_is_one_second() {
        assert_eq!(applied_timeout(Some(0), 120, 3600), 1);
        assert_eq!(applied_timeout(None, 0, 3600), 1);
    }

    #[test]
    fn a_timeout_above_the_ceiling_is_the_ceiling() {
        assert_eq!(applied_timeout(Some(99_999), 120, 3600), 3600);
    }

    #[test]
    fn no_timeout_is_the_default() {
        assert_eq!(applied_timeout(None, 120, 3600), 120);
    }

    #[test]
    fn a_default_above_the_ceiling_keeps_the_default() {
        assert_eq!(applied_timeout(None, 9000, 3600), 3600);
        assert_eq!(applied_timeout(None, 9000, 10_000), 9000);
    }

    #[test]
    fn output_within_the_limits_is_untouched() {
        let view = view(b"one\ntwo\n", 1024, 400);
        assert_eq!(view.text(None, None), "one\ntwo\n");
        assert_eq!(view.truncation, None);
        assert!(!view.left_something_out());
    }

    #[test]
    fn long_output_keeps_the_head_and_the_tail() {
        let text: String = (0..1000).map(|line| format!("line {line}\n")).collect();
        let view = view(text.as_bytes(), 16384, 400);
        let truncation = view
            .truncation
            .expect("1000 lines are over the 400 line limit");
        assert!(truncation.omitted_lines > 0);
        assert!(truncation.omitted_bytes > 0);
        assert_eq!(view.lines, 1000);
        let kept = view.text(None, None);
        assert!(kept.starts_with("line 0\n"), "the start is kept");
        assert!(kept.ends_with("line 999\n"), "the end is kept");
        assert!(kept.contains("lines /"), "the gap is marked");
        assert!(!kept.contains("full output"), "nothing was saved to name");
    }

    #[test]
    fn a_saved_output_is_named_in_the_marker() {
        let text: String = (0..1000).map(|line| format!("line {line}\n")).collect();
        let view = view(text.as_bytes(), 16384, 400);
        let kept = view.text(Some("$SESSION/outputs/bash-1.txt"), None);
        assert!(
            kept.contains("omitted; full output: $SESSION/outputs/bash-1.txt]"),
            "{kept}"
        );
    }

    /// A test run colours its failures for a terminal, and the surface is one: the
    /// sequences reach it whole, and the copy the model reads is stripped where the
    /// result is built rather than here.
    #[test]
    fn a_coloured_line_is_kept_whole_for_the_surface() {
        let raw = "\u{1b}[32;1mok\u{1b}[0m one\n\u{1b}[1;31mFAILED\u{1b}[0m two\n";
        let view = view(raw.as_bytes(), 16384, 400);
        assert_eq!(view.text(None, None), raw);
        assert_eq!(
            servo_agent_sdk::without_escapes(&view.text(None, None)),
            "ok one\nFAILED two\n"
        );
        assert!(
            !view.left_something_out(),
            "nothing the model can use is gone"
        );
    }

    /// A NUL is junk whatever survives reading it, so a line of printable text with
    /// one trailing NUL is text and not a binary file.
    #[test]
    fn one_junk_byte_in_a_line_of_text_is_not_binary() {
        let mut raw = "x".repeat(99).into_bytes();
        raw.push(0);
        let view = view(&raw, 16384, 400);
        assert!(!view.binary, "{:?}", view.text(None, None));
        assert!(view.text(None, None).contains("xxx"));
    }

    /// A line the command ended is a line, even when a colour sequence was all it
    /// held: the count is what the command wrote.
    #[test]
    fn a_line_of_nothing_but_a_colour_is_still_a_line() {
        let view = view("\u{1b}[32;1m\u{1b}[0m\n".as_bytes(), 16384, 400);
        assert_eq!(view.lines, 1);
    }

    /// The count of what was left out is in lines of what the command wrote, so
    /// cutting a coloured output cannot move the marker's numbers.
    #[test]
    fn a_cut_output_counts_the_lines_it_kept() {
        let mut text = String::new();
        for line in 0..1000 {
            text.push_str(&format!("\u{1b}[32;1mline {line}\u{1b}[0m\n"));
        }
        let view = view(text.as_bytes(), 16384, 400);
        let drawn = view.text(None, None);
        let model = servo_agent_sdk::without_escapes(&drawn);
        assert!(!model.contains('\u{1b}'), "{model:?}");
        let shown = view.head.lines().count() + view.tail.lines().count();
        let dropped = view
            .truncation
            .expect("1000 lines are over the 400 line limit");
        assert_eq!(shown + dropped.omitted_lines, 1000);
    }

    #[test]
    fn one_enormous_line_is_cut_by_bytes() {
        let text = "x".repeat(64 * 1024);
        let view = view(text.as_bytes(), 16384, 400);
        assert!(view.truncation.is_some());
        assert!(view.text(None, None).len() < text.len());
    }

    #[test]
    fn binary_output_is_reported_by_size() {
        let view = view(&[0u8; 64], 16384, 400);
        assert!(view.binary);
        assert_eq!(view.text(None, None), "[binary output, 64 bytes]");
        assert_eq!(view.truncation, None);
    }

    #[test]
    fn binary_output_names_the_saved_file() {
        let view = view(&[0u8; 64], 16384, 400);
        assert_eq!(
            view.text(Some("$SESSION/outputs/bash-1.txt"), None),
            "[binary output, 64 bytes; full output: $SESSION/outputs/bash-1.txt]"
        );
    }

    #[test]
    fn the_environment_is_stripped_and_augmented() {
        let env = command_env(
            [
                ("HOME".to_owned(), "/home/u".to_owned()),
                ("SERVO_TOKEN".to_owned(), "secret".to_owned()),
                ("TERM".to_owned(), "xterm".to_owned()),
            ],
            &servo_agent_sdk::default_env_allow(),
            &["HOME".to_owned()],
            &[("SERVO_SESSION_ID".to_owned(), "abc".to_owned())],
        );
        let env: BTreeMap<_, _> = env.into_iter().collect();
        assert!(
            !env.contains_key("HOME"),
            "a stripped variable never reaches the command"
        );
        assert!(
            !env.contains_key("SERVO_TOKEN"),
            "a variable outside the allowlist never reaches the command"
        );
        assert_eq!(env.get("TERM").map(String::as_str), Some("dumb"));
        assert_eq!(env.get("PAGER").map(String::as_str), Some("cat"));
        assert_eq!(env.get("GIT_PAGER").map(String::as_str), Some("cat"));
        assert_eq!(env.get("SERVO_SESSION_ID").map(String::as_str), Some("abc"));
    }

    /// Every command the bash tool spawns carries the marker the CLI reads. It is
    /// injected after the strip list and wins over anything the caller inherited,
    /// so neither configuration nor a stale outer shell can clear it.
    #[test]
    fn every_command_is_marked_as_running_under_the_bash_tool() {
        let root = std::env::temp_dir();
        let mut settings = ShellSettings::new(&root);
        settings.strip = vec![BASH_ENV.to_owned()];
        let shell = Shell::with_env(
            Arc::new(LocalExecutor::new()),
            settings,
            [
                (BASH_ENV.to_owned(), "0".to_owned()),
                ("HOME".to_owned(), "/home/u".to_owned()),
            ],
        );
        let env: BTreeMap<_, _> = shell.env.iter().cloned().collect();
        assert_eq!(
            env.get(BASH_ENV).map(String::as_str),
            Some("1"),
            "the bash-tool marker survives the strip and replaces an inherited value"
        );
        assert_eq!(env.get("HOME").map(String::as_str), Some("/home/u"));
    }

    /// Everything a tap was handed, in the order it was handed over.
    #[derive(Default)]
    struct Pieces(std::sync::Mutex<Vec<String>>);

    impl Pieces {
        fn joined(&self) -> String {
            self.0.lock().expect("the piece list").concat()
        }

        fn count(&self) -> usize {
            self.0.lock().expect("the piece list").len()
        }
    }

    impl OutputTap for Pieces {
        fn output(&self, data: &str) {
            self.0.lock().expect("the piece list").push(data.to_owned());
        }
    }

    #[tokio::test]
    async fn a_running_command_hands_its_output_over_as_it_arrives() {
        let root = std::env::temp_dir();
        let shell = Shell::with_env(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(&root),
            Vec::new(),
        );
        let pieces = Pieces::default();
        let outcome = shell
            .run_with(
                call("printf 'first\\n'; sleep 0.3; printf 'second\\n'", 30),
                &CancellationToken::new(),
                Some(&pieces),
            )
            .await
            .expect("the command runs");

        assert_eq!(outcome.output, "first\nsecond\n");
        assert_eq!(
            pieces.joined(),
            outcome.output,
            "every byte was handed over"
        );
        assert!(
            pieces.count() >= 2,
            "the two writes arrived as two pieces, not one: {:?}",
            pieces.joined()
        );
    }

    #[tokio::test]
    async fn output_shown_while_running_is_cut_into_bounded_pieces() {
        let root = std::env::temp_dir();
        let mut settings = ShellSettings::new(&root);
        settings.inline_output_bytes = 8 * 1024 * 1024;
        settings.inline_output_lines = 1_000_000;
        let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
        let pieces = Pieces::default();
        let bytes = 512 * 1024;
        let outcome = shell
            .run_with(
                call(&format!("head -c {bytes} /dev/zero | tr '\\0' 'x'"), 30),
                &CancellationToken::new(),
                Some(&pieces),
            )
            .await
            .expect("the command runs");

        assert_eq!(pieces.joined(), outcome.output, "the pieces are the output");
        // One piece per 16 KiB is the ceiling the coalescer holds itself to, so a
        // 512 KiB command is a few dozen pieces rather than one per read.
        let ceiling = bytes / LIVE_BYTES + 4;
        assert!(
            pieces.count() <= ceiling,
            "{} pieces for {bytes} bytes, ceiling {ceiling}",
            pieces.count()
        );
    }

    #[tokio::test]
    async fn output_written_while_a_command_is_stopping_arrives_before_the_stop_finishes() {
        let root = std::env::temp_dir();
        let mut settings = ShellSettings::new(&root);
        settings.grace = std::time::Duration::from_secs(4);
        let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
        // The trap writes and then keeps going, so its text can only come out
        // during the stop, and the call reports when the grace period runs out.
        // Read during the stop and the text arrives a budget later; read after it
        // and the text arrives when the call already has its answer.
        let pieces = Timed::default();
        pieces.started();
        let outcome = shell
            .run_with(
                call("trap 'printf bye; sleep 30' INT; printf hi; sleep 30", 1),
                &CancellationToken::new(),
                Some(&pieces),
            )
            .await
            .expect("the command runs");

        assert_eq!(outcome.stopped, Some(Stop::Timeout));
        assert_eq!(outcome.output, "hibye", "the trap wrote before it died");
        let bye = pieces.waited().expect("the trap's text was handed over");
        assert!(
            bye < std::time::Duration::from_millis(2500),
            "the trap's text waited for the stop to finish: {bye:?}"
        );
    }

    /// Hands every piece over and remembers how long the trap's text waited.
    #[derive(Default)]
    struct Timed {
        started: std::sync::Mutex<Option<std::time::Instant>>,
        bye: std::sync::Mutex<Option<std::time::Duration>>,
    }

    impl Timed {
        fn started(&self) {
            *self.started.lock().expect("the start") = Some(std::time::Instant::now());
        }

        fn waited(&self) -> Option<std::time::Duration> {
            *self.bye.lock().expect("the wait")
        }
    }

    impl OutputTap for Timed {
        fn output(&self, data: &str) {
            if !data.contains("bye") {
                return;
            }
            let started = *self.started.lock().expect("the start");
            *self.bye.lock().expect("the wait") = Some(started.expect("started first").elapsed());
        }
    }

    #[tokio::test]
    async fn a_call_with_no_tap_still_runs() {
        let root = std::env::temp_dir();
        let shell = Shell::with_env(
            Arc::new(LocalExecutor::new()),
            ShellSettings::new(&root),
            Vec::new(),
        );
        let outcome = shell
            .run(call("printf 'quiet\\n'", 30), &CancellationToken::new())
            .await
            .expect("the command runs");
        assert_eq!(outcome.output, "quiet\n");
    }

    /// A character split across two reads is one character, not two replacement
    /// marks: the half that arrived first waits for the half that finishes it.
    #[test]
    fn a_character_split_across_the_edge_survives_the_wait() {
        let bytes = "héllo".as_bytes();
        let mut pending = bytes[..2].to_vec();
        assert_eq!(take_text(&mut pending), "h", "the partial é is held back");
        assert_eq!(pending, &bytes[1..2]);
        pending.extend_from_slice(&bytes[2..]);
        assert_eq!(take_text(&mut pending), "éllo");
        assert!(pending.is_empty());
    }

    /// A byte that is definitely invalid says nothing about the bytes after it, so
    /// a half-written character behind one still waits for the read that finishes
    /// it instead of being drawn as two replacement marks.
    #[test]
    fn a_half_written_character_behind_an_invalid_byte_still_arrives() {
        let bytes = "hé".as_bytes();
        let mut pending = b"\xffh".to_vec();
        pending.extend_from_slice(&bytes[1..2]);
        let text = take_text(&mut pending);
        assert!(text.starts_with('\u{fffd}'), "{text}");
        assert!(text.ends_with('h'), "{text}");
        assert_eq!(pending, &bytes[1..2], "the half-written é is held back");
        pending.extend_from_slice(&bytes[2..]);
        assert_eq!(take_text(&mut pending), "é");
    }

    /// Bytes that never become a character are replaced rather than ignored, and
    /// the tail of the command is still handed over.
    #[test]
    fn invalid_bytes_are_replaced_and_nothing_is_left_behind() {
        let mut pending = b"ok\xff".to_vec();
        let text = take_text(&mut pending);
        assert!(text.starts_with("ok"), "{text}");
        assert!(text.contains('\u{fffd}'), "{text}");
        assert!(pending.is_empty(), "nothing valid-looking is left to hold");
    }

    #[tokio::test]
    async fn a_finished_call_leaves_no_record_of_its_process_group() {
        let root = std::env::temp_dir();
        let records = tempfile::tempdir().expect("a temporary directory");
        let mut settings = ShellSettings::new(&root);
        settings.guard_dir = Some(records.path().to_path_buf());
        let shell = Shell::with_env(
            Arc::new(LocalExecutor::new()),
            settings.clone(),
            crate::env::vars(),
        );
        shell
            .run(call("exit 0", 30), &CancellationToken::new())
            .await
            .expect("the command runs");
        assert_eq!(
            std::fs::read_dir(records.path())
                .expect("the record directory")
                .count(),
            0,
            "a record is deleted when the call ends"
        );
        assert!(shell.reconcile().reaped.is_empty(), "nothing to reconcile");
    }

    #[tokio::test]
    async fn a_call_that_saves_its_output_still_leaves_no_record() {
        let root = std::env::temp_dir();
        let records = tempfile::tempdir().expect("a temporary directory");
        let outputs = scratch("guarded-spill");
        let mut settings = ShellSettings::new(&root);
        settings.guard_dir = Some(records.path().to_path_buf());
        settings.outputs_dir = Some(outputs.clone());
        settings.inline_output_lines = 2;

        let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
        let outcome = shell
            .run(call("printf 'a\\nb\\nc\\n'", 30), &CancellationToken::new())
            .await
            .expect("the command runs");

        assert!(outcome.output_path.is_some(), "the output was spilled");
        assert_eq!(
            std::fs::read_dir(records.path())
                .expect("the record directory")
                .count(),
            0,
            "the record is deleted after the output is saved"
        );
        std::fs::remove_dir_all(&outputs).ok();
    }

    #[tokio::test]
    async fn reconciling_without_records_reports_nothing() {
        let root = std::env::temp_dir();
        let mut settings = ShellSettings::new(&root);
        settings.guard_dir = Some(root.join("definitely/not/here"));
        let shell = Shell::with_env(
            Arc::new(LocalExecutor::new()),
            settings.clone(),
            crate::env::vars(),
        );
        let reconciled = shell.reconcile();
        assert!(reconciled.reaped.is_empty());
        assert!(
            reconciled.failed.is_empty(),
            "a directory that was never made is not a failure: {:?}",
            reconciled.failed
        );
    }

    #[test]
    fn each_verdict_is_handed_over_before_the_next_record_is_touched() {
        let root = std::env::temp_dir();
        let records = tempfile::tempdir().expect("a temporary directory");
        let mut settings = ShellSettings::new(&root);
        settings.guard_dir = Some(records.path().to_path_buf());
        let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
        for name in ["one.guard", "two.guard"] {
            // A record another executor wrote whose group is already gone: it is
            // settled as `Gone`, which is the only verdict needed to see when the
            // sink runs.
            std::fs::write(
                records.path().join(name),
                b"other\t999999999\t1700000000000\n",
            )
            .expect("write");
        }

        let mut left = Vec::new();
        let found = shell.reconcile_with(|_, _| {
            left.push(
                std::fs::read_dir(records.path())
                    .expect("the record directory")
                    .count(),
            );
            ControlFlow::Continue(())
        });

        assert_eq!(found.reaped, [Reaped::Gone, Reaped::Gone]);
        assert_eq!(
            left,
            [1, 0],
            "a verdict arrives while the other record is still there"
        );
    }

    /// A caller that cannot make one verdict durable stops the pass: settling
    /// the rest would delete their records with nowhere to put the outcomes. The
    /// record the pass never reached is still on disk, so the next resume can
    /// settle it.
    #[test]
    fn a_verdict_that_is_not_kept_stops_the_pass() {
        let root = std::env::temp_dir();
        let records = tempfile::tempdir().expect("a temporary directory");
        let mut settings = ShellSettings::new(&root);
        settings.guard_dir = Some(records.path().to_path_buf());
        let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
        for name in ["one.guard", "two.guard"] {
            std::fs::write(records.path().join(name), b"other\t4242\t1700000000000\n")
                .expect("write");
        }

        let mut settled = Vec::new();
        let found = shell.reconcile_with(|record, reaped| {
            settled.push((
                record
                    .file_name()
                    .and_then(std::ffi::OsStr::to_str)
                    .map(str::to_owned),
                reaped.clone(),
            ));
            ControlFlow::Break(())
        });

        assert_eq!(found.reaped.len(), 1, "the pass stops at the first verdict");
        assert_eq!(settled.len(), 1, "only the verdict it reached was kept");
        let left: Vec<String> = std::fs::read_dir(records.path())
            .expect("the record directory")
            .map(|entry| {
                entry
                    .expect("an entry")
                    .file_name()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        assert_eq!(
            left.len(),
            1,
            "the record the pass never reached is still there: {left:?}"
        );
        assert_ne!(
            Some(&left[0]),
            settled[0].0.as_ref(),
            "the record left behind is the one that was not settled: {left:?}"
        );
    }

    #[test]
    fn the_sink_is_told_which_record_each_verdict_settled() {
        let root = std::env::temp_dir();
        let records = tempfile::tempdir().expect("a temporary directory");
        let mut settings = ShellSettings::new(&root);
        settings.guard_dir = Some(records.path().to_path_buf());
        let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
        for name in ["one.guard", "two.guard"] {
            // A record another executor wrote whose group is already gone settles
            // as `Gone`, which names no process: the file name is all a caller can
            // match it against later.
            std::fs::write(
                records.path().join(name),
                b"other\t999999999\t1700000000000\n",
            )
            .expect("write");
        }

        let mut settled = Vec::new();
        shell.reconcile_with(|record, reaped| {
            settled.push((
                record
                    .file_name()
                    .and_then(std::ffi::OsStr::to_str)
                    .map(str::to_owned),
                reaped.clone(),
            ));
            ControlFlow::Continue(())
        });
        settled.sort_by(|one, two| one.0.cmp(&two.0));

        assert_eq!(
            settled,
            [
                (Some("one.guard".to_owned()), Reaped::Gone),
                (Some("two.guard".to_owned()), Reaped::Gone),
            ],
            "each verdict arrives with the guard file it settled"
        );
    }

    /// A child that records the path it was handed, so a test can see what the
    /// shell reserved before any executor wrote it.
    struct StubChild {
        fails: bool,
        paths: Arc<std::sync::Mutex<Vec<PathBuf>>>,
    }

    #[async_trait]
    impl ExecChild for StubChild {
        fn stdin(&mut self) -> Option<Box<dyn tokio::io::AsyncWrite + Send + Unpin>> {
            None
        }

        fn output(&mut self) -> Box<dyn AsyncRead + Send + Unpin> {
            Box::new(tokio::io::empty())
        }

        fn signal_group(&self, _: Signal) -> servo_agent_sdk::Result<()> {
            Ok(())
        }

        fn guard(&self, path: &Path) -> servo_agent_sdk::Result<()> {
            if self.fails {
                return Err(Error::Process("the record cannot be written".to_owned()));
            }
            self.paths
                .lock()
                .expect("the paths")
                .push(path.to_path_buf());
            Ok(())
        }

        async fn wait(&mut self) -> servo_agent_sdk::Result<ExitStatus> {
            Ok(ExitStatus {
                code: Some(0),
                signal: None,
            })
        }
    }

    fn stub(fails: bool) -> (StubChild, Arc<std::sync::Mutex<Vec<PathBuf>>>) {
        let paths = Arc::new(std::sync::Mutex::new(Vec::new()));
        (
            StubChild {
                fails,
                paths: Arc::clone(&paths),
            },
            paths,
        )
    }

    /// Notes the order its two steps are asked in.
    struct Ordered {
        steps: Arc<std::sync::Mutex<Vec<&'static str>>>,
    }

    impl Executor for Ordered {
        fn id(&self) -> &str {
            "ordered"
        }

        fn info(&self) -> servo_agent_sdk::ExecutorInfo {
            servo_agent_sdk::ExecutorInfo::new(false, "ordered")
        }

        fn prepare(&self) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + '_>> {
            Box::pin(async move {
                tokio::task::yield_now().await;
                self.steps.lock().expect("steps").push("prepare");
            })
        }

        fn spawn(&self, spec: SpawnSpec) -> servo_agent_sdk::Result<Box<dyn ExecChild>> {
            self.steps.lock().expect("steps").push("spawn");
            LocalExecutor::new().spawn(spec)
        }
    }

    #[tokio::test]
    async fn an_executor_is_prepared_before_each_spawn() {
        let steps = Arc::new(std::sync::Mutex::new(Vec::new()));
        let shell = Shell::with_env(
            Arc::new(Ordered {
                steps: Arc::clone(&steps),
            }),
            ShellSettings::new(std::env::temp_dir()),
            [("PATH".to_owned(), "/usr/bin:/bin".to_owned())],
        );

        for _ in 0..2 {
            shell
                .run(call("true", 30), &CancellationToken::new())
                .await
                .expect("it runs");
        }

        assert_eq!(
            *steps.lock().expect("steps"),
            ["prepare", "spawn"].repeat(2)
        );
    }

    #[tokio::test]
    async fn a_record_name_another_record_holds_is_never_reused() {
        let records = tempfile::tempdir().expect("a temporary directory");

        // A record a killed servo left behind, on the ordinal this process would
        // otherwise reach first. Its pid is this process's, which is the collision.
        let existing = records
            .path()
            .join(format!("{}-0.guard", std::process::id()));
        let original = b"none\t4242\t1700000000000\n";
        std::fs::write(&existing, original).expect("the earlier record");

        let (child, paths) = stub(false);
        let mut supervisor = Supervisor::start(Box::new(child), Some(records.path()))
            .await
            .expect("a record path");
        let reserved = paths
            .lock()
            .expect("the paths")
            .first()
            .cloned()
            .expect("the guard was written");

        assert_ne!(reserved, existing, "the taken name is skipped");
        assert_eq!(
            std::fs::read(&existing).expect("the earlier record survives"),
            original,
            "the older, possibly live group keeps its only record"
        );
        assert!(
            reserved.exists(),
            "the name is reserved before the executor is handed it"
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&reserved)
                .expect("metadata")
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600, "a record names a process group");
        }
        supervisor.disarm();
        assert!(!reserved.exists());
    }

    #[tokio::test]
    async fn a_reserved_name_the_executor_cannot_fill_is_released() {
        let records = tempfile::tempdir().expect("a temporary directory");
        let (child, _) = stub(true);
        let error = unrecorded(
            Supervisor::start(Box::new(child), Some(records.path()))
                .await
                .expect_err("an unrecorded command is not a success"),
        );

        assert!(
            matches!(error, ShellError::NoProcessRecord { .. }),
            "{error:?}"
        );
        assert_eq!(
            std::fs::read_dir(records.path())
                .expect("the record directory")
                .count(),
            0,
            "an empty reservation names no group and is not left behind"
        );
    }

    #[tokio::test]
    async fn a_guard_directory_that_cannot_be_read_is_reported() {
        let root = std::env::temp_dir();
        let records = tempfile::tempdir().expect("a temporary directory");
        // A regular file where the record directory should be. The pass cannot
        // tell whether anything is running, so it says so instead of reporting
        // an idle session.
        let blocker = records.path().join("not-a-directory");
        std::fs::write(&blocker, b"in the way").expect("the blocker is written");
        let mut settings = ShellSettings::new(&root);
        settings.guard_dir = Some(blocker.clone());
        let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());

        let reconciled = shell.reconcile();
        assert!(reconciled.reaped.is_empty());
        assert_eq!(reconciled.failed.len(), 1, "{:?}", reconciled.failed);
        assert!(
            reconciled.failed[0].contains("not-a-directory"),
            "the failed record is named: {}",
            reconciled.failed[0]
        );
    }

    #[tokio::test]
    async fn a_command_whose_record_cannot_be_written_is_stopped_and_says_so() {
        let root = std::env::temp_dir();
        let dir = tempfile::tempdir().expect("a temporary directory");
        let blocker = dir.path().join("blocked");
        std::fs::write(&blocker, b"in the way").expect("the blocker is written");
        let marker = dir.path().join("ran");
        let mut settings = ShellSettings::new(&root);
        settings.guard_dir = Some(blocker.join("run"));
        let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());

        let error = shell
            .run(
                call(&format!("sleep 0.5; touch {}", marker.display()), 30),
                &CancellationToken::new(),
            )
            .await
            .expect_err("a command with no record does not run");

        assert!(
            matches!(error, ShellError::NoProcessRecord { .. }),
            "{error:?}"
        );
        // The child is spawned before there is anywhere to record it, so the call
        // may not claim it never started: a model told that would run it again.
        let message = error.to_string();
        assert!(message.contains("was launched"), "{message}");
        assert!(message.contains("then stopped"), "{message}");
        assert!(
            message.contains("may already have had effects"),
            "{message}"
        );
        assert!(!message.contains("was not started"), "{message}");
        assert!(message.contains("process record"), "{message}");
        tokio::time::sleep(Duration::from_millis(900)).await;
        assert!(
            !marker.exists(),
            "the child was stopped rather than left running unrecorded"
        );
    }

    #[tokio::test]
    async fn a_command_runs_in_the_workspace_root() {
        let root = std::env::temp_dir();
        let outcome = shell(&root)
            .run(call("pwd", 30), &CancellationToken::new())
            .await
            .expect("a command in an existing directory runs");
        assert!(outcome.status.success());
        assert_eq!(outcome.cwd, root);
        assert_eq!(outcome.stopped, None);
        assert!(
            outcome.header().starts_with("exit=0 "),
            "{}",
            outcome.header()
        );
    }

    #[tokio::test]
    async fn a_granted_run_leaves_nothing_running_behind_it() {
        let records = tempfile::tempdir().expect("a temporary directory");
        let survivor = records.path().join("survived");
        let command = format!(
            "(sleep 0.3; touch {}) >/dev/null 2>&1 & exit 0",
            survivor.display()
        );
        for (grant, expected) in [(None, true), (Some(Grant::Unsandboxed), false)] {
            std::fs::remove_file(&survivor).ok();
            shell(records.path())
                .run(
                    ShellCall {
                        grant: grant.as_ref(),
                        ..call(&command, 30)
                    },
                    &CancellationToken::new(),
                )
                .await
                .expect("the command ran");
            if expected {
                // The command's own background sleep gives the survivor time to
                // run; wait for the result instead of betting on a fixed delay.
                let deadline = Instant::now() + Duration::from_secs(5);
                while !survivor.exists() {
                    assert!(
                        Instant::now() < deadline,
                        "the grant did not leave the child's background command alone"
                    );
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            } else {
                // Proving a process was killed needs a window past when it would
                // have touched the file.
                tokio::time::sleep(Duration::from_millis(700)).await;
                assert!(
                    !survivor.exists(),
                    "a grant run was stopped before its background child finished"
                );
            }
        }
    }

    #[tokio::test]
    async fn a_missing_dir_runs_nothing() {
        let root = std::env::temp_dir();
        let error = shell(&root)
            .run(
                ShellCall {
                    call_id: "call_missing",
                    command: "exit 7",
                    dir: Some("definitely/not/here"),
                    timeout_s: None,
                    grant: None,
                },
                &CancellationToken::new(),
            )
            .await
            .expect_err("a directory that does not exist is refused");
        assert!(matches!(error, ShellError::NoSuchDirectory(_)));
    }

    #[tokio::test]
    async fn a_tilde_dir_expands_to_the_home_directory() {
        let root = std::env::temp_dir();
        let home = std::env::temp_dir();
        let mut settings = ShellSettings::new(&root);
        settings.home = Some(home.clone());
        let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
        let outcome = shell
            .run(
                ShellCall {
                    call_id: "call_home",
                    command: "pwd",
                    dir: Some("~"),
                    timeout_s: Some(30),
                    grant: None,
                },
                &CancellationToken::new(),
            )
            .await
            .expect("the home directory exists");
        assert_eq!(outcome.cwd, home);
    }

    #[tokio::test]
    async fn a_command_that_outlives_its_timeout_is_killed() {
        let root = std::env::temp_dir();
        let mut settings = ShellSettings::new(&root);
        settings.grace = Duration::from_millis(200);
        let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
        let outcome = shell
            .run(call("sleep 30", 1), &CancellationToken::new())
            .await
            .expect("a timed out command still reports");
        assert_eq!(outcome.stopped, Some(Stop::Timeout));
        assert!(
            outcome.header().contains(" timeout "),
            "{}",
            outcome.header()
        );
        assert!(!outcome.status.success());
    }

    #[tokio::test]
    async fn a_backgrounded_child_does_not_hold_the_call_open() {
        let root = std::env::temp_dir();
        let outcome = shell(&root)
            .run(
                call("sleep 30 & echo started", 30),
                &CancellationToken::new(),
            )
            .await
            .expect("a backgrounded child is the caller's problem, not the call's");
        assert!(outcome.status.success());
        assert!(outcome.output.contains("started"), "{}", outcome.output);
        // A call that waited for the looped child is stopped by nextest's slow
        // timeout instead of being compared against a wall-clock bound.
    }

    #[tokio::test]
    async fn cancelling_stops_the_command() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let marker = dir.path().join("started");
        let mut settings = ShellSettings::new(dir.path());
        settings.grace = Duration::from_millis(200);
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let waiter_marker = marker.clone();
        let canceller = tokio::spawn(async move {
            while !waiter_marker.exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            token.cancel();
        });
        // A shell owns no state, so it can be borrowed across the await.
        let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
        let command = format!("touch {}; sleep 30", marker.display());
        let outcome = shell
            .run(call(&command, 30), &cancel)
            .await
            .expect("a cancelled command still reports");
        canceller.await.expect("the canceller finishes");
        assert_eq!(outcome.stopped, Some(Stop::Cancelled));
    }

    /// A shell that saves whatever it leaves out into `outputs`.
    fn saving_shell(root: &Path, outputs: &Path) -> Shell {
        let mut settings = ShellSettings::new(root);
        settings.outputs_dir = Some(outputs.to_owned());
        settings.inline_output_lines = 20;
        Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new())
    }

    /// A directory inside the temp dir, unique to this test process.
    ///
    /// Any leftover from an earlier run is removed first, so a test that expects
    /// the first spill to take the unsuffixed name does not see yesterday's file.
    fn scratch(name: &str) -> PathBuf {
        let path =
            std::env::temp_dir().join(format!("servo-outputs-{name}-{}", std::process::id()));
        std::fs::remove_dir_all(&path).ok();
        path
    }

    #[tokio::test]
    async fn a_saved_binary_output_without_a_secret_is_unchanged_under_a_redactor() {
        struct Masks;
        impl servo_agent_sdk::Redactor for Masks {
            fn id(&self) -> &str {
                "masks"
            }
            fn redact(&self, text: &str, _: &[String]) -> servo_agent_sdk::Redaction {
                servo_agent_sdk::Redaction {
                    count: text.matches("hunter2").count(),
                    text: text.replace("hunter2", "[redacted]"),
                }
            }
        }

        let dir = tempfile::tempdir().expect("a temporary directory");
        let outputs = dir.path().join("outputs");
        let shell = saving_shell(dir.path(), &outputs);
        let boundary = crate::plugins::RedactionBoundary::new(Some(Arc::new(Masks)), None);
        let pass = boundary.pass();
        let outcome = shell
            .run_with_redaction(
                call("for i in $(seq 1 30); do printf '\\377\\376\\n'; done", 30),
                &CancellationToken::new(),
                None,
                pass.as_ref(),
            )
            .await
            .expect("the command runs");
        let path = outcome.output_path.expect("the output spilled");
        let saved = std::fs::read(path).expect("the spilled output is readable");
        assert_eq!(saved, b"\xff\xfe\n".repeat(30));
    }

    #[tokio::test]
    async fn a_saved_output_is_owner_only() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().expect("a temporary directory");
        let path = create_new_file(dir.path(), b"secret")
            .await
            .expect("the output is saved");
        let mode = std::fs::metadata(&path)
            .expect("the saved output")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode, 0o600,
            "another user must not be able to read a command's output"
        );
    }

    #[tokio::test]
    async fn a_long_command_saves_the_whole_output() {
        let root = std::env::temp_dir();
        let outputs = scratch("long");
        let outcome = saving_shell(&root, &outputs)
            .run(
                call("for i in $(seq 1 100); do echo line $i; done", 30),
                &CancellationToken::new(),
            )
            .await
            .expect("a long output still runs");
        let path = outcome
            .output_path
            .clone()
            .expect("100 lines are over the 20 line limit");
        assert_eq!(path, outputs.join("bash-1.txt"));
        let saved = std::fs::read_to_string(&path).expect("the whole output is on disk");
        assert!(saved.contains("line 1\n") && saved.contains("line 100\n"));
        assert_eq!(outcome.output_lines, 100);
        assert!(
            outcome
                .output
                .contains(&format!("full output: {}", path.display())),
            "{}",
            outcome.output
        );
        std::fs::remove_dir_all(&outputs).ok();
    }

    #[tokio::test]
    async fn a_short_command_saves_nothing() {
        let root = std::env::temp_dir();
        let outputs = scratch("short");
        let outcome = saving_shell(&root, &outputs)
            .run(call("echo hi", 30), &CancellationToken::new())
            .await
            .expect("a short output runs");
        assert_eq!(outcome.output_path, None);
        assert_eq!(outcome.output, "hi\n");
        assert_eq!(outcome.output_bytes, 3);
        assert_eq!(outcome.output_lines, 1);
        assert!(!outputs.exists(), "nothing was written");
    }

    #[tokio::test]
    async fn a_binary_output_is_saved_and_named() {
        let root = std::env::temp_dir();
        let outputs = scratch("binary");
        let outcome = saving_shell(&root, &outputs)
            .run(call("head -c 64 /dev/zero", 30), &CancellationToken::new())
            .await
            .expect("a binary output runs");
        assert!(outcome.binary);
        let path = outcome.output_path.clone().expect("the bytes are saved");
        assert_eq!(
            std::fs::read(&path).expect("the bytes are on disk"),
            [0u8; 64]
        );
        assert!(
            outcome.output.contains(&format!(
                "[binary output, 64 bytes; full output: {}",
                path.display()
            )),
            "{}",
            outcome.output
        );
        std::fs::remove_dir_all(&outputs).ok();
    }

    #[tokio::test]
    async fn an_output_is_named_by_sequence_not_by_the_call_id() {
        let root = std::env::temp_dir();
        let outputs = scratch("escape");
        let mut settings = ShellSettings::new(&root);
        settings.outputs_dir = Some(outputs.clone());
        // One byte inline, so any output at all is saved.
        settings.inline_output_bytes = 1;
        settings.inline_output_lines = 1;
        let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
        let outcome = shell
            .run(
                ShellCall {
                    call_id: "../../escaped",
                    command: "echo hi",
                    dir: None,
                    timeout_s: Some(30),
                    grant: None,
                },
                &CancellationToken::new(),
            )
            .await
            .expect("the call runs");
        let path = outcome.output_path.expect("the output was saved");
        assert_eq!(path, outputs.join("bash-1.txt"));
        assert_eq!(
            path.parent(),
            Some(outputs.as_path()),
            "the file stayed inside the directory it was named for"
        );
        std::fs::remove_dir_all(&outputs).ok();
    }

    #[tokio::test]
    async fn a_spill_number_continues_past_what_is_already_there() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        // The number is read from the names that are there, so a resumed session
        // keeps counting instead of writing over the file it already pointed at.
        std::fs::write(dir.path().join("bash-7.txt"), b"seven").expect("the seed file");
        std::fs::write(dir.path().join("notes.txt"), b"not a spill").expect("the decoy file");
        std::fs::write(dir.path().join("bash-x.txt"), b"not a number").expect("the decoy file");

        let path = create_new_file(dir.path(), b"eight")
            .await
            .expect("the output is saved");
        assert_eq!(path, dir.path().join("bash-8.txt"));
        assert_eq!(
            std::fs::read(dir.path().join("bash-7.txt")).expect("the seed survived"),
            b"seven",
            "an earlier result's file was not replaced"
        );
    }

    #[tokio::test]
    async fn two_spills_keep_their_own_files() {
        let root = std::env::temp_dir();
        let outputs = scratch("collide");
        let shell = saving_shell(&root, &outputs);
        // Each command writes a line of its own, so a file that was overwritten is
        // visible in its content.
        let first_call = ShellCall {
            call_id: "call/a",
            command: "echo first; for i in $(seq 1 100); do echo line $i; done",
            dir: None,
            timeout_s: Some(30),
            grant: None,
        };
        let second_call = ShellCall {
            call_id: "call_a",
            command: "echo second; for i in $(seq 1 100); do echo line $i; done",
            dir: None,
            timeout_s: Some(30),
            grant: None,
        };

        let first = shell
            .run(first_call, &CancellationToken::new())
            .await
            .expect("the first spill runs");
        let first_path = first.output_path.clone().expect("100 lines are saved");
        let second = shell
            .run(second_call, &CancellationToken::new())
            .await
            .expect("the second spill runs");
        let second_path = second.output_path.clone().expect("100 lines are saved");

        assert_ne!(
            first_path, second_path,
            "two call ids must not share one file"
        );
        assert_eq!(first_path, outputs.join("bash-1.txt"));
        assert_eq!(second_path, outputs.join("bash-2.txt"));
        let first_saved = std::fs::read_to_string(&first_path).expect("the first file is there");
        assert!(
            first_saved.starts_with("first\n"),
            "the first result's file was replaced: {first_saved}"
        );
        let second_saved = std::fs::read_to_string(&second_path).expect("the second file is there");
        assert!(second_saved.starts_with("second\n"), "{second_saved}");
        std::fs::remove_dir_all(&outputs).ok();
    }

    #[tokio::test]
    async fn two_spills_of_one_call_keep_both_files() {
        let root = std::env::temp_dir();
        let outputs = scratch("reuse");
        let shell = saving_shell(&root, &outputs);
        let command = "for i in $(seq 1 100); do echo line $i; done";

        let first = shell
            .run(call(command, 30), &CancellationToken::new())
            .await
            .expect("the first spill runs");
        let first_path = first.output_path.clone().expect("100 lines are saved");
        let saved = std::fs::read_to_string(&first_path).expect("the first file is there");
        let second = shell
            .run(call(command, 30), &CancellationToken::new())
            .await
            .expect("the second spill runs");
        let second_path = second.output_path.clone().expect("100 lines are saved");

        assert_eq!(first_path, outputs.join("bash-1.txt"));
        assert_eq!(second_path, outputs.join("bash-2.txt"));
        assert_eq!(
            std::fs::read_to_string(&first_path).expect("the first file survived"),
            saved,
            "the second spill did not overwrite the first result's file"
        );
        std::fs::remove_dir_all(&outputs).ok();
    }

    #[tokio::test]
    async fn the_session_directory_is_the_session_variable() {
        let root = std::env::temp_dir();
        let session = scratch("session-env");
        let mut settings = ShellSettings::new(&root);
        settings.session_dir = Some(session.clone());
        let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());

        let outcome = shell
            .run(
                call(r#"printf '%s' "$SESSION""#, 30),
                &CancellationToken::new(),
            )
            .await
            .expect("the command runs");

        assert_eq!(outcome.output, session.display().to_string());
        std::fs::remove_dir_all(&session).ok();
    }

    /// A spilled result names its file through `$SESSION`, and that name is a
    /// command: the next call expands it and reads what this one left out.
    #[tokio::test]
    async fn a_spilled_output_is_named_through_the_session() {
        let root = std::env::temp_dir();
        let session = scratch("session-name");
        let mut settings = ShellSettings::new(&root);
        settings.session_dir = Some(session.clone());
        settings.outputs_dir = Some(session.join("outputs"));
        settings.inline_output_lines = 20;
        let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());

        let outcome = shell
            .run(
                call("for i in $(seq 1 100); do echo line $i; done", 30),
                &CancellationToken::new(),
            )
            .await
            .expect("the call runs");

        let path = outcome.output_path.clone().expect("100 lines are saved");
        assert_eq!(
            path,
            session.join("outputs/bash-1.txt"),
            "the file is inside the session"
        );
        assert!(
            outcome
                .output
                .contains("; full output: $SESSION/outputs/bash-1.txt]"),
            "{}",
            outcome.output
        );
        assert!(
            !outcome.output.contains(&session.display().to_string()),
            "the result names no absolute path: {}",
            outcome.output
        );

        let read_back = shell
            .run(
                call(r#"tail -1 "$SESSION/outputs/bash-1.txt""#, 30),
                &CancellationToken::new(),
            )
            .await
            .expect("the marker works as a command");
        assert_eq!(read_back.output, "line 100\n");
        std::fs::remove_dir_all(&session).ok();
    }

    /// A file the session does not own has nothing shorter to be called, so the
    /// result says where it is.
    #[tokio::test]
    async fn a_spill_outside_the_session_is_named_by_its_path() {
        let root = std::env::temp_dir();
        let session = scratch("session-elsewhere");
        let outputs = scratch("outside").join("outputs");
        let mut settings = ShellSettings::new(&root);
        settings.session_dir = Some(session.clone());
        settings.outputs_dir = Some(outputs.clone());
        settings.inline_output_lines = 20;
        let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());

        let outcome = shell
            .run(
                call("for i in $(seq 1 100); do echo line $i; done", 30),
                &CancellationToken::new(),
            )
            .await
            .expect("the call runs");

        let path = outputs.join("bash-1.txt");
        assert_eq!(outcome.output_path, Some(path.clone()));
        assert!(
            outcome
                .output
                .contains(&format!("; full output: {}]", path.display())),
            "{}",
            outcome.output
        );
        std::fs::remove_dir_all(&session).ok();
        std::fs::remove_dir_all(outputs.parent().expect("the scratch root")).ok();
    }

    #[tokio::test]
    async fn a_spill_that_cannot_be_written_is_reported() {
        let root = std::env::temp_dir();
        let outputs = scratch("unwritable");
        // A regular file where the outputs directory should be: the spill cannot
        // even create its directory, and the command itself still succeeds.
        std::fs::create_dir_all(&outputs).expect("the scratch directory is made");
        let blocker = outputs.join("blocked");
        std::fs::write(&blocker, b"not a directory").expect("the blocker is written");
        let mut settings = ShellSettings::new(&root);
        settings.outputs_dir = Some(blocker.join("outputs"));
        settings.inline_output_lines = 20;
        let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());

        let outcome = shell
            .run(
                call("for i in $(seq 1 100); do echo line $i; done", 30),
                &CancellationToken::new(),
            )
            .await
            .expect("a failed spill is not a failed call");

        assert!(outcome.status.success(), "the command still exits zero");
        assert_eq!(outcome.output_path, None);
        let warning = outcome
            .output_warning
            .as_deref()
            .expect("the storage failure is reported");
        assert!(
            warning.starts_with("full output could not be saved:"),
            "{warning}"
        );
        assert!(
            outcome.output.contains(&format!("; {warning}]")),
            "{}",
            outcome.output
        );
        assert!(outcome.output.contains("line 100"), "{}", outcome.output);
        std::fs::remove_dir_all(&outputs).ok();
    }

    #[tokio::test]
    async fn a_spill_past_its_cap_warns_names_the_file_and_drains_the_command() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let outputs = dir.path().join("outputs");
        let mut settings = ShellSettings::new(dir.path());
        settings.outputs_dir = Some(outputs.clone());
        settings.inline_output_lines = 2;
        settings.max_output_bytes = 100;
        let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());

        let outcome = shell
            .run(call("seq 1 100000", 30), &CancellationToken::new())
            .await
            .expect("the command runs");

        assert!(outcome.status.success(), "output flows past the cap");
        assert_eq!(outcome.output_lines, 100_000);
        assert!(outcome.output_bytes > 100);
        let path = outcome.output_path.expect("the output spilled");
        let saved = std::fs::metadata(&path).expect("the spill exists");
        assert_eq!(saved.len(), 100, "the saved output stops at the cap");
        let warning = outcome
            .output_warning
            .as_deref()
            .expect("the cap is reported");
        assert_eq!(warning, "full output save capped at 100 bytes");
        assert!(
            outcome
                .output
                .contains(&format!("; full output: {}; {warning}]", path.display())),
            "{}",
            outcome.output
        );
    }

    #[tokio::test]
    async fn a_redacted_spill_past_its_cap_stays_capped_redacted_and_clean() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let outputs = dir.path().join("outputs");
        let mut settings = ShellSettings::new(dir.path());
        settings.outputs_dir = Some(outputs.clone());
        settings.inline_output_lines = 1;
        settings.max_output_bytes = 120;
        let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
        let boundary = crate::plugins::RedactionBoundary::new(
            Some(Arc::new(servo_agent_sdk::redaction::PatternRedactor::new())),
            None,
        );
        let pass = boundary.pass();

        let outcome = shell
            .run_with_redaction(
                call(
                    "for i in $(seq 1 5000); do echo token: sk-abcdefghijklmnopqrstuvwxyz$i; done",
                    30,
                ),
                &CancellationToken::new(),
                None,
                pass.as_ref(),
            )
            .await
            .expect("the command runs");

        assert!(outcome.status.success());
        assert_eq!(outcome.output_lines, 5000);
        let path = outcome.output_path.expect("the output spilled");
        assert_eq!(
            std::fs::metadata(&path).expect("the spill exists").len(),
            120
        );
        let saved = std::fs::read_to_string(&path).expect("the spill reads");
        assert!(!saved.contains("sk-abcdefghijklmnopqrstuvwxyz"), "{saved}");
        assert!(saved.contains("[redacted]"), "{saved}");
        assert_eq!(
            outcome.output_warning.as_deref(),
            Some("full output save capped at 120 bytes")
        );
        let entries: Vec<_> = std::fs::read_dir(&outputs)
            .expect("the outputs directory reads")
            .map(|entry| entry.expect("an entry").file_name())
            .collect();
        assert_eq!(entries, [std::ffi::OsString::from("bash-1.txt")]);
    }

    #[tokio::test]
    async fn a_nonzero_exit_is_a_result() {
        let root = std::env::temp_dir();
        let outcome = shell(&root)
            .run(call("exit 3", 30), &CancellationToken::new())
            .await
            .expect("a nonzero exit is a result");
        assert_eq!(outcome.status.code, Some(3));
        assert_eq!(outcome.header().split(' ').next(), Some("exit=3"));
    }

    /// A result is the header and then the output: an empty result is the header
    /// alone, with no trailing newline to draw an empty line under it.
    #[test]
    fn a_result_is_the_header_and_the_output_under_it() {
        let bare = Outcome {
            denials: Vec::new(),
            status: ExitStatus {
                code: Some(0),
                signal: None,
            },
            stopped: None,
            duration: Duration::from_millis(1200),
            cwd: PathBuf::from("/work"),
            output: String::new(),
            truncation: None,
            output_path: None,
            output_warning: None,
            output_bytes: 0,
            output_lines: 0,
            binary: false,
        };
        assert_eq!(bare.result(), bare.header());
        assert_eq!(bare.header(), "exit=0 1.2s");

        let said_something = Outcome {
            denials: Vec::new(),
            output: "hello\n".to_owned(),
            ..bare
        };
        assert_eq!(
            said_something.result(),
            format!("{}\nhello\n", said_something.header()),
            "the output follows the header on its own line"
        );
    }

    /// Every failure a shell reports says what happened, and keeps the error it
    /// came from so a caller can follow it: a directory that is not one came from
    /// nothing, so it has no source.
    #[test]
    fn every_shell_failure_says_what_went_wrong_and_what_it_came_from() {
        use std::error::Error as _;

        let missing = ShellError::NoSuchDirectory(PathBuf::from("/nowhere"));
        assert_eq!(
            missing.to_string(),
            "`/nowhere` is not a directory, so the command did not run"
        );
        assert!(missing.source().is_none());

        let failed = ShellError::Executor(Error::Process("no executor started".to_owned()));
        assert!(
            failed.to_string().contains("no executor started"),
            "{failed}"
        );
        assert!(failed.source().is_some());

        let unrecorded = ShellError::NoProcessRecord {
            path: PathBuf::from("/run/1-0.guard"),
            error: Error::Process("the disk is full".to_owned()),
        };
        let message = unrecorded.to_string();
        assert!(message.contains("/run/1-0.guard"), "{message}");
        assert!(message.contains("the disk is full"), "{message}");
        assert!(
            message.contains("check before running it again"),
            "a command that ran and was stopped may have had effects: {message}"
        );
        assert!(unrecorded.source().is_some());
    }

    /// A shell describes itself by the executor it runs commands through and the
    /// settings it runs them with, which is what a log line needs.
    #[test]
    fn a_shell_describes_itself_by_its_executor_and_settings() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let described = format!("{:?}", shell(dir.path()));
        assert!(described.starts_with("Shell"), "{described}");
        assert!(described.contains("executor: \"none\""), "{described}");
        assert!(described.contains("settings: ShellSettings"), "{described}");
        assert_eq!(
            shell(dir.path()).settings().workspace_root,
            dir.path(),
            "a shell runs where it was told to"
        );
    }

    /// A shell with no output directory saves nothing and says so, rather than
    /// failing a call whose result it was never asked to keep.
    #[tokio::test]
    async fn a_shell_with_no_output_directory_saves_nothing() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        assert_eq!(
            shell(dir.path())
                .save(b"output")
                .await
                .expect("not saving is not a failure"),
            None
        );
    }

    /// A reconcile pass settles the records it finds, leaves what is not a record
    /// alone, and reports a record it could not settle instead of dropping the
    /// command it names.
    #[test]
    fn a_reconcile_pass_settles_records_and_reports_the_ones_it_cannot() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let run = dir.path().join("run");
        std::fs::create_dir(&run).expect("a run directory");
        std::fs::write(run.join("notes.txt"), "not a record").expect("a note");
        let broken = run.join("1-0.guard");
        std::fs::write(&broken, "not a record\n").expect("a malformed record");
        let foreign = run.join("2-0.guard");
        std::fs::write(&foreign, "sandbox\t999999999\t1700000000000\n").expect("a record");

        let mut settings = ShellSettings::new(dir.path());
        settings.guard_dir = Some(run.clone());
        let shell = Shell::with_env(Arc::new(LocalExecutor::new()), settings, Vec::new());
        let found = shell.reconcile();

        assert_eq!(
            found.reaped,
            vec![Reaped::Gone],
            "the record from another executor is settled as nothing left to stop"
        );
        assert!(
            run.join("notes.txt").exists(),
            "a file that is not a record is left alone"
        );
        assert!(!foreign.exists(), "a settled record is deleted");
        assert_eq!(found.failed.len(), 1, "{:?}", found.failed);
        assert!(
            found.failed[0].contains("could not be parsed"),
            "{:?}",
            found.failed
        );
        assert!(
            found.failed[0].starts_with(&broken.display().to_string()),
            "a failure names the record it could not settle: {:?}",
            found.failed
        );
    }

    #[tokio::test]
    async fn pausing_a_call_clock_holds_its_deadline_and_excludes_paused_time() {
        let clocks = Arc::new(CallClocks::default());
        let call_id = servo_agent_sdk::CallId::from("call_paused");
        let registration = clocks.register(&call_id);
        let clock = clocks.clock(&call_id).expect("registered");
        clock.arm(Duration::from_millis(80));

        let first = clock.pause().expect("armed clock pauses");
        let second = clock.pause().expect("second pause is ref-counted");
        assert!(!first.clock.state.lock().unwrap().expired);
        tokio::time::sleep(Duration::from_millis(80)).await;
        assert!(
            tokio::time::timeout(Duration::from_millis(20), clock.wait_expired())
                .await
                .is_err(),
            "a paused clock never fires"
        );
        assert!(
            clock.elapsed() < Duration::from_millis(50),
            "paused time is not active time: {:?}",
            clock.elapsed()
        );

        drop(first);
        assert!(
            tokio::time::timeout(Duration::from_millis(20), clock.wait_expired())
                .await
                .is_err(),
            "one remaining pause still holds the clock"
        );
        drop(second);
        tokio::time::timeout(Duration::from_secs(1), clock.wait_expired())
            .await
            .expect("the remaining budget expires after resume");
        assert!(
            clock.elapsed() < Duration::from_millis(300),
            "elapsed excludes the paused stretch: {:?}",
            clock.elapsed()
        );
        assert!(clock.pause().is_none(), "an expired clock does not pause");
        drop(registration);
        assert!(clocks.clock(&call_id).is_none(), "clock unregisters");
    }

    #[tokio::test]
    async fn active_time_still_expires_and_a_fresh_run_ignores_a_stale_pause() {
        let clock = Arc::new(CallClock::new());
        clock.arm(Duration::from_millis(20));
        tokio::time::timeout(Duration::from_secs(1), clock.wait_expired())
            .await
            .expect("active time reaches the budget");

        clock.arm(Duration::from_secs(30));
        let stale = clock.pause().expect("fresh clock pauses");
        clock.arm(Duration::from_millis(20));
        drop(stale);
        tokio::time::timeout(Duration::from_secs(1), clock.wait_expired())
            .await
            .expect("a pause from an old run cannot stop the fresh budget");
    }

    #[tokio::test]
    async fn a_paused_shell_is_not_killed_until_the_clock_resumes() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let shell = shell(dir.path());
        let clocks = Arc::new(CallClocks::default());
        let call_id = servo_agent_sdk::CallId::from("call_shell_pause");
        let registration = clocks.register(&call_id);
        let clock = clocks.clock(&call_id).expect("registered");
        let task_clock = Arc::clone(&clock);
        let cancel = CancellationToken::new();
        let task_cancel = cancel.clone();
        let mut running = tokio::spawn(async move {
            shell
                .run_with_clock(call("sleep 5", 1), &task_cancel, None, Some(&task_clock))
                .await
        });

        tokio::time::sleep(Duration::from_millis(100)).await;
        let pause = clock.pause().expect("the running command's clock is armed");
        let still_running = tokio::time::timeout(Duration::from_millis(1300), &mut running).await;
        assert!(
            still_running.is_err(),
            "the call outlives its nominal budget while paused on a question"
        );
        drop(pause);
        let outcome = tokio::time::timeout(Duration::from_secs(2), running)
            .await
            .expect("the resumed budget expires")
            .expect("the task joins")
            .expect("the command ran");
        assert_eq!(outcome.stopped, Some(Stop::Timeout));
        assert!(
            outcome.duration < Duration::from_millis(1600),
            "reported duration excludes the paused wait: {:?}",
            outcome.duration
        );
        drop(registration);
    }

    /// Output held for a live view with no view to show it to is dropped rather
    /// than kept until the call ends.
    #[test]
    fn output_held_with_nobody_to_show_it_to_is_dropped() {
        let mut live: Live<'_> = Live {
            tap: None,
            pending: b"half a line".to_vec(),
            at: Instant::now(),
        };
        live.flush(true);
        assert!(
            live.pending.is_empty(),
            "held bytes with no tap are not kept"
        );
    }
    #[tokio::test]
    async fn streaming_capture_matches_the_whole_buffer_view() {
        let texts = [
            "",
            "one\ntwo\n",
            "one\ntwo",
            "alpha\nbeta\ngamma\ndelta\nepsilon\n",
            &"x".repeat(80),
            &("abc\n".repeat(20)),
            &format!("{}\n{}", "é".repeat(30), "日本語".repeat(20)),
            &format!("{}x\n{}y\n", "a".repeat(40), "b".repeat(40)),
        ];
        for text in texts {
            for max_bytes in [1, 2, 5, 16, 40, 64, 400] {
                for max_lines in [1, 2, 3, 7, 20] {
                    let legacy = view(text.as_bytes(), max_bytes, max_lines);
                    let mut capture = Capture::new(max_bytes, max_lines, u64::MAX, None, None);
                    let mut at = 0;
                    let mut stride = 1;
                    while at < text.len() {
                        let mut end = (at + stride).min(text.len());
                        while end > at && !text.is_char_boundary(end) {
                            end -= 1;
                        }
                        if end == at {
                            end = (at + 4).min(text.len());
                            while !text.is_char_boundary(end) {
                                end += 1;
                            }
                        }
                        capture.push(&text.as_bytes()[at..end]).await;
                        at = end;
                        stride = stride * 2 + 1;
                    }
                    let finished = capture.finish().await;
                    assert_eq!(finished.path, None);
                    assert_eq!(finished.warning, None);
                    assert_eq!(
                        finished.view.text(None, None),
                        legacy.text(None, None),
                        "text {text:?} with {max_bytes} bytes / {max_lines} lines"
                    );
                    assert_eq!(finished.view.bytes, legacy.bytes);
                    assert_eq!(finished.view.lines, legacy.lines);
                    assert_eq!(finished.view.binary, legacy.binary);
                    assert_eq!(finished.view.truncation, legacy.truncation);
                }
            }
        }
    }
}
