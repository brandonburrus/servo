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
        let stderr = match &spec.stderr {
            None if spec.errors_apart => Stdio::piped(),
            None => Stdio::from(std::fs::File::from(stdout.try_clone().map_err(
                |error| Error::Process(format!("could not duplicate the output pipe: {error}")),
            )?)),
            Some(path) => {
                use std::os::unix::fs::OpenOptionsExt as _;
                let file = std::fs::File::options()
                    .write(true)
                    .create(true)
                    .truncate(true)
                    .mode(0o600)
                    .open(path);
                Stdio::from(file.map_err(|error| {
                    Error::Process(format!("could not open {}: {error}", path.display()))
                })?)
            }
        };

        let mut command = Command::new(&spec.program);
        command
            .args(&spec.args)
            .current_dir(&spec.cwd)
            .env_clear()
            .envs(spec.env.iter().map(|(name, value)| (name, value)))
            .stdout(Stdio::from(std::fs::File::from(stdout)))
            .stderr(stderr)
            // One group for the command and everything it starts, so a signal sent
            // to the group reaches all of it and a signal from the terminal reaches
            // none of it.
            .process_group(0);
        match spec.stdin {
            Stdin::Null => command.stdin(Stdio::null()),
            Stdin::Piped => command.stdin(Stdio::piped()),
        };

        let child = command.spawn().map_err(|error| {
            Error::Process(format!("could not start {}: {error}", spec.program))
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
            // Neither `/proc` nor `ps` could be read. That is not proof the
            // group is gone, so the record is kept for the next resume.
            return Ok(unverified(
                guard,
                pid,
                expected,
                "the process table could not be read".to_owned(),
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
                    "the process table could not confirm that the group had exited".to_owned(),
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

    fn errors(&mut self) -> Option<Box<dyn AsyncRead + Send + Unpin>> {
        let stderr = self.child.stderr.take()?;
        Some(Box::new(stderr))
    }

    fn process_id(&self) -> Option<u32> {
        self.pgid.and_then(|pid| u32::try_from(pid.as_raw()).ok())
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

/// One process in the table that `ps -A` or `/proc` lists.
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
        !self.stat.starts_with(['Z', 'X', 'x'])
    }
}

/// Every process on the machine, or `None` when it cannot be listed: `ps` cannot run,
/// does not finish before [`PS_CAPTURE_BUDGET`], or its output cannot be parsed.
///
/// Linux is asked through `/proc`, because small container images have no `ps`. The rest
/// of this is about the `ps` that every other system needs.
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
    #[cfg(target_os = "linux")]
    if let Some(members) = proc_members(Path::new("/proc")) {
        return Some(members);
    }
    let now = now_ms().cast_signed();
    let mut command = crate::helpers::program::command("ps", Path::new("/")).ok()?;
    command
        .env("LC_ALL", "C")
        .args(["-A", "-o", "pid=,pgid=,stat=,etime="]);
    let stdout = capture(command, deadline)?;
    parse_members(&String::from_utf8_lossy(&stdout), now)
}

/// Every process that a Linux `/proc` lists, or `None` when a part of it cannot be read.
///
/// A partial table cannot decide whether a group is gone, so only a process that ended
/// while the table was read is left out.
#[cfg(target_os = "linux")]
fn proc_members(proc: &Path) -> Option<Vec<Process>> {
    // Not `/proc/uptime`, which some containers count from their own start, while the start
    // times of processes stay those of the machine.
    let up = nix::time::clock_gettime(nix::time::ClockId::CLOCK_BOOTTIME).ok()?;
    let booted_ms =
        now_ms().cast_signed() - i64::try_from(std::time::Duration::from(up).as_millis()).ok()?;
    let mut members = Vec::new();
    for entry in std::fs::read_dir(proc).ok()? {
        let entry = entry.ok()?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|name| name.parse().ok())
        else {
            continue;
        };
        match std::fs::read(entry.path().join("stat")) {
            Ok(stat) => members.push(parse_stat(pid, &String::from_utf8_lossy(&stat), booted_ms)?),
            Err(error)
                if error.kind() == std::io::ErrorKind::NotFound
                    || error.raw_os_error() == Some(nix::libc::ESRCH) => {}
            Err(_) => return None,
        }
    }
    // It always lists at least this process.
    (!members.is_empty()).then_some(members)
}

/// Read one `/proc/<pid>/stat`, whose start time is in ticks since the machine booted.
///
/// The program's name comes second, in parentheses, and can hold spaces and parentheses
/// of its own, so the fields are counted from the last one that closes.
#[cfg(target_os = "linux")]
fn parse_stat(pid: u32, stat: &str, booted_ms: i64) -> Option<Process> {
    // `USER_HZ`, which the kernel keeps at 100 on every architecture that Servo has.
    const TICK_MS: i64 = 10;
    let (_, rest) = stat.rsplit_once(')')?;
    let fields: Vec<&str> = rest.split_whitespace().collect();
    let started: i64 = fields.get(19)?.parse().ok()?;
    // The kernel can still answer for a process that it is letting go of, whose group is
    // then -1. It is dead, and in no group.
    let pgid = match *fields.get(2)? {
        "-1" => 0,
        group => group.parse().ok()?,
    };
    Some(Process {
        pid,
        pgid,
        stat: (*fields.first()?).to_owned(),
        started_ms: booted_ms + started * TICK_MS,
    })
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
mod tests;
