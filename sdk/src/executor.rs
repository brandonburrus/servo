//! What a sandbox implements: the spawn primitive every `bash` call goes through.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::{Capabilities, Denial, FileAccess, Grant, Result};

/// How a child's standard input is wired at spawn time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub enum Stdin {
    /// Closed at spawn. The `bash` tool passes the command as an argument, so it
    /// never needs a writable stdin.
    #[default]
    Null,
    /// A pipe the caller may write to and must close.
    Piped,
}

/// One process to start, in the executor's own terms.
///
/// `env` replaces the environment rather than extending it: the harness decides
/// exactly what a command can see, and a sandbox has nothing to strip. Order is
/// preserved so a spawn is reproducible and a test can pin the environment.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct SpawnSpec {
    /// The program to run, resolved by the executor (a sandbox may rewrite it).
    pub program: String,
    /// Arguments, passed through unchanged.
    pub args: Vec<String>,
    /// Working directory for the child.
    pub cwd: PathBuf,
    /// The complete environment.
    pub env: Vec<(String, String)>,
    /// How to wire stdin.
    pub stdin: Stdin,
    /// The `bash` call this spawn belongs to, when it is a session command.
    pub command_id: Option<String>,
    /// What this one spawn is allowed beyond the executor's policy, once it has
    /// been approved. An executor that cannot honor it stays confined.
    pub grant: Option<Grant>,
    /// How the executor's file rules apply to this spawn. An executor that has
    /// none ignores it.
    pub files: FileAccess,
    /// A folder inside the state folder of the plugin that starts this, which this one
    /// spawn may write to. [`SessionCtx::spawn`](crate::SessionCtx::spawn) checks that it
    /// is, and no other spawn has one.
    pub own_state: Option<PathBuf>,
    /// Local ports this spawn may listen on, approved for one background job.
    /// Ordinary commands never have one.
    pub listen: Vec<u16>,
    /// A file that gets what the child writes to its standard error, in place of what was in
    /// it. Without one that comes with the output.
    pub stderr: Option<PathBuf>,
    /// Whether its standard error comes apart from its output, as
    /// [`ExecChild::errors`]. A file for it in `stderr` goes first.
    pub errors_apart: bool,
    /// Whether it gets no network, whatever the executor's policy allows. An executor that
    /// confines nothing ignores it.
    pub offline: bool,
    /// Whether it may change the project while a plugin
    /// [holds it](crate::SessionOps::hold_project). True for what a plugin starts for
    /// itself, and not for what it runs for the model.
    pub unheld: bool,
}

impl SpawnSpec {
    /// A spec for `program` run in `cwd`, with no arguments, no environment, and
    /// stdin closed.
    pub fn new(program: impl Into<String>, cwd: impl Into<PathBuf>) -> Self {
        Self {
            program: program.into(),
            args: Vec::new(),
            cwd: cwd.into(),
            env: Vec::new(),
            stdin: Stdin::Null,
            command_id: None,
            grant: None,
            files: FileAccess::default(),
            own_state: None,
            listen: Vec::new(),
            stderr: None,
            errors_apart: false,
            offline: false,
            unheld: false,
        }
    }

    with_fields!(
        with_args => args: Vec<String>,
        with_env => env: Vec<(String, String)>,
        with_stdin => stdin: Stdin,
        with_stderr => stderr: Option<PathBuf>,
        with_errors_apart => errors_apart: bool,
        with_command_id => command_id: Option<String>,
        with_grant => grant: Option<Grant>,
        with_files => files: FileAccess,
        with_own_state => own_state: Option<PathBuf>,
        with_listen => listen: Vec<u16>,
        with_offline => offline: bool,
        with_unheld => unheld: bool,
    );
}

/// A signal aimed at a whole process group.
///
/// Mapped rather than reusing `std`'s platform-specific types so a plugin does not
/// grow a `cfg` per platform just to kill a child.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Signal {
    /// Interrupt, as a terminal would on Ctrl-C.
    Int,
    /// Polite termination request.
    Term,
    /// Unconditional kill, for a child that ignores the first two.
    Kill,
}

impl Signal {
    /// The bare name, as it appears in a transcript or an error message.
    pub fn name(self) -> &'static str {
        match self {
            Self::Int => "INT",
            Self::Term => "TERM",
            Self::Kill => "KILL",
        }
    }
}

/// How a child finished.
///
/// A child killed by a signal has no exit code, and on Unix a shell reports that
/// as 128 plus the signal number; the transcript records the cause instead of
/// guessing at a number, so both fields are kept.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExitStatus {
    /// The exit code, when the child exited on its own.
    pub code: Option<i32>,
    /// The signal number that ended the child, when one did.
    pub signal: Option<i32>,
}

impl ExitStatus {
    /// The usual success test: exited on its own with code 0.
    pub fn success(&self) -> bool {
        self.code == Some(0)
    }

