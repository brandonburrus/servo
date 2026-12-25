//! A session in a process of its own, which surfaces connect to and leave.
//!
//! A host is this program started as [`NAME`]. It says that it runs, is told what to open on
//! its standard input, answers one more line on its standard output, and has nothing to do
//! with either after that. It never asks anything: whoever starts one has settled that.

mod hosted;
mod keep;
mod open;
mod start;
mod staying;

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use nix::unistd::{dup2_stderr, dup2_stdin, dup2_stdout, setsid};
use servo_agent_core::connection::{Attendance, Listener, Server, socket_path};
use servo_agent_core::host::{HostFile, HostFiles, HostRecord, HostState, ProgramCopies};
use servo_agent_sdk::protocol::connection::PROTOCOL;
use servo_agent_sdk::signals::SignalWatcher;
use servo_agent_sdk::{
    CreateOpts, EndReason, OpenOptions, Opened, SessionHandle, Sessions as _, SlashCommandEntry,
};
use tokio::sync::watch;

use crate::args::{Access, Fail, Resume};
use crate::assemble::{self, OpenError, StartPermissions};
use crate::manager::{Manager, Unopened};
use crate::sessions;
use crate::version::VERSION as SERVO_VERSION;
use hosted::Hosted;
use keep::Kept;
use open::Hosts;
use start::{Answer, Asked, Ready, Start};
use staying::{Patience, Staying};

/// The name a host is started under.
const NAME: &str = "servo-host";

/// Whether this process was started to be a host.
pub(crate) fn invoked_as(argv0: &OsStr) -> bool {
    Path::new(argv0).file_name() == Some(OsStr::new(NAME))
}

/// Whether this process opens the sessions of a terminal in hosts.
static HOSTS: AtomicBool = AtomicBool::new(false);

/// Open the sessions of a terminal in hosts from here on.
pub(crate) fn use_hosts() {
    HOSTS.store(true, Ordering::Relaxed);
}

/// How long an empty session that no surface shows stays, where that is not the usual time.
static EMPTY_STAYS: OnceLock<Duration> = OnceLock::new();

/// End an empty session after `empty` when this process is its host.
pub(crate) fn end_empty_after(empty: Duration) {
    let _ = EMPTY_STAYS.set(empty);
}

/// Whether the terminals of this build open their sessions in hosts.
pub(crate) fn in_use() -> bool {
    HOSTS.load(Ordering::Relaxed)
}

/// What opens the sessions of a terminal whose build has `commands`, unless `manager` does
/// that itself.
pub(crate) fn hosted(
    manager: &Arc<Manager>,
    commands: Vec<Arc<SlashCommandEntry>>,
) -> Result<Option<Arc<Hosted>>, Fail> {
    if !in_use() {
        return Ok(None);
    }
    let program = std::env::current_exe()
        .map_err(|error| failure("the program of a session could not be found", &error))?;
    let hosts = Hosts::new(sessions::home()?, program);
    let hosted = Hosted::new(Arc::clone(manager), hosts, commands);
    Ok(Some(Arc::new(hosted)))
}

/// Be the host of the session that standard input names, until that session ends.
pub(crate) fn run() -> ExitCode {
    if Access::from_env() == Access::AgentBash {
        return crate::usage(Fail::new(
            "a session's process cannot be started from a bash tool call",
            "use servo run <task> for a headless task",
        ));
    }
    let answer = match serve() {
        Ok(None) => return ExitCode::SUCCESS,
        Ok(Some(answer)) => answer,
        Err(fail) => Answer::Failed {
            problem: fail.to_string(),
            hint: fail.hint().to_owned(),
        },
    };
    // Whoever started it may have given up on it, and then nobody reads this.
    let _ = answer_with(&answer);
    ExitCode::from(2)
}

