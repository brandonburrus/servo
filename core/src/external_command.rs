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
use servo_agent_sdk::{
    Command, CommandIo, CommandSpec, Error, Executor, Invocation, Result, SpawnSpec, Stdin,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::shell::{DEFAULT_GRACE, DRAIN};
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
                "command `{}` cannot run: program `{}` is unavailable: {error}",
                self.spec.name,
                path.display()
            ))
        })?;
        if !metadata.is_file() {
            return Err(Error::Process(format!(
                "command `{}` cannot run: program `{}` is not a file",
                self.spec.name,
                path.display()
            )));
        }
        #[cfg(unix)]
        if nix::unistd::access(path, nix::unistd::AccessFlags::X_OK).is_err() {
            return Err(Error::Process(format!(
                "command `{}` cannot run: program `{}` is not executable",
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
            "command `{}` output could not be {verb}: {error}",
            self.spec.name
        ))
    }

    fn wait_error(&self, error: Error) -> Error {
        Error::Process(format!(
            "command `{}` could not be waited for: {error}",
            self.spec.name
        ))
    }

    fn guard_failure(&self, failure: GuardFailure) -> Error {
        match failure.kind {
            GuardFailureKind::Reserve(error) => Error::Process(format!(
                "command `{}` could not be recorded at `{}`: {error}",
                self.spec.name,
                failure.path.display()
            )),
            GuardFailureKind::Record(error) => Error::Process(format!(
                "command `{}` could not be recorded for `{}`: {error}",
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

    async fn invoke(&self, invocation: Invocation, mut io: CommandIo) -> Result<i32> {
        self.check_program()?;
        let program = self
            .program
            .to_str()
            .ok_or_else(|| {
                Error::Process(format!(
                    "command `{}` cannot run: program path `{}` is not UTF-8",
                    self.spec.name,
                    self.program.display()
                ))
            })?
            .to_owned();
        let env = self.filtered_env(&invocation.env);
        let stdin = if invocation.stdin.is_some() {
            Stdin::Piped
        } else {
            Stdin::Null
        };
        self.executor.prepare().await;
        let child = self
            .executor
            .spawn(SpawnSpec {
                program,
                args: invocation.argv,
                cwd: invocation.cwd,
                env,
                stdin,
                command_id: Some(self.spec.name.clone()),
                // A plugin's own command is confined as the session is and never
                // asks to be rerun.
                grant: None,
            })
            .map_err(|error| {
                Error::Process(format!(
                    "command `{}` could not start `{}`: {error}",
                    self.spec.name,
                    self.program.display()
                ))
            })?;

        // Record the process group before anything is read or written, matching
        // the shell manager's invariant: a killed servo has to be able to find
        // this group from the moment the spawn returns.
        let mut child = Supervisor::start(child, self.guard_dir.as_deref())
            .await
            .map_err(|failure| self.guard_failure(failure))?;

        let mut output = child.output();
        let mut stdin_task = None;
        if let Some(bytes) = invocation.stdin {
            let mut writer = child.stdin().ok_or_else(|| {
                Error::Process(format!(
                    "command `{}` could not be given stdin",
                    self.spec.name
                ))
            })?;
            stdin_task = Some(tokio::spawn(async move {
                // A program that exits without reading its stdin closes the
                // pipe under this write; that is its choice, not this task's
                // failure, so the broken pipe is ignored.
                let _ = writer.write_all(&bytes).await;
                let _ = writer.shutdown().await;
            }));
        }

        let stdout = io.stdout();
        let mut buf = [0u8; CHUNK];
        // The call is over when the program exits, not when the pipe closes: a
        // process it left in the background holds the pipe for as long as it runs.
        let mut open = true;
        let mut cancelled = false;
        let status = loop {
            tokio::select! {
                biased;
                _ = invocation.cancel.cancelled() => {
                    cancelled = true;
                    let stopping = child.stop(DEFAULT_GRACE);
                    tokio::pin!(stopping);
                    let status = loop {
                        tokio::select! {
                            biased;
                            status = stopping.as_mut() => break status,
                            read = output.read(&mut buf), if open => {
                                let read = read
                                    .map_err(|error| self.output_error("read", &error))?;
                                open = read > 0;
                                stdout
                                    .write_all(&buf[..read])
                                    .await
                                    .map_err(|error| self.output_error("written", &error))?;
                            }
                        }
                    }
                    .map_err(|error| self.wait_error(error))?;
                    break status;
                }
                status = child.wait() => break status.map_err(|error| self.wait_error(error))?,
                read = output.read(&mut buf), if open => {
                    let read = read.map_err(|error| self.output_error("read", &error))?;
                    open = read > 0;
                    stdout
                        .write_all(&buf[..read])
                        .await
                        .map_err(|error| self.output_error("written", &error))?;
                }
            }
        };
        // What the program wrote before exiting may still be in the pipe. It is
        // collected before it is written, so a slow reader cannot use up the
        // window and lose the tail.
        let mut rest = Vec::new();
        let window = tokio::time::sleep(DRAIN);
        tokio::pin!(window);
        while open && rest.len() < DRAIN_LIMIT {
            tokio::select! {
                biased;
                _ = &mut window => break,
                read = output.read(&mut buf) => {
                    let read = read.map_err(|error| self.output_error("read", &error))?;
                    open = read > 0;
                    rest.extend_from_slice(&buf[..read]);
                }
            }
        }
        stdout
            .write_all(&rest)
            .await
            .map_err(|error| self.output_error("written", &error))?;
        stdout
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

#[cfg(test)]
mod tests;
