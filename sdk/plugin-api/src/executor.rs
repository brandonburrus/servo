//! What a sandbox implements: the spawn primitive every `bash` call goes through.

use std::path::PathBuf;

use futures::future::BoxFuture;
use tokio::io::{AsyncRead, AsyncWrite};

use crate::Result;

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

/// What an executor says about itself, for `servo inspect` and the prompt.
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

    /// Start a child. The caller owns the returned handle and its lifetime.
    fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn ExecChild>>;
}

/// A running child, as seen by the shell manager.
///
/// `output` is merged stdout and stderr, because the transcript interleaves them
/// anyway and a merged pipe keeps the byte order the child wrote.
pub trait ExecChild: Send {
    /// A writable stdin, or `None` when the spec asked for `Stdin::Null`.
    fn stdin(&mut self) -> Option<Box<dyn AsyncWrite + Send + Unpin>>;

    /// The merged output stream, read to end of file.
    fn output(&mut self) -> Box<dyn AsyncRead + Send + Unpin>;

    /// Signal the whole group, so a shell's children go too.
    fn signal_group(&self, sig: Signal) -> Result<()>;

    /// Wait for the child to exit.
    fn wait(&mut self) -> BoxFuture<'_, Result<ExitStatus>>;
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
}