/// Host a session to its end, or say why there is none to host.
fn serve() -> Result<Option<Answer>, Fail> {
    // Whoever started it may have given up on it, which shows once it has an answer.
    let _ = say(start::RUNNING.as_bytes());
    // The terminal it was started from closes one day, and must not take it along.
    setsid()
        .map_err(|error| failure("the session's process could not leave its terminal", &error))?;
    let mut asked = Vec::new();
    io::stdin()
        .read_to_end(&mut asked)
        .map_err(|error| failure("the session's process could not read what to open", &error))?;
    let start: Start = serde_json::from_slice(&asked)
        .map_err(|error| failure("the session's process could not read what to open", &error))?;
    crate::driving_runtime()?.block_on(host(start))
}

fn failure(what: &str, why: &dyn std::fmt::Display) -> Fail {
    Fail::new(format!("{what}: {why}"), start::HINT)
}

async fn host(start: Start) -> Result<Option<Answer>, Fail> {
    let home = sessions::home()?;
    // Held to the end, so that no other process clears it away as unused.
    let copies = ProgramCopies::new(&home);
    let program = {
        let copies = copies.clone();
        let program = std::env::current_exe()
            .map_err(|error| failure("the session's process could not find its program", &error))?;
        blocking(
            "the session's process could not keep its program",
            move || copies.prepare(&program, SERVO_VERSION),
        )
        .await?
    };
    let Some((manager, opened)) = open(start).await? else {
        return Ok(Some(Answer::Locked));
    };
    let session = Arc::clone(&opened.session);
    // Its commands resolve paths and read the config from where they run. The folder the
    // terminal was started in can be another one, and can be removed.
    if let Some(folder) = session.cwd() {
        let _ = std::env::set_current_dir(folder);
    }
    // From here on there is something to end in order: a file, a socket, what the session runs.
    let signals = SignalWatcher::install();
    let served = announce(&home, program.path(), &manager, opened).await;
    let (listener, attendance) = match served {
        Ok(served) => served,
        Err(fail) => {
            // It has no client that could end it.
            let _ = manager.close(session, EndReason::Completed).await;
            return Err(fail);
        }
    };
    // Nobody waits for this one. What cannot be removed now is there for the next.
    tokio::task::spawn_blocking(move || copies.remove_unused());
    let mut patience = Patience::default();
    if let Some(empty) = EMPTY_STAYS.get() {
        patience.empty = *empty;
    }
    // Both are over only once the session is: its clients are told of the end before it is
    // done with it.
    match staying(&manager, session, &listener, attendance, patience) {
        Some(staying) => {
            tokio::join!(listener.serve(), staying.keep(signals));
        }
        None => listener.serve().await,
    }
    Ok(None)
}

/// What sees to it that `session` ends when nobody needs it, unless it is ending already.
fn staying(
    manager: &Arc<Manager>,
    session: Arc<dyn SessionHandle>,
    listener: &Listener,
    attendance: watch::Receiver<Attendance>,
    patience: Patience,
) -> Option<Staying> {
    let config = Arc::clone(manager);
    let closer = manager.closer(&session)?;
    closer.shown_by(attendance.clone());
    Some(Staying {
        closer,
        session,
        sessions: Arc::clone(manager) as _,
        attendance,
        door: listener.door(),
        on_disconnect: Arc::new(move || config.on_disconnect()),
        patience,
    })
}

/// Open the session `start` asks for, or `None` when another process has it.
async fn open(start: Start) -> Result<Option<(Arc<Manager>, Opened)>, Fail> {
    let manager = Manager::new(start.project, start.overrides)
        .permitting(StartPermissions {
            mode: start.permissions,
            ..StartPermissions::default()
        })
        .after_walk(start.walk);
    let mut as_asked = OpenOptions::interactive();
    as_asked.effort = start.effort;
    let opened = match start.session {
        Asked::New {
            cwd,
            model,
            worktree,
            unsaved,
        } => {
            let mut opts = CreateOpts::none();
            opts.cwd = cwd;
            opts.model = model;
            opts.worktree = worktree;
            opts.unsaved = unsaved;
            opts.open = as_asked;
            manager.create_in(None, opts).await
        }
        Asked::Stored { id, model } => {
            let id = Resume::Id(id.to_string());
            match assemble::opening_without_blocking(Some(id), None).await {
                Ok(opening) => manager.resume_in(opening, model, as_asked, None).await,
                Err(OpenError::Locked(_)) => return Ok(None),
                Err(error) => Err(Unopened::Store(error)),
            }
        }
    };
    let opened = opened.map_err(Unopened::into_fail)?;
    Ok(Some((Arc::new(manager), opened.into())))
}

