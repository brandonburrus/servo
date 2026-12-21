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
use std::sync::Arc;

use crate::{
    Error, ExecChild, Executor, ExecutorInfo, ExitStatus, ProcessSignal, Reaped, Result, Signal,
    SpawnSpec, Stdin,
};
use async_trait::async_trait;
use nix::sys::signal::killpg;
use nix::unistd::Pid;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::process::{Child, Command};

/// Starts each command as a managed child process in its own process group.
///
/// An executor built from this carries an id and an info line; a plugin that
/// restricts what a command may reach wraps [`SpawnSpec`] before calling
/// [`Executor::spawn`] and reuses the process-group guard and reap machinery.
#[derive(Clone, Debug)]
pub struct ProcessExecutor {
    id: &'static str,
    info: ExecutorInfo,
}

impl ProcessExecutor {
    /// A process-group executor with the given identity and posture description.
    #[must_use]
    pub fn new(id: &'static str, info: ExecutorInfo) -> Self {
        Self { id, info }
    }
}

impl Executor for ProcessExecutor {
    fn id(&self) -> &str {
        self.id
    }

    fn info(&self) -> ExecutorInfo {
        self.info.clone()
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
        Ok(Box::new(ProcessChild {
            child,
            owner: self.id,
            pgid,
            started_ms: now_ms(),
            output: Some(receiver),
        }))
    }

    /// Stop a group a killed servo left running.
    ///
    /// The record is only a hint: between one servo dying and the next one reading
    /// the file, the number may belong to something else entirely. So three things
    /// are checked before anything is signalled, and each of them fails toward
    /// "do not signal":
    ///
    /// - Membership, not the leader's liveness, decides whether the group exists. A
    ///   leader can exit while the children it started keep the group alive, so the
    ///   process table is asked for live members of group `pid`. No live member
    ///   means the group is gone; live members without the recorded leader mean the
    ///   group cannot be identified, because the leader is the only process whose
    ///   start time the record can be compared against.
    /// - The leader's start time must fall inside [`within_window`]'s asymmetric
    ///   window. That is the only identity a portable `ps` can establish: macOS has
    ///   no `/proc`, and a program name cannot be used because `bash -c` replaces
    ///   itself with the command, so the leader of a `sleep 30` call is `sleep`.
    ///   Whenever identity is not established, the decision is to leave the group
    ///   alone.
    /// - The group must then actually exit after `SIGKILL`. `killpg` returning only
    ///   says the signal was sent, so membership is polled for about two seconds;
    ///   [`Reaped::Stopped`] is reported, and the record deleted, only once no live
    ///   member remains.
    ///
    /// An unverifiable record is reported, not killed, and kept so a later resume
    /// can look again. A group `killpg` refused to signal is unverifiable in the
    /// same sense: the error says nothing about whether the group is still running,
    /// so that record is reported and kept like any other one with no verdict. Past
    /// [`UNVERIFIED_MAX_AGE_MS`] an unverifiable record is dropped instead, rather
    /// than warned about on every resume for the rest of the session's life. Even
    /// then the verdict is [`Reaped::Unverified`] with the number the record named,
    /// because a dropped record is not evidence that the group ended.
    ///
    /// A read failure is not evidence of absence either. A record that is missing
    /// ([`std::io::ErrorKind::NotFound`]) names nothing this executor can act on,
    /// so it is [`Reaped::Gone`]. A record that does not parse cannot be shown to
    /// name a finished group either: nothing in it identifies a group to signal or
    /// to look up, so it is dropped and the failure is returned, which turns into a
    /// `warning:` line for the person resuming rather than a silent [`Reaped::Gone`].
    /// Any other read error, a permission failure or an I/O fault, leaves the record
    /// meaningful: it still names a group that may be running. That record is kept
    /// and the error is returned for the same reason.
    fn reap(&self, guard: &Path) -> Result<Reaped> {
        let record = match std::fs::read_to_string(guard) {
            Ok(record) => record,
            // Already gone between the listing and this read: nothing to own, and
            // nothing a deletion would add.
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Ok(Reaped::Gone);
            }
            // The record exists but cannot be interpreted. Deleting it would erase
            // the only trace of a command that may still be running, so it is kept
            // for a later resume and the failure is reported.
            Err(error) => {
                return Err(Error::Process(format!(
                    "could not read the process record: {error}"
                )));
            }
        };
        let Some((owner, pid, started_ms)) = parse_guard(&record) else {
            // Nothing in the record identifies a group, so it can be neither
            // signalled nor shown to be gone. It is dropped -- a malformed record
            // never becomes readable -- and the failure is reported as one
            // `warning:` line for the person, with no verdict for the model.
            let _ = std::fs::remove_file(guard);
            return Err(Error::Process(
                "the process record could not be parsed and was dropped, so any group \
                 it named may still be running"
                    .to_owned(),
            ));
        };
        // A record another `ProcessExecutor` wrote -- a session resumed under a
        // different `sandbox.mode` -- is the same format and the same process
        // group, so it is still reaped here rather than dropped with its command
        // possibly running. `owner` is kept in the record for diagnostics.
        let _ = owner;
        let expected = i64::try_from(started_ms).unwrap_or(i64::MAX);
        let Some(members) = group_members() else {
            // `ps` could not run or could not be parsed. That is not proof the
            // group is gone, so the record is kept for the next resume.
            return Ok(unverified(
                guard,
                pid,
                expected,
                "`ps` could not list the process table".to_owned(),
            ));
        };
        let live: Vec<&Process> = members
            .iter()
            .filter(|process| process.pgid == pid && process.is_alive())
            .collect();
        if live.is_empty() {
            // No live member: the group is gone, whether the leader exited cleanly
            // or is only a zombie waiting to be reaped.
            let _ = std::fs::remove_file(guard);
            return Ok(Reaped::Gone);
        }
        let Some(leader) = live.iter().find(|process| process.pid == pid) else {
            return Ok(unverified(
                guard,
                pid,
                expected,
                "the recorded leader had exited, so the group could not be identified".to_owned(),
            ));
        };
        if !within_window(leader.started_ms, expected) {
            let drift = (leader.started_ms - expected).abs();
            return Ok(unverified(
                guard,
                pid,
                expected,
                format!("the group started {}s away from the record", drift / 1000),
            ));
        }
        match killpg(Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL) {
            Ok(()) => match wait_for_exit(pid) {
                Some(true) => {
                    let _ = std::fs::remove_file(guard);
                    Ok(Reaped::Stopped { pid })
                }
                Some(false) => Ok(unverified(
                    guard,
                    pid,
                    expected,
                    "the group did not exit after it was signalled".to_owned(),
                )),
                None => Ok(unverified(
                    guard,
                    pid,
                    expected,
                    "`ps` could not confirm the group had exited".to_owned(),
                )),
            },
            // It exited between the check and the signal, which is the outcome
            // everyone wanted anyway.
            Err(nix::errno::Errno::ESRCH) => {
                let _ = std::fs::remove_file(guard);
                Ok(Reaped::Gone)
            }
            // A group this process could not signal may still be running, so no
            // verdict claims it stopped. Reporting it as unverifiable is what makes
            // the expiry in `unverified` apply: otherwise a record that can never
            // be signalled, such as one written by a session running as another
            // user, warns on every resume for the rest of the session's life.
            Err(error) => Ok(unverified(
                guard,
                pid,
                expected,
                format!("the group could not be signalled: {error}"),
            )),
        }
    }
}