    /// The exit code, with a signal death folded in as 128 + signal so callers
    /// that only want one number still see a failure.
    pub fn code_or_signal(&self) -> i32 {
        match (self.code, self.signal) {
            (Some(code), _) => code,
            (None, Some(sig)) => 128 + sig,
            (None, None) => -1,
        }
    }

    /// How a process ended: its exit code, or the signal that stopped it.
    #[must_use]
    pub const fn new(code: Option<i32>, signal: Option<i32>) -> Self {
        Self { code, signal }
    }
}

/// What happened to a process group a dead servo left behind.
///
/// Only an executor can answer this: it is the only part of the harness that
/// knows how its children are grouped, and whether a group it finds now is the one
/// it started rather than an unrelated process that inherited the number.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Reaped {
    /// The recorded group was still running, and it was killed.
    Stopped {
        /// The process-group leader.
        pid: u32,
    },
    /// Nothing was running: the command finished, or its group is gone.
    Gone,
    /// The recorded group could not be confirmed stopped, so its process may still
    /// be running. Nothing was signalled, and the record is kept so a later
    /// attempt can decide again, unless the executor has a policy for when to give
    /// up on it.
    ///
    /// This is not a claim that a process is running: the process table may not
    /// have been readable, the recorded leader may have exited while the rest of
    /// its group stayed, or a signalled group may have survived or had an exit this
    /// executor could not confirm. `reason` names the check that failed.
    Unverified {
        /// The number the record names.
        pid: u32,
        /// Why the identity check did not hold.
        reason: String,
    },
}

/// A cloneable handle for signalling a running child's process group from
/// another task.
///
/// The shell manager owns `wait` on an [`ExecChild`], so a background job
/// service cannot keep that child mutably borrowed while it also has to stop
/// the job on request. An executor that can signal its children hands out this
/// handle with [`ExecChild::signal_handle`]; one that cannot leaves it `None`
/// and its jobs can still be observed and reaped.
pub trait ProcessSignal: Send + Sync {
    /// Signal the whole process group, as [`ExecChild::signal_group`] does.
    fn signal_group(&self, sig: Signal) -> Result<()>;
}

/// A listener an executor found on a port a job was allowed to use.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Listener {
    /// The port listened on.
    pub port: u16,
    /// The address as the system reports it, such as `127.0.0.1`, `[::1]`, or `*`.
    pub address: String,
    /// Whether the address is loopback only.
    pub loopback: bool,
    /// The process holding it, when the system reports one.
    pub pid: Option<u32>,
    /// The program holding it, when the system reports one.
    pub program: Option<String>,
}

impl Listener {
    /// A listener on `port` at `address`.
    #[must_use]
    pub fn new(
        port: u16,
        address: impl Into<String>,
        loopback: bool,
        pid: Option<u32>,
        program: Option<String>,
    ) -> Self {
        Self {
            port,
            address: address.into(),
            loopback,
            pid,
            program,
        }
    }
}

/// What an executor says about itself, for `servo session inspect` and the prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ExecutorInfo {
    /// Whether commands are confined. The model is told, because it changes what
    /// can succeed.
    pub sandboxed: bool,
    /// One line for a human, e.g. `no sandbox`.
    pub summary: String,
}

impl ExecutorInfo {
    /// Build the pair.
    pub fn new(sandboxed: bool, summary: impl Into<String>) -> Self {
        Self {
            sandboxed,
            summary: summary.into(),
        }
    }
}

/// The spawn primitive. One implementation per `sandbox.mode`.
///
/// An executor starts processes and signals their groups. It does not impose a
/// timeout, truncate output, or decide when a background command is done: the
/// shell manager owns those, so every sandbox behaves the same way to the model.
pub trait Executor: Send + Sync {
    /// The `sandbox.mode` value this executor implements, e.g. `none`.
    fn id(&self) -> &str;

    /// Whether this executor confines commands, and how.
    fn info(&self) -> ExecutorInfo;

    /// What this executor enforces, as reported by status surfaces.
    ///
    /// The default reports the least restrictive network policy, matching an
    /// executor that enforces none of the configured rules, and marks hosted
    /// commands as outside containment when the executor confines commands. A
    /// sandbox that restricts more fills in its writable and protected paths and
    /// the policy it enforces.
    fn posture(&self) -> crate::SandboxPosture {
        let info = self.info();
        crate::SandboxPosture {
            executor: self.id().to_owned(),
            available: true,
            sandboxed: info.sandboxed,
            summary: info.summary,
            workspace: None,
            writable_paths: Vec::new(),
            protected_paths: Vec::new(),
            network: crate::NetworkPolicy {
                mode: crate::NetworkMode::Open,
                allow: Vec::new(),
                deny: Vec::new(),
                listen: Vec::new(),
                connect: Vec::new(),
            },
            egress_broker: None,
            hosted_boundary_outside_containment: info.sandboxed,
            escalation_grants: 0,
            keeps_read_only: false,
        }
    }

    /// Start a child. The caller owns the returned handle and its lifetime.
    fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn ExecChild>>;