/// Let clients find the session, and tell whoever started this process that they can.
async fn announce(
    home: &Path,
    program: &Path,
    manager: &Arc<Manager>,
    opened: Opened,
) -> Result<(Listener, watch::Receiver<Attendance>), Fail> {
    let Opened {
        session,
        warnings,
        notes,
        ..
    } = opened;
    let frontend = crate::served_by(manager);
    let server = Server::new(Arc::clone(&session), frontend, SERVO_VERSION);
    let listener = server
        .listen(&socket_path())
        .map_err(|error| failure("the session's process could not listen", &error))?;
    let record = HostRecord {
        session: session.id(),
        pid: std::process::id(),
        protocol: PROTOCOL,
        version: SERVO_VERSION.to_owned(),
        program: program.to_path_buf(),
        socket: listener.path().to_path_buf(),
        cwd: session.cwd().unwrap_or_default(),
        title: session.title().map(|title| session.redact_text(&title)),
        state: HostState::Idle,
        since: keep::now(),
        line: None,
        agents: 0,
        surfaces: 0,
        news: None,
    };
    let file = {
        let (files, record) = (HostFiles::new(home), record.clone());
        blocking(
            "the session's process could not say where it is",
            move || files.publish(&record),
        )
        .await?
    };
    let file: Kept = Arc::new(Mutex::new(Some(file)));
    let kept = Arc::clone(&file);
    // The next host of this session may publish as soon as the session is free, so this
    // file has to be gone before that.
    manager.before_release(&session, move || {
        let file = kept.lock().unwrap_or_else(PoisonError::into_inner).take();
        let _ = file.map(HostFile::remove);
    });
    let ready = Answer::Ready(Ready {
        session: session.id(),
        socket: listener.path().to_path_buf(),
        warnings,
        notes,
    });
    let nowhere = File::options().read(true).write(true).open("/dev/null");
    nowhere
        .and_then(|nowhere| {
            // Whoever started it closes its ends once it has the answer, and a write to one
            // of those would fail.
            dup2_stdin(&nowhere)?;
            dup2_stderr(&nowhere)?;
            answer_with(&ready)?;
            Ok(dup2_stdout(&nowhere)?)
        })
        .map_err(|error| failure("the session's process could not answer", &error))?;
    manager.log_panics(session.id());
    let attendance = server.attendance();
    let (counted, closing) = (attendance.clone(), Arc::clone(manager));
    let surfaces = move || counted.borrow().surfaces;
    let of = Arc::clone(&session);
    let closing = move || closing.is_closing(&of);
    tokio::spawn(keep::keep(file, record, session, surfaces, closing));
    Ok((listener, attendance))
}

/// Answer whoever started this process.
fn answer_with(answer: &Answer) -> io::Result<()> {
    say(&serde_json::to_vec(answer)?)
}

fn say(line: &[u8]) -> io::Result<()> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(line)?;
    stdout.write_all(b"\n")?;
    stdout.flush()
}

/// Do disk work away from the threads that drive the session.
async fn blocking<T, E>(
    what: &str,
    work: impl FnOnce() -> Result<T, E> + Send + 'static,
) -> Result<T, Fail>
where
    T: Send + 'static,
    E: std::fmt::Display + Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| failure(what, &error))?
        .map_err(|error| failure(what, &error))
}

#[cfg(test)]
pub(crate) mod tests;