/// One running command.
///
/// Dropping it does not stop the command: the shell manager always waits, and
/// stopping is a deliberate signal.
#[derive(Debug)]
struct ProcessChild {
    child: Child,
    owner: &'static str,
    pgid: Option<Pid>,
    /// When the spawn returned, so a later resume can tell this group from one that
    /// inherited its number.
    started_ms: u64,
    output: Option<tokio::net::unix::pipe::Receiver>,
}

#[async_trait]
impl ExecChild for ProcessChild {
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
        signal_pgid(self.pgid, signal)
    }

    fn signal_handle(&self) -> Option<Arc<dyn ProcessSignal>> {
        self.pgid
            .map(|pgid| Arc::new(ProcessSignalHandle { pgid }) as Arc<dyn ProcessSignal>)
    }

    fn guard(&self, path: &Path) -> Result<()> {
        let Some(pgid) = self.pgid else {
            return Ok(());
        };
        let record = format!("{}\t{}\t{}\n", self.owner, pgid.as_raw(), self.started_ms);
        // Only the cause: the command is already running, and the shell that owns
        // the call is the one that stops it and tells the model what happened.
        write_private(path, record.as_bytes()).map_err(|error| {
            Error::Process(format!("the process group could not be recorded: {error}"))
        })
    }

    async fn wait(&mut self) -> Result<ExitStatus> {
        let status =
            self.child.wait().await.map_err(|error| {
                Error::Process(format!("could not wait for the command: {error}"))
            })?;
        Ok(ExitStatus {
            code: status.code(),
            signal: status.signal(),
        })
    }
}

/// A process-group handle that outlives the borrow of its [`ProcessChild`].
struct ProcessSignalHandle {
    pgid: Pid,
}

