//! The `none` executor: an ordinary child process, confined by nothing.
//!
//! This is what `sandbox.mode = "none"` selects, and it is the default. It is not a
//! stub: the command still gets its own process group, so stopping it reaches
//! everything it started; a cleared environment, so the model sees the variables
//! the shell manager chose and no others; and a working directory that has to
//! exist before anything is spawned.
//!
//! Unix only, because process groups and signals are what make cancellation work.

use std::os::unix::process::ExitStatusExt;
use std::process::Stdio;

use futures::future::BoxFuture;
use nix::sys::signal::killpg;
use nix::unistd::Pid;
use servo_plugin_api::{
    Error, ExecChild, Executor, ExecutorInfo, ExitStatus, Result, Signal, SpawnSpec, Stdin,
};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::process::{Child, Command};

use crate::config::DEFAULT_SANDBOX_MODE;

/// Starts each command as a plain child process in its own process group.
#[derive(Clone, Copy, Debug, Default)]
pub struct LocalExecutor;

impl LocalExecutor {
    /// A new executor. It holds no state; every command is independent.
    pub fn new() -> Self {
        Self
    }
}

impl Executor for LocalExecutor {
    fn id(&self) -> &str {
        DEFAULT_SANDBOX_MODE
    }

    fn info(&self) -> ExecutorInfo {
        ExecutorInfo::new(
            false,
            "no sandbox: commands run with your files and your network",
        )
    }

    fn spawn(&self, spec: SpawnSpec) -> Result<Box<dyn ExecChild>> {
        // One pipe carries both streams, in the order a terminal would show them.
        // The write end is blocking, because it belongs to the child; the read end
        // stays non-blocking so the runtime can wait on it and drop it cleanly even
        // when a backgrounded grandchild still holds the other end.
        let (sender, receiver) = tokio::net::unix::pipe::pipe()
            .map_err(|error| Error::Process(format!("could not create a pipe: {error}")))?;
        let stdout = sender.into_blocking_fd().map_err(|error| {
            Error::Process(format!("could not make the pipe blocking: {error}"))
        })?;
        let stderr = stdout.try_clone().map_err(|error| {
            Error::Process(format!("could not duplicate the output pipe: {error}"))
        })?;

        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .current_dir(&spec.cwd)
            .env_clear()
            .envs(spec.env.iter().map(|(name, value)| (name, value)))
            .stdout(Stdio::from(std::fs::File::from(stdout)))
            .stderr(Stdio::from(std::fs::File::from(stderr)))
            // One group for the command and everything it starts, so a signal sent
            // to the group reaches all of it and a signal from the terminal reaches
            // none of it.
            .process_group(0);
        match spec.stdin {
            Stdin::Null => command.stdin(Stdio::null()),
            Stdin::Piped => command.stdin(Stdio::piped()),
        };

        let child = command.spawn().map_err(|error| {
            Error::Process(format!("could not start `{}`: {error}", spec.program))
        })?;
        let pgid = child.id().map(|pid| Pid::from_raw(pid as i32));
        Ok(Box::new(LocalChild {
            child,
            pgid,
            output: Some(receiver),
        }))
    }
}

/// One running command.
///
/// Dropping it does not stop the command: the shell manager always waits, and
/// stopping is a deliberate signal.
#[derive(Debug)]
struct LocalChild {
    child: Child,
    pgid: Option<Pid>,
    output: Option<tokio::net::unix::pipe::Receiver>,
}

impl ExecChild for LocalChild {
    fn stdin(&mut self) -> Option<Box<dyn AsyncWrite + Send + Unpin>> {
        self.child
            .stdin
            .take()
            .map(|stdin| Box::new(stdin) as Box<dyn AsyncWrite + Send + Unpin>)
    }

    fn output(&mut self) -> Box<dyn AsyncRead + Send + Unpin> {
        Box::new(self.output.take().expect("output is taken once"))
    }

    fn signal_group(&self, signal: Signal) -> Result<()> {
        let Some(pgid) = self.pgid else {
            return Err(Error::Process(
                "the command has no process group to signal".to_owned(),
            ));
        };
        killpg(pgid, nix_signal(signal))
            .map_err(|error| Error::Process(format!("could not send {}: {error}", signal.name())))
    }

    fn wait(&mut self) -> BoxFuture<'_, Result<ExitStatus>> {
        Box::pin(async move {
            let status = self.child.wait().await.map_err(|error| {
                Error::Process(format!("could not wait for the command: {error}"))
            })?;
            Ok(ExitStatus {
                code: status.code(),
                signal: status.signal(),
            })
        })
    }
}

/// The `nix` name for a signal the harness can send.
fn nix_signal(signal: Signal) -> nix::sys::signal::Signal {
    use nix::sys::signal::Signal as Nix;
    match signal {
        Signal::Int => Nix::SIGINT,
        Signal::Term => Nix::SIGTERM,
        Signal::Kill => Nix::SIGKILL,
    }
}
