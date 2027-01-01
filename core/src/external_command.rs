//! An external executable registered by a plugin as a hosted command.
//!
//! The executable runs directly through the session's selected executor, with no
//! shell between the caller and the program: exact argv, the caller's cwd, the
//! filtered environment the dispatcher granted, the caller's stdin, and the
//! executor's process grouping and guard record. Output is the merged stream the
//! executor returns, streamed out as it arrives.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    Command, CommandIo, CommandSpec, Error, Executor, ExitStatus, Invocation, Result, SpawnSpec,
    Stdin,
};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::shell::{Closing, DEFAULT_GRACE};
use crate::supervisor::{GuardFailure, GuardFailureKind, Supervisor};

const CHUNK: usize = 8 * 1024;

/// How much is collected after a program exits.
///
/// An exited program's unread output is at most what its pipe holds, and it is
/// ahead of anything written since, so this keeps all of it while a background
/// process that is still writing cannot grow the session's memory. The ceiling:
/// 1 MiB is the largest pipe an unprivileged Linux process can ask for, so a
/// privileged program or a buffering executor could hold more.
const DRAIN_LIMIT: usize = 1024 * 1024;

/// Whether a command is granted the environment variable `name`.
pub(crate) fn granted(spec: &CommandSpec, name: &str) -> bool {
    name.starts_with("SERVO_") || spec.env_allowlist.iter().any(|allowed| allowed == name)
}

/// A plugin-contributed executable hosted on the session command path.
pub struct ExternalCommand {
    spec: CommandSpec,
    program: PathBuf,
    executor: Arc<dyn Executor>,
    guard_dir: Option<PathBuf>,
}

impl std::fmt::Debug for ExternalCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ExternalCommand")
            .field("name", &self.spec.name)
            .field("program", &self.program)
            .field("executor", &self.executor.id())
            .finish_non_exhaustive()
    }
}

impl ExternalCommand {
    /// Host `program` as `spec` through `executor`.
    ///
    /// The program was checked for existence and executability when the plugin
    /// set was validated and is checked again before each invocation, so a
    /// binary removed after startup fails as a clear command error rather than a
    /// bare spawn failure.
    #[must_use]
    pub fn new(
        spec: CommandSpec,
        program: impl Into<PathBuf>,
        executor: Arc<dyn Executor>,
        guard_dir: Option<PathBuf>,
    ) -> Self {
        Self {
            spec,
            program: program.into(),
            executor,
            guard_dir,
        }
    }

    fn check_program(&self) -> Result<()> {
        let path = &self.program;
        let metadata = std::fs::metadata(path).map_err(|error| {
            Error::Process(format!(
                "command {} cannot run: program {} is unavailable: {error}",
                self.spec.name,
                path.display()
            ))
        })?;
        if !metadata.is_file() {
            return Err(Error::Process(format!(
                "command {} cannot run: program {} is not a file",
                self.spec.name,
                path.display()
            )));
        }
        #[cfg(unix)]
        if nix::unistd::access(path, nix::unistd::AccessFlags::X_OK).is_err() {
            return Err(Error::Process(format!(
                "command {} cannot run: program {} is not executable",
                self.spec.name,
                path.display()
            )));
        }
        Ok(())
    }

    fn filtered_env(&self, env: &BTreeMap<String, String>) -> Vec<(String, String)> {
        env.iter()
            .filter(|(key, _)| granted(&self.spec, key))
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect()
    }

    fn output_error(&self, verb: &str, error: &std::io::Error) -> Error {
        Error::Process(format!(
            "command {} output could not be {verb}: {error}",
            self.spec.name
        ))
    }

    fn wait_error(&self, error: Error) -> Error {
        Error::Process(format!(
            "command {} could not be waited for: {error}",
            self.spec.name
        ))
    }

    fn guard_failure(&self, failure: GuardFailure) -> Error {
        match failure.kind {
            GuardFailureKind::Reserve(error) => Error::Process(format!(
                "command {} could not be recorded at {}: {error}",
                self.spec.name,
                failure.path.display()
            )),
            GuardFailureKind::Record(error) => Error::Process(format!(
                "command {} could not be recorded for {}: {error}",
                self.spec.name,
                self.program.display()
            )),
        }
    }
}

#[async_trait]
impl Command for ExternalCommand {
    fn spec(&self) -> CommandSpec {
        self.spec.clone()
    }

    // It runs through the session's executor, so the sandbox holds it to that.
    fn honors_read_only(&self) -> bool {
        true
    }

    /// The sandbox holds the program to the session's own network.
    fn has_network(&self) -> bool {
        false
    }

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        let mut child = self
            .start(
                invocation.argv,
                invocation.cwd,
                &invocation.env,
                invocation.stdin.is_some(),
            )
            .await?;
        let mut output = child.output();
        let mut stdin_task = None;
        if let Some(bytes) = invocation.stdin {
            stdin_task = Some(self.feed_stdin(&mut child, bytes)?);
        }

        let mut relay = Relay {
            output: &mut output,
            stdout: io.stdout(),
            open: true,
            buf: [0u8; CHUNK],
        };
        let (status, cancelled) = self
            .follow(&mut child, &mut relay, &invocation.cancel)
            .await?;
        // What the program wrote before exiting may still be in the pipe. It is
        // collected before it is written, so a slow reader cannot use up the
        // window and lose the tail.
        let rest = self.drain(&mut relay).await?;
        relay
            .stdout
            .write_all(&rest)
            .await
            .map_err(|error| self.output_error("written", &error))?;
        relay
            .stdout
            .flush()
            .await
            .map_err(|error| self.output_error("flushed", &error))?;
        if let Some(task) = stdin_task {
            task.abort();
            let _ = task.await;
        }
        child.disarm();
        if cancelled {
            return Ok(1);
        }
        Ok(status.code_or_signal())
    }
}