impl ProcessSignal for ProcessSignalHandle {
    fn signal_group(&self, signal: Signal) -> Result<()> {
        signal_pgid(Some(self.pgid), signal)
    }
}

/// Signal the group, or say there was none to signal.
fn signal_pgid(pgid: Option<Pid>, signal: Signal) -> Result<()> {
    let Some(pgid) = pgid else {
        return Err(Error::Process(
            "the command has no process group to signal".to_owned(),
        ));
    };
    killpg(pgid, nix_signal(signal))
        .map_err(|error| Error::Process(format!("could not send {}: {error}", signal.name())))
}

/// Write the record owner-only, the same promise the store makes for session files.
///
/// The record names a process group this session will signal on the next resume, so
/// another user being able to rewrite it would be an ability to aim that signal.
/// `mode` covers a new file; the explicit permissions also cover a stale record that
/// already sits at the path because a previous servo had this process number.
fn write_private(path: &Path, record: &[u8]) -> std::io::Result<()> {
    use std::io::Write as _;
    use std::os::unix::fs::{OpenOptionsExt as _, PermissionsExt as _};
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    file.write_all(record)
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

/// How far before the record a group's start time may be and still be the same
/// group.
///
/// The record is written after the spawn returns, so the group always starts a
/// little before it. A slow spawn and the coarseness of `ps -o etime` widen that,
/// but not by seconds.
const START_TOLERANCE_MS: i64 = 5_000;

/// How far after the record a group's start time may be.
///
/// A process that reused the number necessarily started after the record was
/// written, so lateness is the direction that identifies a reuse. The only reason
/// to allow any at all is that `ps -o etime` rounds down to whole seconds, which
/// can make a genuine start look up to one second later than it was.
const START_LATE_TOLERANCE_MS: i64 = 1_000;

/// How long a record this executor cannot verify is kept, and retried.
///
/// A group whose start time is far from the record's is almost certainly a
/// reused process number, and the chance that it is still ours falls as the
/// record ages. The window is long enough to cover a kill and a resume on the
/// next working day, and short enough that a record does not become a warning
/// printed on every resume for the life of the session.
const UNVERIFIED_MAX_AGE_MS: i64 = 24 * 60 * 60 * 1_000;

/// How long one `ps` call may run before it is killed and its output abandoned.
///
/// A process-table read answers in tens of milliseconds, so a second is generous.
/// Without a bound a stalled `ps` would hold `reap` open, and the resume with it,
/// forever; a timed-out call is treated exactly like one that could not run, so no
/// caller has to learn a new outcome.
const PS_CAPTURE_BUDGET: std::time::Duration = std::time::Duration::from_secs(1);

/// Whether an observed start time is close enough to the record to be the same
/// group.
///
/// The window is asymmetric on purpose. The record is written just after the spawn
/// returns, so a genuine leader started slightly *before* it; a process that reused
/// the number started *after* it. `ps -o etime` rounds down to whole seconds, which
/// can shift a genuine start up to a second later, so lateness gets that second and
/// earliness gets the wider [`START_TOLERANCE_MS`]. A reused number inside that
/// narrow late window is vanishingly unlikely, and a symmetric window would accept
/// a new group leader that took the number seconds after the record was written.
fn within_window(observed_ms: i64, recorded_ms: i64) -> bool {
    observed_ms >= recorded_ms - START_TOLERANCE_MS
        && observed_ms <= recorded_ms + START_LATE_TOLERANCE_MS
}

/// Report a record this executor cannot act on, keeping it for a later attempt.
///
/// Past [`UNVERIFIED_MAX_AGE_MS`] the record is dropped instead of kept, so it does
/// not warn on every resume for the rest of the session's life. The verdict still
/// names the number the record held, because a dropped record says nothing about
/// whether that group ended: the reason states that it was discarded unverified.
fn unverified(guard: &Path, pid: u32, recorded_ms: i64, reason: String) -> Reaped {
    if now_ms().cast_signed() - recorded_ms > UNVERIFIED_MAX_AGE_MS {
        let _ = std::fs::remove_file(guard);
        return Reaped::Unverified {
            pid,
            reason: format!(
                "{reason}; the record could not be verified within a day of being \
                 written, so it was dropped and the group may still be running"
            ),
        };
    }
    Reaped::Unverified { pid, reason }
}

/// What the record says: which executor wrote it, the group, and when it started.
fn parse_guard(record: &str) -> Option<(&str, u32, u64)> {
    let mut fields = record.trim_end().split('\t');
    let owner = fields.next()?;
    let pid = fields.next()?.parse().ok()?;
    let started_ms = fields.next()?.parse().ok()?;
    Some((owner, pid, started_ms))
}

/// One process in the table `ps -A` lists.
struct Process {
    pid: u32,
    pgid: u32,
    /// The state `ps -o stat` prints. A leading `Z` means the process has exited and
    /// its parent has not reaped it, which is not something worth signalling.
    stat: String,
    started_ms: i64,
}

impl Process {
    fn is_alive(&self) -> bool {
        !self.stat.starts_with('Z')
    }
}

/// Every process on the machine, or `None` when `ps` cannot run, does not finish
/// before [`PS_CAPTURE_BUDGET`], or its output cannot be parsed.
///
/// `ps -A -o pid=,pgid=,stat=,etime=` is the portable spelling: macOS and Linux both
/// answer it, and both report a process group for every process. `etime` is included
/// so the leader's start time comes from the same snapshot as the membership it is
/// compared with, rather than from a second `ps` that could see a different table.
///
/// The clock is read before `ps` is spawned. `etime` is sampled while `ps` runs, so
/// subtracting it from a reading taken after `ps` exits would add the rest of that
/// latency to every derived start time. That bias points at the one-second late
/// tolerance in [`within_window`], which is the narrow side; read first, the same
/// error falls toward the five-second early tolerance instead.
fn group_members() -> Option<Vec<Process>> {
    group_members_before(std::time::Instant::now() + PS_CAPTURE_BUDGET)
}

/// The same listing, abandoned if `ps` has not finished by `deadline`.
///
/// A caller that waits on repeated listings passes one deadline of its own, so a
/// stalled `ps` cannot spend a fresh budget on every poll.
fn group_members_before(deadline: std::time::Instant) -> Option<Vec<Process>> {
    let now = now_ms().cast_signed();
    let mut command = std::process::Command::new("ps");
    command
        .env("LC_ALL", "C")
        .args(["-A", "-o", "pid=,pgid=,stat=,etime="]);
    let stdout = capture(command, deadline)?;
    parse_members(&String::from_utf8_lossy(&stdout), now)
}

/// Run a command and return its standard output, or `None` when it fails or has not
/// finished by `deadline`.
///
/// The read runs on its own thread because `ps -A` prints more than a pipe buffer
/// holds on a large machine, and a child blocked writing to a full pipe never exits,
/// so polling it from the thread that also reads would deadlock. A command that
/// outlives the deadline is killed and waited for, so nothing is left running or
/// unreaped. Both paths take the output from a channel rather than joining the
/// reader, because a descendant that inherited the write end keeps the pipe open
/// after the child is gone: waiting on a `join` there would hang the resume, which is
/// the whole thing the deadline exists to prevent, and a reader that never sees the
/// end of the pipe is left to it instead.
fn capture(mut command: std::process::Command, deadline: std::time::Instant) -> Option<Vec<u8>> {
    let mut child = command.stdout(Stdio::piped()).spawn().ok()?;
    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    let (sender, reader) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        use std::io::Read as _;
        let mut bytes = Vec::new();
        // The receiver is gone when the capture gave up, which is not a failure.
        let _ = sender.send(stdout.read_to_end(&mut bytes).ok().map(|_| bytes));
    });
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {}
            Err(_) => break None,
        }
        if std::time::Instant::now() >= deadline {
            break None;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    };
    if let Some(status) = status
        && status.success()
    {
        let remaining = deadline.saturating_duration_since(std::time::Instant::now());
        // A child that has exited has usually closed the pipe already, so this only
        // waits when something else is still holding it.
        return reader
            .recv_timeout(remaining.max(std::time::Duration::from_millis(50)))
            .ok()
            .flatten();
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// Parse `ps -A -o pid=,pgid=,stat=,etime=` output.
///
/// `None` if any row is malformed: a partial table cannot decide whether a group is
/// gone, so it is treated as unreadable rather than as an empty group.
fn parse_members(listing: &str, now_ms: i64) -> Option<Vec<Process>> {
    // `ps -A` always lists at least the process that ran it, so empty output means
    // the command failed to report rather than that nothing is running.
    if listing.trim().is_empty() {
        return None;
    }
    listing
        .lines()
        .map(|line| {
            let mut fields = line.split_whitespace();
            let pid = fields.next()?.parse().ok()?;
            let pgid = fields.next()?.parse().ok()?;
            let stat = fields.next()?.to_owned();
            let elapsed = elapsed_ms(fields.next()?)?;
            if fields.next().is_some() {
                return None;
            }
            Some(Process {
                pid,
                pgid,
                stat,
                started_ms: now_ms - elapsed,
            })
        })
        .collect()
}

/// How long a signalled group is given to disappear, across every `ps` call that
/// watches it.
const WAIT_FOR_EXIT_BUDGET: std::time::Duration = std::time::Duration::from_secs(2);

/// Wait up to two seconds for a signalled group to stop existing.
///
/// `Some(true)` when no live member remains, `Some(false)` when members are still
/// there after the bound, and `None` when `ps` never answered and the outcome cannot
/// be confirmed. `SIGKILL` is delivered asynchronously and a process can sit in
/// uninterruptible kernel I/O, so the signal being sent is not proof the group is
/// gone.
fn wait_for_exit(pid: u32) -> Option<bool> {
    // One deadline covers every listing below, so a stalled `ps` costs this wait its
    // two seconds rather than a fresh second on each of the twenty polls.
    let deadline = std::time::Instant::now() + WAIT_FOR_EXIT_BUDGET;
    let mut read_any = false;
    for _ in 0..20 {
        if std::time::Instant::now() >= deadline {
            break;
        }
        if let Some(members) = group_members_before(deadline) {
            read_any = true;
            if !members
                .iter()
                .any(|process| process.pgid == pid && process.is_alive())
            {
                return Some(true);
            }
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    read_any.then_some(false)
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

    fn executor() -> ProcessExecutor {
        ProcessExecutor::new("none", ExecutorInfo::new(false, "no sandbox"))
    }

    /// Whether the group still has a live member, the same question `reap` asks.
    fn group_is_running(pid: u32) -> bool {
        group_members().is_some_and(|members| {
            members
                .iter()
                .any(|process| process.pgid == pid && process.is_alive())
        })
    }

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

    /// Wait until the group has at least `count` live members, so a test that kills
    /// the leader does so after it has started the children that keep the group
    /// alive.
    fn wait_for_members(pid: u32, count: usize) {
        for _ in 0..100 {
            let live = group_members().map_or(0, |members| {
                members
                    .iter()
                    .filter(|process| process.pgid == pid && process.is_alive())
                    .count()
            });
            if live >= count {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        panic!("the group never had {count} members");
    }

    /// The spec the shell manager builds for a `bash -c` call.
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

    #[test]
    fn a_start_time_is_trusted_only_inside_an_asymmetric_window() {
        let recorded = 1_700_000_000_000;
        assert!(within_window(recorded, recorded));
        assert!(within_window(recorded - START_TOLERANCE_MS, recorded));
        assert!(!within_window(recorded - START_TOLERANCE_MS - 1, recorded));
        assert!(within_window(recorded + START_LATE_TOLERANCE_MS, recorded));
        assert!(
            !within_window(recorded + START_LATE_TOLERANCE_MS + 1, recorded),
            "a leader that started after the record is a reused number"
        );
    }

    #[test]
    fn a_zombie_is_not_a_member_that_keeps_its_group_alive() {
        let listing = "  100   100 S+   00:04\n  101   100 Z    00:06\n  102   102 S    00:01\n";
        let members = parse_members(listing, 1_700_000_000_000).expect("a table");
        assert_eq!(members.len(), 3);
        assert!(members[0].is_alive());
        assert!(!members[1].is_alive(), "a reaped-in-waiting leader is gone");
        assert_eq!(members[1].started_ms, 1_700_000_000_000 - 6_000);
        assert_eq!(members[0].pgid, 100);
        assert!(
            parse_members("  100   100 S+\n", 1_700_000_000_000).is_none(),
            "a partial row makes the table unreadable, not empty"
        );
        assert!(
            parse_members("  \n", 1_700_000_000_000).is_none(),
            "an empty table cannot decide whether a group is gone"
        );
    }

    #[tokio::test]
    async fn a_group_a_dead_servo_left_behind_is_stopped() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let guard = dir.path().join("1-0.guard");
        let running = executor()
            .spawn(bash(dir.path(), "sleep 30"))
            .expect("the command starts");
        running.guard(&guard).expect("the group is recorded");
        let pid = parse_guard(&std::fs::read_to_string(&guard).expect("a record"))
            .expect("a record")
            .1;
        assert!(group_is_running(pid), "the command is running");

        // Dropping the handle is what a killed servo does: nothing is signalled,
        // so the command keeps going.
        drop(running);
        assert_eq!(
            executor().reap(&guard).expect("the group is reaped"),
            Reaped::Stopped { pid }
        );
        wait_until_stopped(pid);
        assert!(!guard.exists(), "the record is deleted once it is used");
    }

    #[tokio::test]
    async fn a_record_is_written_owner_only() {
        use std::os::unix::fs::PermissionsExt as _;

        let dir = tempfile::tempdir().expect("a temporary directory");
        let guard = dir.path().join("1-0.guard");
        let child = executor()
            .spawn(bash(dir.path(), "exec sleep 30"))
            .expect("the command starts");
        child.guard(&guard).expect("the group is recorded");
        let mode = std::fs::metadata(&guard)
            .expect("the record")
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            mode, 0o600,
            "another user must not be able to aim the signal"
        );

        let pid = parse_guard(&std::fs::read_to_string(&guard).expect("a record"))
            .expect("a record")
            .1;
        nix::sys::signal::killpg(Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL)
            .expect("the test cleans up after itself");
    }

    #[tokio::test]
    async fn a_group_whose_leader_exited_is_reported_and_kept() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let guard = dir.path().join("1-0.guard");
        let child = executor()
            .spawn(bash(dir.path(), "sleep 30 & sleep 30"))
            .expect("the command starts");
        child.guard(&guard).expect("the group is recorded");
        let pid = parse_guard(&std::fs::read_to_string(&guard).expect("a record"))
            .expect("a record")
            .1;
        wait_for_members(pid, 2);
        nix::sys::signal::kill(Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL)
            .expect("the leader is killed");
        wait_until_stopped(pid);
        assert!(group_is_running(pid), "a child keeps the group alive");

        let reaped = executor().reap(&guard).expect("the record is read");
        match reaped {
            Reaped::Unverified { pid: found, reason } => {
                assert_eq!(found, pid);
                assert!(reason.contains("leader"), "{reason}");
            }
            other => panic!("a group without its leader is reported, not killed: {other:?}"),
        }
        assert!(group_is_running(pid), "nothing was signalled");
        assert!(guard.exists(), "the record is kept for a later attempt");

        nix::sys::signal::killpg(Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL)
            .expect("the test cleans up after itself");
    }

    #[tokio::test]
    async fn a_group_that_started_after_the_record_is_reported_and_kept() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let guard = dir.path().join("1-0.guard");
        let child = executor()
            .spawn(bash(dir.path(), "exec sleep 30"))
            .expect("the command starts");
        child.guard(&guard).expect("the group is recorded");
        let pid = parse_guard(&std::fs::read_to_string(&guard).expect("a record"))
            .expect("a record")
            .1;
        // The record claims a start four seconds ago, but the group started at or
        // after the rewrite, which is later than the one-second allowance.
        let earlier = now_ms() - 4_000;
        std::fs::write(&guard, format!("none\t{pid}\t{earlier}\n")).expect("a rewritten record");

        let reaped = executor().reap(&guard).expect("the record is read");
        match reaped {
            Reaped::Unverified { pid: found, reason } => {
                assert_eq!(found, pid);
                assert!(reason.contains("started"), "{reason}");
            }
            other => panic!("a group that started later is reported, not killed: {other:?}"),
        }
        assert!(group_is_running(pid), "nothing was signalled");
        assert!(guard.exists(), "the record is kept for a later attempt");

        nix::sys::signal::killpg(Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL)
            .expect("the test cleans up after itself");
    }

    #[tokio::test]
    async fn a_group_left_as_a_zombie_is_gone() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let guard = dir.path().join("1-0.guard");
        let child = executor()
            .spawn(bash(dir.path(), "exec sleep 30"))
            .expect("the command starts");
        child.guard(&guard).expect("the group is recorded");
        let pid = parse_guard(&std::fs::read_to_string(&guard).expect("a record"))
            .expect("a record")
            .1;
        nix::sys::signal::kill(Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL)
            .expect("the leader is killed");
        wait_until_stopped(pid);
        assert!(!group_is_running(pid), "a zombie is not a live member");

        assert_eq!(
            executor().reap(&guard).expect("the record is read"),
            Reaped::Gone
        );
        assert!(!guard.exists(), "a gone group's record is deleted");
    }

    #[tokio::test]
    async fn a_record_for_a_command_that_finished_is_dropped() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let guard = dir.path().join("1-0.guard");
        let mut child = executor()
            .spawn(bash(dir.path(), "exit 0"))
            .expect("the command starts");
        child.guard(&guard).expect("the group is recorded");
        let status = child.wait().await.expect("the command exits");
        assert!(status.success());

        assert_eq!(
            executor().reap(&guard).expect("nothing to reap"),
            Reaped::Gone
        );
        assert!(!guard.exists(), "a record is never read twice");
    }

    #[tokio::test]
    async fn a_group_that_does_not_match_the_record_is_left_alone() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let guard = dir.path().join("1-0.guard");
        let child = executor()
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

        let reaped = executor().reap(&guard).expect("the record is read");
        match reaped {
            Reaped::Unverified { pid: found, reason } => {
                assert_eq!(found, pid);
                assert!(reason.contains("started"), "{reason}");
            }
            other => panic!("a mismatched group is reported, not killed: {other:?}"),
        }
        assert!(group_is_running(pid), "the command is still running");
        assert!(guard.exists(), "the record is kept for a later attempt");

        nix::sys::signal::killpg(Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL)
            .expect("the test cleans up after itself");
    }

    #[tokio::test]
    async fn an_unverifiable_record_is_dropped_without_claiming_the_group_ended() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let guard = dir.path().join("1-0.guard");
        let child = executor()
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

        let reaped = executor().reap(&guard).expect("the record is read");
        match reaped {
            Reaped::Unverified { pid: found, reason } => {
                assert_eq!(found, pid);
                assert!(reason.contains("dropped"), "{reason}");
            }
            other => panic!("a dropped record is not a group that ended: {other:?}"),
        }
        assert!(!guard.exists(), "a dropped record is not retried");
        assert!(group_is_running(pid), "nothing was signalled");

        nix::sys::signal::killpg(Pid::from_raw(pid as i32), nix::sys::signal::Signal::SIGKILL)
            .expect("the test cleans up after itself");
    }

    /// A command that never exits must not hold the capture, and the resume, open.
    #[test]
    fn a_capture_that_does_not_exit_is_given_up_on() {
        let started = std::time::Instant::now();
        // `exec` makes the shell become the sleep, so killing the child closes the
        // pipe the reader waits on rather than leaving it open in a grandchild.
        let mut command = std::process::Command::new("/bin/sh");
        command.args(["-c", "exec sleep 5"]);
        assert!(
            capture(command, started + std::time::Duration::from_millis(200)).is_none(),
            "a command that outlives its deadline is unreadable, not waited on"
        );
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_secs(3),
            "the capture is bounded by its deadline: {elapsed:?}"
        );
    }

    /// A child that exits while something it started still holds the pipe must not
    /// hold the capture either: the read is bounded, not joined.
    #[test]
    fn a_capture_whose_pipe_outlives_its_child_is_given_up_on() {
        let started = std::time::Instant::now();
        let mut command = std::process::Command::new("/bin/sh");
        // The backgrounded `sleep` inherits the write end, so the reader never sees
        // the end of the pipe even though the shell itself exits.
        command.args(["-c", "printf 'x\\n'; sleep 0.4 &"]);
        assert!(
            capture(command, started + std::time::Duration::from_millis(200)).is_none(),
            "output that never ends is unreadable, not waited on"
        );
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_secs(2),
            "the read is bounded by its deadline, not by the pipe: {elapsed:?}"
        );
        // The holder outlives the capture on purpose; outlive it here rather than
        // leave a process behind for the rest of the suite.
        std::thread::sleep(std::time::Duration::from_millis(400));
    }

    #[test]
    fn a_capture_of_a_command_that_fails_is_unreadable() {
        let mut command = std::process::Command::new("/bin/sh");
        command.args(["-c", "exit 3"]);
        assert!(
            capture(command, std::time::Instant::now() + PS_CAPTURE_BUDGET).is_none(),
            "a non-zero exit means the table could not be read"
        );
    }

    #[test]
    fn a_capture_returns_what_the_command_printed() {
        let mut command = std::process::Command::new("/bin/sh");
        command.args(["-c", "printf 'a\\nb\\n'"]);
        let stdout = capture(command, std::time::Instant::now() + PS_CAPTURE_BUDGET)
            .expect("the command prints and succeeds");
        assert_eq!(stdout, b"a\nb\n".to_vec());
    }

    #[test]
    fn a_missing_record_is_nothing_to_own() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let guard = dir.path().join("1-0.guard");

        assert_eq!(
            executor()
                .reap(&guard)
                .expect("a missing record is not an error"),
            Reaped::Gone
        );
        assert!(!guard.exists());
    }

    #[test]
    fn an_unreadable_record_is_reported_and_kept() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let guard = dir.path().join("1-0.guard");
        // A directory at the record's path has the right name and fails to read as
        // a record, the same shape a `PermissionDenied` or an `EIO` takes. The group
        // it might name cannot be shown to be gone, so the record stays.
        std::fs::create_dir(&guard).expect("a directory at the record's path");

        let error = executor()
            .reap(&guard)
            .expect_err("a record that cannot be read is not a group that is gone");
        let message = error.to_string();
        assert!(message.contains("could not read"), "{message}");
        assert!(
            guard.exists(),
            "an unreadable record is kept so a later resume can try again"
        );
    }

    #[test]
    fn a_record_that_does_not_parse_is_reported_and_dropped() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let guard = dir.path().join("1-0.guard");
        // The shape a torn or hand-edited record takes: present, readable, and
        // naming no group this executor could signal or look up.
        std::fs::write(&guard, "not a record\n").expect("a malformed record");

        let error = executor()
            .reap(&guard)
            .expect_err("a record that cannot be parsed is not a group that is gone");
        let message = error.to_string();
        assert!(message.contains("could not be parsed"), "{message}");
        assert!(
            !guard.exists(),
            "a record that will never parse is not kept for a later resume"
        );
    }

    /// A command that cannot be started is reported against the program that was
    /// asked for, so the model is told what it got wrong rather than that a pipe
    /// broke.
    #[tokio::test]
    async fn a_command_that_cannot_be_started_names_the_program() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let mut spec = SpawnSpec::new("not-a-program-this-machine-has", dir.path());
        spec.stdin = Stdin::Piped;
        let error = match executor().spawn(spec) {
            Ok(_) => panic!("nothing on this machine starts that program"),
            Err(error) => error,
        };
        let message = error.to_string();
        assert!(
            message.contains("not-a-program-this-machine-has"),
            "{message}"
        );
    }

    /// A command given a pipe gets a writable one, and one that was not gets none:
    /// the pipe is the child's, handed over once, and what is written to it is what
    /// the command reads.
    #[tokio::test]
    async fn a_piped_command_hands_back_its_stdin_and_what_it_reads() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        let dir = tempfile::tempdir().expect("a temporary directory");
        let mut spec = SpawnSpec::new("cat", dir.path());
        spec.stdin = Stdin::Piped;
        let mut child = executor().spawn(spec).expect("cat is on the path");
        let mut stdin = child.stdin().expect("a piped command has one");
        stdin.write_all(b"from the model\n").await.expect("write");
        drop(stdin);
        let mut output = Vec::new();
        child
            .output()
            .read_to_end(&mut output)
            .await
            .expect("read the echo");
        assert_eq!(
            String::from_utf8_lossy(&output),
            "from the model\n",
            "the pipe carried what was written to it"
        );
        assert_eq!(
            child.wait().await.expect("cat exits").code,
            Some(0),
            "the command exits when its input ends"
        );

        let mut closed = SpawnSpec::new("cat", dir.path());
        closed.stdin = Stdin::Null;
        let mut child = executor().spawn(closed).expect("cat is on the path");
        assert!(
            child.stdin().is_none(),
            "a command given no stdin has none to hand back"
        );
        assert_eq!(child.wait().await.expect("cat exits").code, Some(0));
    }

    /// A command whose leader could not be identified has no group to signal and
    /// nothing to record: it is left alone rather than signalled at a pid that is
    /// guessed, and no later resume is told to try.
    #[tokio::test]
    async fn a_command_without_a_group_is_not_signalled_and_records_nothing() {
        let dir = tempfile::tempdir().expect("a temporary directory");
        let guard = dir.path().join("1-0.guard");
        // A child started without a group of its own: the shape `spawn` cannot
        // produce, which is why the fallback has to be honest about it.
        let child = tokio::process::Command::new("true")
            .spawn()
            .expect("true is on the path");
        let mut ungrouped = ProcessChild {
            owner: "none",
            child,
            pgid: None,
            started_ms: now_ms(),
            output: None,
        };
        let error = ungrouped
            .signal_group(Signal::Term)
            .expect_err("there is no group to signal");
        assert!(error.to_string().contains("no process group"), "{error}");
        assert!(
            ungrouped.guard(&guard).is_ok() && !guard.exists(),
            "a command with no group leaves no record to reap"
        );
        let _ = ungrouped.wait().await;
    }

    #[tokio::test]
    async fn a_guard_recorded_under_another_executor_is_still_reaped() {
        // A session written by `sandbox.mode = "macos"` and resumed under
        // `"none"` (or the reverse) still shares the guard format and process
        // group, so the record must be acted on rather than silently dropped.
        let dir = tempfile::tempdir().expect("a temporary directory");
        let guard = dir.path().join("1-0.guard");
        let running = executor()
            .spawn(bash(dir.path(), "exec sleep 30"))
            .expect("sleep starts");
        running.guard(&guard).expect("the group is recorded");
        let record = std::fs::read_to_string(&guard).expect("a record");
        let pid = parse_guard(&record).expect("a parsed record").1;
        let rewritten = record.replacen("none\t", "macos\t", 1);
        assert_ne!(record, rewritten, "the record named its owner");
        std::fs::write(&guard, rewritten).expect("a rewritten record");
        let reaped = executor().reap(&guard).expect("the group is reaped");
        assert!(
            matches!(reaped, Reaped::Stopped { pid: stopped } if stopped == pid),
            "{reaped:?}"
        );
        assert!(!guard.exists(), "the record is deleted once it is used");
    }
}
