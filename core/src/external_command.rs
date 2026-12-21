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
mod tests {
    use std::io;
    use std::os::unix::fs::PermissionsExt as _;
    use std::path::Path;
    use std::pin::Pin;
    use std::sync::Mutex;
    use std::task::{Context, Poll};

    use servo_agent_sdk::{ExecChild, Signal};

    use super::*;
    use crate::exec::LocalExecutor;

    #[derive(Clone, Default)]
    struct Capture(Arc<Mutex<Vec<u8>>>);

    impl Capture {
        fn text(&self) -> String {
            String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
        }
    }

    impl tokio::io::AsyncWrite for Capture {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            bytes: &[u8],
        ) -> Poll<io::Result<usize>> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Poll::Ready(Ok(bytes.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    fn spec(allow: &[&str]) -> CommandSpec {
        CommandSpec::new("probe", "probe", "probe help").with_env_allowlist(allow.iter().copied())
    }

    fn invocation(argv: &[&str], env: &[(&str, &str)], stdin: Option<&str>) -> Invocation {
        let mut invocation = Invocation::new(
            argv.iter().map(|arg| (*arg).to_owned()).collect(),
            std::env::current_dir().unwrap(),
        );
        for (key, value) in env {
            invocation
                .env
                .insert((*key).to_owned(), (*value).to_owned());
        }
        invocation.stdin = stdin.map(|text| text.as_bytes().to_vec());
        invocation
    }

    fn script(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("probe.sh");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[tokio::test]
    async fn external_command_passes_argv_stdin_and_filtered_env() {
        let dir = tempfile::tempdir().unwrap();
        let program = script(
            dir.path(),
            r#"printf '%s\n' "$@"; cat; printf 'allow=%s secret=%s servo=%s\n' "$ALLOWED" "$SECRET" "$SERVO_TOKEN""#,
        );
        let command = ExternalCommand::new(
            spec(&["ALLOWED"]),
            program,
            Arc::new(LocalExecutor::new()),
            Some(dir.path().join("guards")),
        );
        std::fs::create_dir(dir.path().join("guards")).unwrap();
        let out = Capture::default();
        let err = Capture::default();
        let io = CommandIo::new(out.clone(), err.clone());
        let code = command
            .invoke(
                invocation(
                    &["one", "two"],
                    &[("ALLOWED", "yes"), ("SECRET", "no"), ("SERVO_TOKEN", "tok")],
                    Some("hello\n"),
                ),
                io,
            )
            .await
            .unwrap();
        assert_eq!(code, 0);
        let text = out.text();
        assert!(text.contains("one\ntwo\nhello\n"), "{text}");
        assert!(text.contains("allow=yes secret= servo=tok"), "{text}");
        assert!(!text.contains("secret=no"));
        assert!(err.text().is_empty());
    }

    #[tokio::test]
    async fn external_command_returns_exit_code_and_removes_guard() {
        let dir = tempfile::tempdir().unwrap();
        let guards = dir.path().join("guards");
        std::fs::create_dir(&guards).unwrap();
        let program = script(dir.path(), "printf out; printf err >&2; exit 7");
        let command = ExternalCommand::new(
            spec(&[]),
            program,
            Arc::new(LocalExecutor::new()),
            Some(guards.clone()),
        );
        let out = Capture::default();
        let io = CommandIo::new(out.clone(), Capture::default());
        let code = command
            .invoke(invocation(&[], &[], None), io)
            .await
            .unwrap();
        assert_eq!(code, 7);
        assert_eq!(std::fs::read_dir(&guards).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn external_command_fails_for_missing_or_non_executable_program() {
        let dir = tempfile::tempdir().unwrap();
        let missing = ExternalCommand::new(
            spec(&[]),
            dir.path().join("absent"),
            Arc::new(LocalExecutor::new()),
            None,
        );
        let io = CommandIo::new(Capture::default(), Capture::default());
        assert!(
            missing
                .invoke(invocation(&[], &[], None), io)
                .await
                .is_err()
        );
        let plain = dir.path().join("plain");
        std::fs::write(&plain, "not executable").unwrap();
        std::fs::set_permissions(&plain, std::fs::Permissions::from_mode(0o600)).unwrap();
        let command = ExternalCommand::new(spec(&[]), plain, Arc::new(LocalExecutor::new()), None);
        let io = CommandIo::new(Capture::default(), Capture::default());
        assert!(
            command
                .invoke(invocation(&[], &[], None), io)
                .await
                .is_err()
        );
    }

    /// Run `body`, whose first line of output is the pid of a process it left
    /// holding the output pipe, and stop that process afterwards.
    async fn run_leaving_a_holder(body: &str) -> (i32, String) {
        let dir = tempfile::tempdir().unwrap();
        let program = script(dir.path(), body);
        let command =
            ExternalCommand::new(spec(&[]), program, Arc::new(LocalExecutor::new()), None);
        let out = Capture::default();
        let io = CommandIo::new(out.clone(), Capture::default());
        let code = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            command.invoke(invocation(&[], &[], None), io),
        )
        .await;
        let text = out.text();
        let (holder, rest) = text.split_once('\n').unwrap_or((&text, ""));
        let _ = std::process::Command::new("kill").arg(holder).status();
        let code = code
            .expect("the call ends when the program exits, not when the pipe closes")
            .unwrap();
        (code, rest.to_owned())
    }

    #[tokio::test]
    async fn external_command_ends_when_the_program_exits_leaving_a_background_process() {
        let (code, out) = run_leaving_a_holder("sleep 30 & echo $!; echo done").await;
        assert_eq!(code, 0);
        assert_eq!(out, "done\n");
    }

    #[tokio::test]
    async fn external_command_reports_a_failure_past_a_background_process() {
        let (code, out) = run_leaving_a_holder("sleep 30 & echo $!; echo broke; exit 7").await;
        assert_eq!(code, 7);
        assert_eq!(out, "broke\n");
    }

    #[tokio::test]
    async fn external_command_keeps_all_output_written_before_it_exited() {
        let (code, out) = run_leaving_a_holder(
            "sleep 30 & echo $!; i=0; while [ $i -lt 250 ]; do printf '%0400d' 0; i=$((i+1)); done",
        )
        .await;
        assert_eq!(code, 0);
        assert_eq!(out.len(), 100_000);
    }

    #[tokio::test]
    async fn external_command_stops_listening_to_a_background_process_that_keeps_writing() {
        // The writer waits for `go`, so its first tick cannot come before the pid
        // the helper reads from the first line.
        let (code, out) = run_leaving_a_holder(
            "go=\"$(dirname \"$0\")/go\"\n\
             (while [ ! -e \"$go\" ]; do sleep 0.01; done; while :; do echo tick; sleep 0.02; done) &\n\
             echo $!; : > \"$go\"; exit 0",
        )
        .await;
        assert_eq!(code, 0);
        assert!(out.lines().all(|line| line == "tick"), "{out}");
    }

    #[tokio::test]
    async fn external_command_waits_for_a_program_that_closed_its_output() {
        let dir = tempfile::tempdir().unwrap();
        let program = script(dir.path(), "echo bye; exec >&- 2>&-; sleep 0.2; exit 3");
        let command =
            ExternalCommand::new(spec(&[]), program, Arc::new(LocalExecutor::new()), None);
        let out = Capture::default();
        let io = CommandIo::new(out.clone(), Capture::default());
        let code = command
            .invoke(invocation(&[], &[], None), io)
            .await
            .unwrap();
        assert_eq!(code, 3);
        assert_eq!(out.text(), "bye\n");
    }

    /// What the pipe of an exited program does after giving up what it held.
    #[derive(Clone, Copy)]
    enum After {
        /// A background process keeps it open and says nothing.
        Held,
        Fails,
        /// A background process writes to it as fast as it is read.
        Floods,
    }

    /// An executor whose program has already exited, with `tail` still in the
    /// pipe.
    struct Exited {
        tail: Vec<u8>,
        after: After,
    }

    struct ExitedChild {
        tail: Vec<u8>,
        after: After,
    }

    struct Held {
        fails: bool,
    }

    impl tokio::io::AsyncRead for Held {
        fn poll_read(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _buf: &mut tokio::io::ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            if self.fails {
                Poll::Ready(Err(io::Error::other("pipe broke")))
            } else {
                Poll::Pending
            }
        }
    }

    impl Executor for Exited {
        fn id(&self) -> &str {
            "exited"
        }

        fn info(&self) -> servo_agent_sdk::ExecutorInfo {
            servo_agent_sdk::ExecutorInfo::new(false, "already exited")
        }

        fn spawn(&self, _: SpawnSpec) -> Result<Box<dyn ExecChild>> {
            Ok(Box::new(ExitedChild {
                tail: self.tail.clone(),
                after: self.after,
            }))
        }
    }

    #[async_trait]
    impl ExecChild for ExitedChild {
        fn stdin(&mut self) -> Option<Box<dyn tokio::io::AsyncWrite + Send + Unpin>> {
            None
        }

        fn output(&mut self) -> Box<dyn tokio::io::AsyncRead + Send + Unpin> {
            let tail = io::Cursor::new(self.tail.clone());
            match self.after {
                After::Held => Box::new(tail.chain(Held { fails: false })),
                After::Fails => Box::new(tail.chain(Held { fails: true })),
                // Finite, so an unbounded drain fails the test instead of the
                // machine running it.
                After::Floods => Box::new(tail.chain(tokio::io::repeat(b'x').take(FLOOD))),
            }
        }

        fn signal_group(&self, _: Signal) -> Result<()> {
            Ok(())
        }

        async fn wait(&mut self) -> Result<servo_agent_sdk::ExitStatus> {
            Ok(servo_agent_sdk::ExitStatus {
                code: Some(0),
                signal: None,
            })
        }
    }

    const FLOOD: u64 = 64 * 1024 * 1024;

    async fn run_exited(tail: &[u8], after: After) -> (Result<i32>, String) {
        let dir = tempfile::tempdir().unwrap();
        let command = ExternalCommand::new(
            spec(&[]),
            executable_program(dir.path()),
            Arc::new(Exited {
                tail: tail.to_vec(),
                after,
            }),
            None,
        );
        let out = Capture::default();
        let io = CommandIo::new(out.clone(), Capture::default());
        let result = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            command.invoke(invocation(&[], &[], None), io),
        )
        .await
        .expect("the drain is bounded");
        (result, out.text())
    }

    #[tokio::test]
    async fn external_command_drains_what_is_left_after_the_program_exited() {
        let (result, out) = run_exited(b"tail", After::Held).await;
        assert_eq!(result.unwrap(), 0);
        assert_eq!(out, "tail");
    }

    #[tokio::test]
    async fn external_command_reports_a_read_failure_while_draining() {
        let (result, _) = run_exited(b"tail", After::Fails).await;
        let error = result.expect_err("the pipe failed");
        assert!(error.to_string().contains("could not be read"), "{error}");
    }

    #[tokio::test]
    async fn external_command_bounds_what_it_drains_and_keeps_the_program_tail() {
        // As much as a pipe can hold, which is the most an exited program can
        // still have in it.
        let tail = vec![b't'; 1024 * 1024];
        let (result, out) = run_exited(&tail, After::Floods).await;
        assert_eq!(result.unwrap(), 0);
        assert!(out.as_bytes().starts_with(&tail));
        assert!(
            out.len() <= tail.len() + CHUNK,
            "drained {} bytes",
            out.len()
        );
    }

    #[tokio::test]
    async fn external_command_streams_output_larger_than_one_chunk() {
        let dir = tempfile::tempdir().unwrap();
        let program = script(
            dir.path(),
            "i=0; while [ $i -lt 250 ]; do printf '%0400d' 0; i=$((i+1)); done",
        );
        let command =
            ExternalCommand::new(spec(&[]), program, Arc::new(LocalExecutor::new()), None);
        let out = Capture::default();
        let io = CommandIo::new(out.clone(), Capture::default());
        assert_eq!(
            command
                .invoke(invocation(&[], &[], None), io)
                .await
                .unwrap(),
            0
        );
        assert_eq!(out.text().len(), 100_000);
        assert!(out.text().chars().all(|c| c == '0'));
    }

    #[tokio::test]
    async fn cancelling_an_external_command_kills_it_and_removes_the_guard() {
        let dir = tempfile::tempdir().unwrap();
        let guards = dir.path().join("guards");
        std::fs::create_dir(&guards).unwrap();
        let program = script(dir.path(), "sleep 30");
        let command = Arc::new(ExternalCommand::new(
            spec(&[]),
            program,
            Arc::new(LocalExecutor::new()),
            Some(guards.clone()),
        ));
        let out = Capture::default();
        let io = CommandIo::new(out.clone(), Capture::default());
        let running =
            tokio::spawn(async move { command.invoke(invocation(&[], &[], None), io).await });
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            if std::fs::read_dir(&guards).unwrap().count() == 1 {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the guard record was never written"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        running.abort();
        let _ = running.await;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            if std::fs::read_dir(&guards).unwrap().count() == 0 {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the guard record survived cancellation"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    }

    #[tokio::test]
    async fn cancelling_an_external_command_token_stops_it_cooperatively() {
        let dir = tempfile::tempdir().unwrap();
        let guards = dir.path().join("guards");
        std::fs::create_dir(&guards).unwrap();
        let program = script(
            dir.path(),
            "trap 'printf bye; exit 0' INT; printf hi; while :; do sleep 0.05; done",
        );
        let command = ExternalCommand::new(
            spec(&[]),
            program,
            Arc::new(LocalExecutor::new()),
            Some(guards.clone()),
        );
        let out = Capture::default();
        let io = CommandIo::new(out.clone(), Capture::default());
        let cancel = tokio_util::sync::CancellationToken::new();
        let mut request = invocation(&[], &[], None);
        request.cancel = cancel.clone();
        let running = tokio::spawn(async move { command.invoke(request, io).await });
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        while std::fs::read_dir(&guards).unwrap().count() != 1 || !out.text().contains("hi") {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the child never started writing"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        cancel.cancel();
        let code = tokio::time::timeout(std::time::Duration::from_secs(5), running)
            .await
            .expect("cancellation is bounded")
            .unwrap()
            .expect("a cancelled command completes");
        assert_eq!(code, 1);
        assert_eq!(out.text(), "hibye");
        assert_eq!(std::fs::read_dir(&guards).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn cancelling_an_external_command_that_ignores_sigint_kills_it_after_grace() {
        let dir = tempfile::tempdir().unwrap();
        let guards = dir.path().join("guards");
        std::fs::create_dir(&guards).unwrap();
        let program = script(dir.path(), "trap '' INT; printf hi; sleep 30");
        let command = ExternalCommand::new(
            spec(&[]),
            program,
            Arc::new(LocalExecutor::new()),
            Some(guards.clone()),
        );
        let out = Capture::default();
        let io = CommandIo::new(out.clone(), Capture::default());
        let cancel = tokio_util::sync::CancellationToken::new();
        let mut request = invocation(&[], &[], None);
        request.cancel = cancel.clone();
        let running = tokio::spawn(async move { command.invoke(request, io).await });
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(3);
        while std::fs::read_dir(&guards).unwrap().count() != 1 || !out.text().contains("hi") {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the child never started writing"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let cancelled_at = std::time::Instant::now();
        cancel.cancel();
        let code = tokio::time::timeout(std::time::Duration::from_secs(5), running)
            .await
            .expect("the kill is bounded")
            .unwrap()
            .expect("a cancelled command completes");
        assert_eq!(code, 1);
        assert!(cancelled_at.elapsed() >= crate::external_command::DEFAULT_GRACE);
        assert_eq!(out.text(), "hi");
        assert_eq!(std::fs::read_dir(&guards).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn external_command_reports_a_guard_that_cannot_be_reserved() {
        let dir = tempfile::tempdir().unwrap();
        let program = script(dir.path(), "exit 0");
        let command = ExternalCommand::new(
            spec(&[]),
            program,
            Arc::new(LocalExecutor::new()),
            Some(dir.path().join("missing-guards")),
        );
        let io = CommandIo::new(Capture::default(), Capture::default());
        let error = command
            .invoke(invocation(&[], &[], None), io)
            .await
            .expect_err("the guard path cannot be opened");
        assert!(
            error.to_string().contains("could not be recorded"),
            "{error}"
        );
    }

    struct FailingOutput;

    impl tokio::io::AsyncWrite for FailingOutput {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            _bytes: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Ready(Err(io::Error::other("reader is gone")))
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn external_command_reports_an_output_write_failure() {
        let dir = tempfile::tempdir().unwrap();
        let program = script(dir.path(), "printf output");
        let command =
            ExternalCommand::new(spec(&[]), program, Arc::new(LocalExecutor::new()), None);
        let io = CommandIo::new(FailingOutput, Capture::default());
        let error = command
            .invoke(invocation(&[], &[], None), io)
            .await
            .expect_err("the output sink failed");
        assert!(
            error.to_string().contains("could not be written"),
            "{error}"
        );
    }

    #[tokio::test]
    async fn external_command_rejects_a_directory_program() {
        let dir = tempfile::tempdir().unwrap();
        let command = ExternalCommand::new(
            spec(&[]),
            dir.path().to_path_buf(),
            Arc::new(LocalExecutor::new()),
            None,
        );
        let io = CommandIo::new(Capture::default(), Capture::default());
        let error = command
            .invoke(invocation(&[], &[], None), io)
            .await
            .expect_err("a directory is not a program");
        assert!(error.to_string().contains("is not a file"), "{error}");
    }

    #[tokio::test]
    async fn external_command_debug_and_spec_describe_it() {
        let dir = tempfile::tempdir().unwrap();
        let program = executable_program(dir.path());
        let command =
            ExternalCommand::new(spec(&[]), program, Arc::new(LocalExecutor::new()), None);
        assert_eq!(command.spec().name, "probe");
        let printed = format!("{command:?}");
        assert!(printed.contains("ExternalCommand"), "{printed}");
        assert!(printed.contains("probe"), "{printed}");
    }

    fn executable_program(dir: &Path) -> PathBuf {
        let path = dir.join("program.sh");
        std::fs::write(&path, "#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[tokio::test]
    async fn external_command_reports_a_spawn_failure_with_the_command_name() {
        let dir = tempfile::tempdir().unwrap();
        let program = executable_program(dir.path());
        let command =
            ExternalCommand::new(spec(&[]), program, Arc::new(LocalExecutor::new()), None);
        let mut call = invocation(&[], &[], None);
        call.cwd = dir.path().join("missing-cwd");
        let error = command
            .invoke(call, CommandIo::new(Capture::default(), Capture::default()))
            .await
            .expect_err("the working directory does not exist");
        assert!(error.to_string().contains("could not start"), "{error}");
    }

    struct FlushFailing;

    impl tokio::io::AsyncWrite for FlushFailing {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            bytes: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Ready(Ok(bytes.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Err(io::Error::other("flush failed")))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn external_command_reports_an_output_flush_failure() {
        let dir = tempfile::tempdir().unwrap();
        let program = executable_program(dir.path());
        let command =
            ExternalCommand::new(spec(&[]), program, Arc::new(LocalExecutor::new()), None);
        let error = command
            .invoke(
                invocation(&[], &[], None),
                CommandIo::new(FlushFailing, Capture::default()),
            )
            .await
            .expect_err("the flush failed");
        assert!(
            error.to_string().contains("could not be flushed"),
            "{error}"
        );
    }
}
