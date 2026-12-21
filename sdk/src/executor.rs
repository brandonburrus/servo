//! What a sandbox implements: the spawn primitive every `bash` call goes through.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use async_trait::async_trait;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::{Capabilities, Denial, Grant, Result};

/// How a child's standard input is wired at spawn time.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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
        }
    }
}

/// A signal aimed at a whole process group.
///
/// Mapped rather than reusing `std`'s platform-specific types so a plugin does not
/// grow a `cfg` per platform just to kill a child.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
}

/// What happened to a process group a dead servo left behind.
///
/// Only an executor can answer this: it is the only part of the harness that
/// knows how its children are grouped, and whether a group it finds now is the one
/// it started rather than an unrelated process that inherited the number.
#[derive(Clone, Debug, PartialEq, Eq)]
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

/// What an executor says about itself, for `servo session inspect` and the prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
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
            },
            egress_broker: None,
            hosted_boundary_outside_containment: info.sandboxed,
            escalation_grants: 0,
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

    /// Signal the whole group, so a shell's children go too.
    fn signal_group(&self, sig: Signal) -> Result<()>;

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
mod tests {
    use super::*;

    #[test]
    fn a_new_spec_is_empty_and_has_no_writable_stdin() {
        let spec = SpawnSpec::new("bash", "/tmp");
        assert_eq!(spec.program, "bash");
        assert_eq!(spec.cwd, PathBuf::from("/tmp"));
        assert!(spec.args.is_empty());
        assert!(spec.env.is_empty());
        assert_eq!(spec.stdin, Stdin::Null);
        assert_eq!(Stdin::default(), Stdin::Null);
    }

    #[tokio::test]
    async fn an_executor_with_nothing_to_prepare_is_ready_at_once() {
        struct Plain;
        impl Executor for Plain {
            fn id(&self) -> &str {
                "plain"
            }
            fn info(&self) -> ExecutorInfo {
                ExecutorInfo::new(false, "plain")
            }
            fn spawn(&self, _: SpawnSpec) -> Result<Box<dyn ExecChild>> {
                Err(crate::Error::Process("nothing to spawn".to_owned()))
            }
        }

        Plain.prepare().await;
    }

    #[test]
    fn signals_are_named_the_way_a_transcript_names_them() {
        assert_eq!(Signal::Int.name(), "INT");
        assert_eq!(Signal::Term.name(), "TERM");
        assert_eq!(Signal::Kill.name(), "KILL");
    }

    #[test]
    fn success_is_only_a_zero_exit_code() {
        let exited = |code| ExitStatus {
            code: Some(code),
            signal: None,
        };
        assert!(exited(0).success());
        assert!(!exited(1).success());
        assert!(!exited(128 + 9).success());
        let killed = ExitStatus {
            code: None,
            signal: Some(9),
        };
        assert!(!killed.success());
        assert_eq!(killed.code_or_signal(), 128 + 9);
    }

    #[test]
    fn info_carries_the_one_line_summary() {
        let info = ExecutorInfo::new(false, "no sandbox");
        assert!(!info.sandboxed);
        assert_eq!(info.summary, "no sandbox");
    }

    #[test]
    fn both_traits_are_usable_as_trait_objects() {
        fn executor(_: &dyn Executor) {}
        fn child(_: Box<dyn ExecChild>) {}
        fn assert_send_sync<T: Send + Sync + ?Sized>() {}
        assert_send_sync::<dyn Executor>();
        let _: [fn(&dyn Executor); 1] = [executor];
        let _: [fn(Box<dyn ExecChild>); 1] = [child];
    }

    #[test]
    fn the_default_posture_reports_open_network_and_hosted_boundary_for_confined_executors() {
        struct Inert;
        impl Executor for Inert {
            fn id(&self) -> &str {
                "inert"
            }
            fn info(&self) -> ExecutorInfo {
                ExecutorInfo::new(true, "inert")
            }
            fn spawn(&self, _: SpawnSpec) -> Result<Box<dyn ExecChild>> {
                Err(crate::Error::Process("nothing to spawn".to_owned()))
            }
        }
        let posture = Inert.posture();
        assert_eq!(posture.executor, "inert");
        assert!(posture.sandboxed);
        assert_eq!(posture.summary, "inert");
        assert_eq!(posture.network.mode, crate::NetworkMode::Open);
        assert!(posture.network.allow.is_empty());
        assert!(posture.network.deny.is_empty());
        assert!(posture.egress_broker.is_none());
        assert!(posture.hosted_boundary_outside_containment);

        struct Unconfined;
        impl Executor for Unconfined {
            fn id(&self) -> &str {
                "unconfined"
            }
            fn info(&self) -> ExecutorInfo {
                ExecutorInfo::new(false, "no sandbox")
            }
            fn spawn(&self, _: SpawnSpec) -> Result<Box<dyn ExecChild>> {
                Err(crate::Error::Process("nothing to spawn".to_owned()))
            }
        }
        let posture = Unconfined.posture();
        assert!(!posture.sandboxed);
        assert!(!posture.hosted_boundary_outside_containment);
    }

    #[test]
    fn a_record_and_a_reap_are_inert_unless_an_executor_implements_them() {
        // The defaults are the whole story for a sandbox whose children die with
        // the harness: nothing recorded, nothing to reconcile, and a record left by
        // some other executor is left for that one.
        struct Inert;
        impl Executor for Inert {
            fn id(&self) -> &str {
                "inert"
            }
            fn info(&self) -> ExecutorInfo {
                ExecutorInfo::new(true, "inert")
            }
            fn spawn(&self, _: SpawnSpec) -> Result<Box<dyn ExecChild>> {
                Err(crate::Error::Process("nothing to spawn".to_owned()))
            }
        }
        let dir = std::env::temp_dir().join(format!("servo-guard-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let guard = dir.join("one.guard");
        std::fs::write(&guard, b"another executor\n").unwrap();

        assert_eq!(Inert.reap(&guard).unwrap(), Reaped::Gone);
        assert_eq!(std::fs::read(&guard).unwrap(), b"another executor\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