    /// Stop a group that a killed servo left running, using what
    /// [`ExecChild::guard`] recorded there.
    ///
    /// `guard` is read, not trusted: a process number can be reused between one
    /// servo dying and the next one starting, so an executor has to establish that
    /// the group is the one it started before it signals anything. Killing an
    /// innocent process is worse than leaving a stray one, so an executor that
    /// cannot tell reports [`Reaped::Unverified`] and sends nothing.
    ///
    /// The record is deleted once the executor has finished with it: when the
    /// group is [`Reaped::Gone`] or stopped, and when an [`Reaped::Unverified`]
    /// record is past its expiry. A record that is kept is one the executor could
    /// not settle, so keeping it is what gives a later resume another look.
    ///
    /// The default reports [`Reaped::Gone`], which is right for a sandbox whose
    /// children cannot outlive it: it has nothing to reconcile, and any record
    /// found in a session directory belongs to an executor this build does not have.
    fn reap(&self, guard: &Path) -> Result<Reaped> {
        let _ = guard;
        Ok(Reaped::Gone)
    }

    /// Whatever the executor must do before its first spawn that waits for
    /// something, done on the caller's runtime without blocking it.
    ///
    /// A caller on an async runtime awaits this before [`spawn`](Executor::spawn),
    /// which is synchronous and must not wait. The default has nothing to do.
    fn prepare(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        Box::pin(async {})
    }

    /// The narrowest grant that would get past all of `denials` while every
    /// protection stays in force, or `None` when no such grant exists.
    ///
    /// The default offers nothing, which matches an executor that denies
    /// nothing.
    fn grant_for(&self, denials: &[Denial]) -> Option<Capabilities> {
        let _ = denials;
        None
    }

    /// Every listener found on `ports`, for the monitor that ends a server
    /// others could reach. An executor that cannot observe listeners reports an
    /// error, so the monitor does not mistake not knowing for a clean port.
    fn listening(&self, _ports: &[u16]) -> Result<Vec<Listener>> {
        Err(crate::Error::Other(
            "this executor cannot observe local listeners".to_owned(),
        ))
    }
}

/// A running child, as seen by the shell manager.
///
/// `output` is merged stdout and stderr, because the transcript interleaves them
/// anyway and a merged pipe keeps the byte order the child wrote.
#[async_trait]
pub trait ExecChild: Send {
    /// A writable stdin, or `None` when the spec asked for `Stdin::Null`.
    fn stdin(&mut self) -> Option<Box<dyn AsyncWrite + Send + Unpin>>;

    /// The merged output stream, read to end of file.
    fn output(&mut self) -> Box<dyn AsyncRead + Send + Unpin>;

    /// Its standard error, when the spec asked for it apart. Given once.
    ///
    /// The default has none, so what the child says there is in its output.
    fn errors(&mut self) -> Option<Box<dyn AsyncRead + Send + Unpin>> {
        None
    }

    /// Signal the whole group, so a shell's children go too.
    fn signal_group(&self, sig: Signal) -> Result<()>;

    /// The number of the process that was started, which everything the command
    /// runs descends from.
    ///
    /// The host tells by it whether a Servo command was invoked by the call it
    /// claims. `None` where there is no such process, and then nothing is told.
    fn process_id(&self) -> Option<u32> {
        None
    }

    /// A cloneable handle for signalling this child's group after ownership of
    /// [`wait`](ExecChild::wait) moves to another task.
    ///
    /// The default returns `None`, which matches an executor whose children
    /// cannot outlive the call. A process executor returns a handle that sends
    /// the same signal as [`signal_group`](ExecChild::signal_group).
    fn signal_handle(&self) -> Option<Arc<dyn ProcessSignal>> {
        None
    }

    /// Write `path` so a later servo can stop this command's group.
    ///
    /// Called once, right after the spawn, because that is the only moment at
    /// which a crash cannot yet have orphaned the command. The shell manager
    /// asks for it before it reads a byte of output, and when a guard directory
    /// is configured a failure here ends the call: a command that cannot be
    /// recorded is one a later resume could not stop. The shell manager
    /// deletes the record when the call ends, so a record that survives a servo
    /// means the command outlived it.
    ///
    /// The format is the executor's own; only [`Executor::reap`] reads it. It
    /// should carry the executor's id for diagnostics. A process executor shares
    /// the same group and record semantics across sandbox modes, so its `reap`
    /// acts on a record another mode wrote instead of dropping a command that
    /// may still be running.
    ///
    /// The default writes nothing, which matches the default [`Executor::reap`]:
    /// nothing to record, because nothing can outlive the harness.
    fn guard(&self, path: &Path) -> Result<()> {
        let _ = path;
        Ok(())
    }

    /// Wait for the child to exit.
    async fn wait(&mut self) -> Result<ExitStatus>;

    /// What the sandbox refused this child. Asked once, after a failed
    /// [`wait`](ExecChild::wait).
    ///
    /// The default reports nothing, which matches an unconfined child.
    async fn denials(&mut self) -> Vec<Denial> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests;
