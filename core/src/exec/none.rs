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
use std::path::Path;
use std::process::Stdio;

use futures::future::BoxFuture;
use nix::sys::signal::killpg;
use nix::unistd::Pid;
use servo_plugin_api::{
    Error, ExecChild, Executor, ExecutorInfo, ExitStatus, Reaped, Result, Signal, SpawnSpec, Stdin,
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
            started_ms: now_ms(),
            output: Some(receiver),
        }))
    }

    /// Stop a group a killed servo left running.
    ///
    /// The record is only a hint: between one servo dying and the next one reading
    /// the file, the number may belong to something else entirely. So two things
    /// are checked before anything is signalled. The number must still lead its own
    /// group, which a reused number that became a member of someone else's does
    /// not; and the group must have started when the record says it did, within a
    /// tolerance that pid reuse wraps the whole number space to reach. A mismatch is
    /// reported, not killed, and the record is kept so a later resume can look again.
    /// Past [`UNVERIFIED_MAX_AGE_MS`] it is dropped instead, rather than warned
    /// about on every resume for the rest of the session's life.
    ///
    /// The leader's program name is deliberately not part of that: `bash -c` replaces
    /// itself with the command when it can, so the leader of a `sleep 30` call is
    /// `sleep`, and a name check would refuse to stop every command worth stopping.
    fn reap(&self, guard: &Path) -> Result<Reaped> {
        let Ok(record) = std::fs::read_to_string(guard) else {
            let _ = std::fs::remove_file(guard);
            return Ok(Reaped::Gone);
        };
        let Some((owner, pid, started_ms)) = parse_guard(&record) else {
            let _ = std::fs::remove_file(guard);
            return Ok(Reaped::Gone);
        };
        // Another executor's record, from a session resumed with a different
        // `sandbox.mode`. It is not this executor's business, and not this
        // executor's format to interpret.
        if owner != self.id() {
            let _ = std::fs::remove_file(guard);
            return Ok(Reaped::Gone);
        }
        let Some(facts) = group_facts(pid) else {
            let _ = std::fs::remove_file(guard);
            return Ok(Reaped::Gone);
        };
        if facts.pgid != pid {
            // The number exists, but it no longer leads a group: the leader exited
            // and something else inherited the number.
            let _ = std::fs::remove_file(guard);
            return Ok(Reaped::Gone);
        }
        let expected = i64::try_from(started_ms).unwrap_or(i64::MAX);
        let drift = (facts.started_ms - expected).abs();
        if drift > START_TOLERANCE_MS {
            // Past the window, the number is not worth asking about again: the
            // person has been told once, and a record that outlives its session
            // would otherwise warn on every resume from now on.
            if now_ms().cast_signed() - expected > UNVERIFIED_MAX_AGE_MS {
                let _ = std::fs::remove_file(guard);
                return Ok(Reaped::Gone);
            }
            return Ok(Reaped::Unverified {
                pid,
                reason: format!("the group started {}s away from the record", drift / 1000),
            });
        }
        match killpg(Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL) {
            Ok(()) => {
                let _ = std::fs::remove_file(guard);
                Ok(Reaped::Stopped { pid })
            }
            // It exited between the check and the signal, which is the outcome
            // everyone wanted anyway.
            Err(nix::errno::Errno::ESRCH) => {
                let _ = std::fs::remove_file(guard);
                Ok(Reaped::Gone)
            }
            Err(error) => Err(Error::Process(format!(
                "could not stop the group a previous servo left running: {error}"
            ))),
        }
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
    /// When the spawn returned, so a later resume can tell this group from one that
    /// inherited its number.
    started_ms: u64,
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

    fn guard(&self, path: &Path) -> Result<()> {
        let Some(pgid) = self.pgid else {
            return Ok(());
        };
        let record = format!(
            "{}\t{}\t{}\n",
            DEFAULT_SANDBOX_MODE,
            pgid.as_raw(),
            self.started_ms
        );
        std::fs::write(path, record)
            .map_err(|error| Error::Process(format!("could not record the process group: {error}")))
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

/// How far a group's start time may be from the recorded one and still be the
/// same group.
///
/// The record is written after the spawn returns, so the group always starts a
/// little before it. Rounding in `ps -o etime` and a slow spawn widen that, but
/// not by seconds, and a reused process number is always much further away.
const START_TOLERANCE_MS: i64 = 5_000;

/// How long a record this executor cannot verify is kept, and retried.
///
/// A group whose start time is far from the record's is almost certainly a
/// reused process number, and the chance that it is still ours falls as the
/// record ages. The window is long enough to cover a kill and a resume on the
/// next working day, and short enough that a record does not become a warning
/// printed on every resume for the life of the session.
const UNVERIFIED_MAX_AGE_MS: i64 = 24 * 60 * 60 * 1_000;

/// What the record says: which executor wrote it, the group, and when it started.
fn parse_guard(record: &str) -> Option<(&str, u32, u64)> {
    let mut fields = record.trim_end().split('\t');
    let owner = fields.next()?;
    let pid = fields.next()?.parse().ok()?;
    let started_ms = fields.next()?.parse().ok()?;
    Some((owner, pid, started_ms))
}

/// What a live process says about itself.
struct Facts {
    pgid: u32,
    started_ms: i64,
}

/// Ask `ps` about `pid`, or `None` when nothing is running under that number.
///
/// `ps` rather than `/proc`, because this executor is Unix and not only Linux; the
/// only things wanted are a group id and a start time, and every Unix `ps` answers
/// both.
fn group_facts(pid: u32) -> Option<Facts> {
    let output = std::process::Command::new("ps")
        .env("LC_ALL", "C")
        .args(["-p", &pid.to_string(), "-o", "pgid=,etime="])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let line = String::from_utf8_lossy(&output.stdout);
    let line = line.trim();
    let mut fields = line.split_whitespace();
    let pgid = fields.next()?.parse().ok()?;
    let elapsed = elapsed_ms(fields.next()?)?;
    Some(Facts {
        pgid,
        started_ms: now_ms().cast_signed() - elapsed,
    })
}

/// Milliseconds since the Unix epoch.
fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since| u64::try_from(since.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or_default()
}

/// `ps -o etime` in milliseconds: `SS`, `MM:SS`, `HH:MM:SS`, or `DD-HH:MM:SS`.
fn elapsed_ms(etime: &str) -> Option<i64> {
    let (days, rest) = match etime.split_once('-') {
        Some((days, rest)) => (days.parse::<i64>().ok()?, rest),
        None => (0, etime),
    };
    let parts: Vec<i64> = rest
        .split(':')
        .map(|part| part.parse::<i64>().ok())
        .collect::<Option<Vec<_>>>()?;
    let seconds = match parts.as_slice() {
        [seconds] => *seconds,
        [minutes, seconds] => minutes * 60 + seconds,
        [hours, minutes, seconds] => hours * 3600 + minutes * 60 + seconds,
        _ => return None,
    };
    Some((days * 86_400 + seconds) * 1000)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The spec the shell manager builds for a `bash -c` call.
    /// Whether the process is still doing anything. `ps` keeps listing a killed
    /// child as a zombie until its parent reaps it, and the parent here is the test,
    /// which never waits, so a stopped group has to be recognized by its state.
    fn still_running(pid: u32) -> bool {
        let out = std::process::Command::new("ps")
            .env("LC_ALL", "C")
            .args(["-p", &pid.to_string(), "-o", "stat="])
            .output()
            .expect("ps runs");
        let stat = String::from_utf8_lossy(&out.stdout).trim().to_owned();
        !stat.is_empty() && !stat.starts_with('Z')
    }

    /// The signal lands asynchronously, so give it a moment before believing it.
    fn wait_until_stopped(pid: u32) {
        for _ in 0..100 {
            if !still_running(pid) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("the group is still running after two seconds");
    }

    fn bash(cwd: &Path, command: &str) -> SpawnSpec {
        let mut spec = SpawnSpec::new("bash", cwd);
        spec.args = vec!["-c".to_owned(), command.to_owned()];
        spec
    }

    #[test]
    fn elapsed_times_are_read_in_every_shape_ps_uses() {
        assert_eq!(elapsed_ms("05"), Some(5_000));
        assert_eq!(elapsed_ms("02:05"), Some(125_000));
        assert_eq!(elapsed_ms("01:02:05"), Some(3_725_000));
        assert_eq!(elapsed_ms("1-01:02:05"), Some(86_400_000 + 3_725_000));
        assert_eq!(elapsed_ms("soon"), None);
        assert_eq!(elapsed_ms("1:2:3:4"), None);
    }

    #[test]
    fn a_record_is_read_as_the_executor_that_wrote_it() {
        assert_eq!(
            parse_guard("none\t4711\t1700000000000\n"),
            Some(("none", 4711, 1_700_000_000_000))
        );
        assert_eq!(parse_guard("nonsense"), None);
        assert_eq!(parse_guard("none\tnot-a-pid\t0"), None);
    }

    #[tokio::test]
    async fn a_group_a_dead_servo_left_behind_is_stopped() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let guard = dir.path().join("1-0.guard");
        let running = LocalExecutor::new()
            .spawn(bash(dir.path(), "sleep 30"))
            .expect("the command starts");
        running.guard(&guard).expect("the group is recorded");
        let pid = parse_guard(&std::fs::read_to_string(&guard).expect("a record"))
            .expect("a record")
            .1;
        assert!(group_facts(pid).is_some(), "the command is running");

        // Dropping the handle is what a killed servo does: nothing is signalled,
        // so the command keeps going.
        drop(running);
        assert_eq!(
            LocalExecutor::new()
                .reap(&guard)
                .expect("the group is reaped"),
            Reaped::Stopped { pid }
        );
        wait_until_stopped(pid);
        assert!(!guard.exists(), "the record is deleted once it is used");
    }

    #[tokio::test]
    async fn a_record_for_a_command_that_finished_is_dropped() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let guard = dir.path().join("1-0.guard");
        let mut child = LocalExecutor::new()
            .spawn(bash(dir.path(), "exit 0"))
            .expect("the command starts");
        child.guard(&guard).expect("the group is recorded");
        let status = child.wait().await.expect("the command exits");
        assert!(status.success());

        assert_eq!(
            LocalExecutor::new().reap(&guard).expect("nothing to reap"),
            Reaped::Gone
        );
        assert!(!guard.exists(), "a record is never read twice");
    }

    #[tokio::test]
    async fn a_group_that_does_not_match_the_record_is_left_alone() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let guard = dir.path().join("1-0.guard");
        let child = LocalExecutor::new()
            .spawn(bash(dir.path(), "sleep 30"))
            .expect("the command starts");
        child.guard(&guard).expect("the group is recorded");
        let pid = parse_guard(&std::fs::read_to_string(&guard).expect("a record"))
            .expect("a record")
            .1;
        // A record that is hours away from what `ps` reports is the shape a reused
        // process number takes, and it must not be signalled.
        let earlier = now_ms() - 3_600_000;
        std::fs::write(&guard, format!("none\t{pid}\t{earlier}\n")).expect("a rewritten record");

        let reaped = LocalExecutor::new()
            .reap(&guard)
            .expect("the record is read");
        match reaped {
            Reaped::Unverified { pid: found, reason } => {
                assert_eq!(found, pid);
                assert!(reason.contains("started"), "{reason}");
            }
            other => panic!("a mismatched group is reported, not killed: {other:?}"),
        }
        assert!(group_facts(pid).is_some(), "the command is still running");
        assert!(guard.exists(), "the record is kept for a later attempt");

        nix::sys::signal::killpg(Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL)
            .expect("the test cleans up after itself");
    }

    #[tokio::test]
    async fn an_unverifiable_record_is_given_up_on_once_it_is_old() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let guard = dir.path().join("1-0.guard");
        let child = LocalExecutor::new()
            .spawn(bash(dir.path(), "sleep 30"))
            .expect("the command starts");
        child.guard(&guard).expect("the group is recorded");
        let pid = parse_guard(&std::fs::read_to_string(&guard).expect("a record"))
            .expect("a record")
            .1;
        // Old enough to be past the window, and far enough from the live start
        // time that the identity check cannot hold either.
        let stale = now_ms() - (UNVERIFIED_MAX_AGE_MS.cast_unsigned() + 60_000);
        std::fs::write(&guard, format!("none\t{pid}\t{stale}\n")).expect("a rewritten record");

        assert_eq!(
            LocalExecutor::new()
                .reap(&guard)
                .expect("the record is read"),
            Reaped::Gone,
            "a record past its window is not reported again"
        );
        assert!(!guard.exists(), "a dropped record is not retried");
        assert!(group_facts(pid).is_some(), "nothing was signalled");

        nix::sys::signal::killpg(Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL)
            .expect("the test cleans up after itself");
    }

    #[test]
    fn another_executors_record_is_not_this_executors_business() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let guard = dir.path().join("1-0.guard");
        std::fs::write(&guard, "sandbox\t4711\t1700000000000\n").expect("a record");

        assert_eq!(
            LocalExecutor::new()
                .reap(&guard)
                .expect("the record is read"),
            Reaped::Gone
        );
        assert!(!guard.exists());
    }
}