/// A running program's merged output on its way to the caller.
struct Relay<'a> {
    output: &'a mut Box<dyn AsyncRead + Send + Unpin>,
    stdout: &'a mut (dyn AsyncWrite + Send + Unpin),
    /// False once the output has reached its end.
    open: bool,
    buf: [u8; CHUNK],
}

impl ExternalCommand {
    /// Check the program, spawn it, and record its process group.
    async fn start(
        &self,
        args: Vec<String>,
        cwd: PathBuf,
        env: &BTreeMap<String, String>,
        piped_stdin: bool,
    ) -> Result<Supervisor> {
        self.check_program()?;
        let program = self
            .program
            .to_str()
            .ok_or_else(|| {
                Error::Process(format!(
                    "command {} cannot run: program path {} is not UTF-8",
                    self.spec.name,
                    self.program.display()
                ))
            })?
            .to_owned();
        let env = self.filtered_env(env);
        let stdin = if piped_stdin {
            Stdin::Piped
        } else {
            Stdin::Null
        };
        self.executor.prepare().await;
        let child = self
            .executor
            .spawn(
                SpawnSpec::new(program, cwd)
                    .with_args(args)
                    .with_env(env)
                    .with_stdin(stdin)
                    .with_command_id(Some(self.spec.name.clone())),
            )
            .map_err(|error| {
                Error::Process(format!(
                    "command {} could not start {}: {error}",
                    self.spec.name,
                    self.program.display()
                ))
            })?;

        // Record the process group before anything is read or written, matching
        // the shell manager's invariant: a killed servo has to be able to find
        // this group from the moment the spawn returns.
        Supervisor::start(child, self.guard_dir.as_deref())
            .await
            .map_err(|failure| self.guard_failure(failure))
    }

    /// Write the caller's stdin from its own task, so output is read meanwhile.
    fn feed_stdin(&self, child: &mut Supervisor, bytes: Vec<u8>) -> Result<JoinHandle<()>> {
        let mut writer = child.stdin().ok_or_else(|| {
            Error::Process(format!(
                "command {} could not be given stdin",
                self.spec.name
            ))
        })?;
        Ok(tokio::spawn(async move {
            // A program that exits without reading its stdin closes the
            // pipe under this write; that is its choice, not this task's
            // failure, so the broken pipe is ignored.
            let _ = writer.write_all(&bytes).await;
            let _ = writer.shutdown().await;
        }))
    }

    /// Copy output to the caller until the program exits or the call is
    /// cancelled. Answers the exit status and whether it was cancelled.
    ///
    /// The call is over when the program exits, not when the pipe closes: a
    /// process it left in the background holds the pipe for as long as it runs.
    async fn follow(
        &self,
        child: &mut Supervisor,
        relay: &mut Relay<'_>,
        cancel: &CancellationToken,
    ) -> Result<(ExitStatus, bool)> {
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => {
                    return Ok((self.stop(child, relay).await?, true));
                }
                status = child.wait() => {
                    return Ok((status.map_err(|error| self.wait_error(error))?, false));
                }
                read = relay.output.read(&mut relay.buf), if relay.open => {
                    self.forward(read, relay).await?;
                }
            }
        }
    }

    /// Stop the program, still copying what it writes while it winds down.
    async fn stop(&self, child: &mut Supervisor, relay: &mut Relay<'_>) -> Result<ExitStatus> {
        let stopping = child.stop(DEFAULT_GRACE);
        tokio::pin!(stopping);
        loop {
            tokio::select! {
                biased;
                status = stopping.as_mut() => break status,
                read = relay.output.read(&mut relay.buf), if relay.open => {
                    self.forward(read, relay).await?;
                }
            }
        }
        .map_err(|error| self.wait_error(error))
    }

    /// Write one read of the output to the caller.
    async fn forward(&self, read: std::io::Result<usize>, relay: &mut Relay<'_>) -> Result<()> {
        let read = read.map_err(|error| self.output_error("read", &error))?;
        relay.open = read > 0;
        relay
            .stdout
            .write_all(&relay.buf[..read])
            .await
            .map_err(|error| self.output_error("written", &error))
    }

    /// Collect what an exited program left unread, up to [`DRAIN_LIMIT`].
    async fn drain(&self, relay: &mut Relay<'_>) -> Result<Vec<u8>> {
        let mut rest = Vec::new();
        let mut closing = Closing::new();
        let window = tokio::time::sleep_until(closing.end());
        tokio::pin!(window);
        while relay.open && rest.len() < DRAIN_LIMIT {
            tokio::select! {
                biased;
                read = relay.output.read(&mut relay.buf) => {
                    let read = read.map_err(|error| self.output_error("read", &error))?;
                    relay.open = read > 0;
                    rest.extend_from_slice(&relay.buf[..read]);
                    if !closing.read() {
                        break;
                    }
                    window.as_mut().reset(closing.end());
                }
                _ = &mut window => break,
            }
        }
        Ok(rest)
    }
}

#[cfg(test)]
mod tests;
