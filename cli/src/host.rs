//! A session in a process of its own, which surfaces connect to and leave.
//!
//! A host is this program started as [`NAME`]. It says that it runs, is told what to open on
//! its standard input, answers one more line on its standard output, and has nothing to do
//! with either after that. It never asks anything: whoever starts one has settled that.

mod early;
mod here;
mod hosted;
mod keep;
mod library;
mod moving;
pub(crate) mod newest;
mod news;
mod notify;
pub(crate) mod open;
mod run;
mod start;
mod staying;

use std::ffi::OsStr;
use std::fs::File;
use std::io::{self, Read as _, Write as _};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Duration;

use nix::unistd::{dup2_stderr, dup2_stdin, dup2_stdout, setsid};
use servo_agent_core::connection::{Attendance, Listener, Server, socket_path};
use servo_agent_core::host::{
    BrowserLender, HostFile, HostFiles, HostRecord, HostState, ProgramCopies, ProgramCopy,
};
use servo_agent_core::{NotifyDetached, SessionStore, Sources};
use servo_agent_plugin_sdk::protocol::connection::{ClientKind, PROTOCOL, SurfaceEnv};
use servo_agent_plugin_sdk::redaction::PatternRedactor;
use servo_agent_plugin_sdk::signals::SignalWatcher;
use servo_agent_plugin_sdk::{
    CreateOpts, EndReason, OpenOptions, Opened, OwnerNeed, SessionHandle, SessionSource,
    SessionSurfaces as _, Sessions as _, StatusContribution,
};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::args::{Access, Fail, Resume};
use crate::assemble::{self, First, OpenError, StartPermissions};
use crate::manager::{Manager, Unopened};
use crate::sessions;
use crate::version::VERSION as SERVO_VERSION;
pub(crate) use early::begin as begin_early;
pub(crate) use here::{ENDS, LETS_GO, OpenHere, Own, within};
use hosted::Hosted;
pub(crate) use hosted::TOLD_FILE;
use keep::{Beside, Kept};
pub(crate) use library::{Library, unseen};
use moving::{Mover, Next};
use newest::Newest;
use notify::{Notify, Program, Telling};
pub(crate) use notify::{by_name as notify_by_name, is_by_name, notify};
pub(crate) use open::{CHECK_IT, Hosts, Joining};
use run::First as Begins;
pub(crate) use run::{Run, StartedBy};
use start::{Answer, Ready};
pub(crate) use start::{Asked, Start};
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

/// Whether hosts run from the program itself, in place of a copy of it.
static FROM_ITSELF: AtomicBool = AtomicBool::new(false);

/// Have hosts run from the program itself from here on.
pub(crate) fn from_itself() {
    FROM_ITSELF.store(true, Ordering::Relaxed);
}

/// What a host runs from.
struct Runs {
    program: PathBuf,
    /// Not cleared away as unused for as long as somebody has this.
    _copy: Option<ProgramCopy>,
}

impl Runs {
    /// A copy of `program` in `home` that no update changes. `what` says what went wrong when
    /// there can be none.
    async fn from(home: &Path, program: PathBuf, what: &'static str) -> Result<Self, Fail> {
        if FROM_ITSELF.load(Ordering::Relaxed) {
            return Ok(Self::itself(program));
        }
        let copies = ProgramCopies::new(home);
        let copy = blocking(what, move || copies.prepare(&program, SERVO_VERSION)).await?;
        Ok(Self {
            program: copy.path().to_path_buf(),
            _copy: Some(copy),
        })
    }

    /// `program` itself, where no copy of it is made.
    fn itself(program: PathBuf) -> Self {
        Self {
            program,
            _copy: None,
        }
    }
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

/// What opens the sessions of a terminal that has something of its `own`, unless `manager`
/// does that itself.
pub(crate) fn hosted(manager: &Arc<Manager>, own: Own) -> Result<Option<Arc<Hosted>>, Fail> {
    if !in_use() {
        return Ok(None);
    }
    let hosted = Hosted::new(Arc::clone(manager), hosts()?.with_widgets(), own);
    Ok(Some(Arc::new(hosted)))
}

/// What reaches the sessions of this home for a script, which is no surface of any of them.
pub(crate) fn for_script() -> Result<Hosts, Fail> {
    Ok(hosts()?.of(ClientKind::Script))
}

/// What reaches the sessions of this home for a surface.
pub(crate) fn hosts() -> Result<Hosts, Fail> {
    let program = std::env::current_exe()
        .map_err(|error| failure("the program of a session could not be found", &error))?;
    let home = sessions::home()?;
    newest::started(&home);
    Ok(Hosts::new(home, program))
}

/// The `servo` that this process is, for a host in place of the copy that it runs from.
static PROGRAM: OnceLock<PathBuf> = OnceLock::new();

/// The answer of [`program`], while a thread looks for it.
static LOOKING: Mutex<Option<std::thread::JoinHandle<io::Result<PathBuf>>>> = Mutex::new(None);

/// Begin to look for [`program`] on a thread: the folders of `PATH` can be many.
fn look_for_program() {
    let looking = std::thread::Builder::new().spawn(program_now);
    *LOOKING.lock().unwrap_or_else(PoisonError::into_inner) = looking.ok();
}

/// Where the `servo` is that this process is, which is where an update puts the next one.
pub(crate) fn program() -> io::Result<PathBuf> {
    let looking = LOOKING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    match looking.and_then(|looking| looking.join().ok()) {
        Some(found) => found,
        None => program_now(),
    }
}

fn program_now() -> io::Result<PathBuf> {
    if let Some(program) = PROGRAM.get() {
        return Ok(program.clone());
    }
    let program = servo_agent_plugin_sdk::paths::this_program()?;
    // A link to it on `PATH` stays where it is when a package manager moves the program.
    let path = std::env::var_os("PATH").unwrap_or_default();
    let here = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
    Ok(linked(&program, &path, &here).unwrap_or(program))
}

/// The first in the folders of `path` that is `program`, itself or by a link. What is in a
/// folder that commands can write, such as the project of `here`, could be another program by
/// the time it is run.
fn linked(program: &Path, path: &std::ffi::OsStr, here: &Path) -> Option<PathBuf> {
    let name = program.file_name()?;
    let file = std::fs::canonicalize(program).ok()?;
    let path = servo_agent_plugin_sdk::helpers::program::search_path_of(path, here);
    let mut found = std::env::split_paths(&path).map(|folder| folder.join(name));
    found.find(|path| std::fs::canonicalize(path).is_ok_and(|there| there == file))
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
        Err(fail) => Answer::from(&fail),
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
    let leaving = prepare();
    let mut asked = Vec::new();
    io::stdin()
        .read_to_end(&mut asked)
        .map_err(|error| failure("the session's process could not read what to open", &error))?;
    // Before there is a child that would stay behind.
    let _ = leaving.join();
    // Before anything reads the config, which finds the key among its variables.
    let start = start::heard(&asked)
        .map_err(|error| failure("the session's process could not read what to open", &error))?;
    crate::driving_runtime()?.block_on(host(start))
}

/// Do what every session needs, on threads, while this process waits to hear what to open.
/// The thread it gives back moves the process out of its login where it has to.
fn prepare() -> std::thread::JoinHandle<()> {
    std::thread::spawn(PatternRedactor::prepare);
    servo_agent_core::read_path_ahead();
    if let Ok(folder) = std::env::current_dir() {
        servo_agent_plugin_context_files::look_ahead(&folder);
    }
    if cfg!(target_os = "macos")
        && let Ok(sources) = Sources::from_process()
    {
        servo_agent_plugin_sandbox::follow_ahead(
            servo_agent_plugin_sdk::home_dir(),
            sessions::home_in(&sources).ok(),
            sources.user_config,
        );
    }
    std::thread::spawn(crate::login::leave)
}

fn failure(what: &str, why: &dyn std::fmt::Display) -> Fail {
    Fail::new(format!("{what}: {why}"), start::HINT)
}

async fn host(start: Start) -> Result<Option<Answer>, Fail> {
    let home = sessions::home()?;
    if let Some(program) = &start.program {
        let _ = PROGRAM.set(program.clone());
    }
    // Held to the end, so that no other process clears it away as unused.
    let program = std::env::current_exe()
        .map_err(|error| failure("the session's process could not find its program", &error))?;
    let what = "the session's process could not keep its program";
    let described = start.given.agent.is_some();
    let runs = match described {
        true => Runs::itself(program),
        false => Runs::from(&home, program, what).await?,
    };
    let copies = ProgramCopies::new(&home);
    let run = start.run.as_ref();
    let started_by = run.and_then(|run| run.started_by.clone());
    let has_workflow = run.is_some_and(|run| run.workflow.is_some());
    know_browser(&home, &start);
    let Some((manager, opened, task)) = open(start).await? else {
        return Ok(Some(Answer::Locked));
    };
    let session = Arc::clone(&opened.session);
    // From here on there is something to end in order: a file, a socket, what the session runs.
    let stop = CancellationToken::new();
    if let Some(mut signals) = SignalWatcher::install() {
        let stop = stop.clone();
        tokio::spawn(async move {
            if signals.recv().await.is_some() {
                stop.cancel();
            }
        });
    }
    let host = Arc::new(Host {
        home,
        program: runs.program.clone(),
        manager,
        stop,
        started_by,
        has_workflow,
        described,
    });
    let mut serving = match host.announce(opened, task).await {
        Ok(serving) => serving,
        Err(fail) => {
            // It has no client that could end it.
            let _ = host.manager.close(session, EndReason::Completed).await;
            return Err(fail);
        }
    };
    // Nobody waits for this one. What cannot be removed now is there for the next.
    tokio::task::spawn_blocking(move || copies.remove_unused());
    loop {
        // One that panicked has served all it will.
        let _ = serving.served.await;
        // The clients are told of the end before the session is done with it.
        let ended = host.manager.close(serving.session, EndReason::Completed);
        let _ = ended.await;
        // For longer than a notification takes, and not for good if the session never ends.
        let _ = tokio::time::timeout(notify::PATIENCE * 2, serving.kept).await;
        let next = serving
            .next
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        match next {
            Some(next) => serving = next,
            None => return Ok(None),
        }
    }
}

/// What a person's screen that is this process lends to the commands of a session.
pub(crate) fn surface_env() -> SurfaceEnv {
    SurfaceEnv::of(|name| std::env::var(name).ok())
}

/// Let the commands of the session that `start` is for use the browser of an app that does not
/// have it open, if it is one of an app.
fn know_browser(home: &Path, start: &Start) {
    let browser = &start.given.browser;
    let apps = home.to_path_buf();
    browser.lent_by(move || BrowserLender::is_there(&apps));
    if let Asked::Stored { id, .. } = &start.session
        && let Ok(Some(meta)) = SessionStore::new(home).listed(id)
        && meta.source == Some(SessionSource::App)
    {
        browser.is_apps();
    }
}

/// Open the session `start` asks for, with the task it has for it, or `None` when another
/// process has it.
async fn open(start: Start) -> Result<Option<(Arc<Manager>, Opened, Option<Begins>)>, Fail> {
    let source = start.source();
    let run = start.run.as_ref();
    let by = run.and_then(|run| run.started_by.as_ref());
    // Before there is a session for it.
    let flow = match (run.and_then(|run| run.workflow.as_ref()), &start.session) {
        (Some(flow), Asked::New { cwd: Some(cwd), .. }) => {
            let begins = crate::run::begins_with(flow, cwd, start.project, &start.given);
            Some(begins.await?.0)
        }
        _ => None,
    };
    let mut manager = Manager::new(start.project, start.given)
        .starting_with(First {
            permissions: StartPermissions {
                mode: start.permissions,
                ..StartPermissions::default()
            },
            read_only: start.read_only,
            name: start.name,
            base: start.base,
            agent: start.agent,
            run_as: run.and_then(|run| run.run_as.clone()).map(Arc::new),
            run: run.map(|run| run.terms.clone()),
            purpose: start.purpose,
            read_only_if_held: start.read_only_if_held,
            only_command: start.only_command,
            handed_off_from: start.handed_off_from,
            automation: by.map(|by| by.automation.clone()),
            source,
            last_answer: by.and_then(|by| by.last_answer.clone()),
            item: by.and_then(|by| by.item.clone()),
        })
        .after_walk(start.walk);
    let mut as_asked = OpenOptions::interactive();
    as_asked.effort = start.effort;
    let mut task = None;
    if let Some(run) = run {
        // There is a task already, so what it changes can go to a worktree at once.
        manager = manager.placing_at_once();
        as_asked = run.options(as_asked)?;
        task = Some(match flow {
            Some(flow) => Begins::Workflow(Box::new(flow)),
            None => Begins::Task(Box::new(run.input(&as_asked))),
        });
    }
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
    Ok(Some((Arc::new(manager), opened.into(), task)))
}

/// What sees to it that `session` ends when nobody needs it, unless it is ending already.
/// From here on, what it asks waits for a terminal only as long as the user wants that.
fn staying(
    manager: &Arc<Manager>,
    session: Arc<dyn SessionHandle>,
    listener: &Listener,
    attendance: watch::Receiver<Attendance>,
    patience: Patience,
    newest: Newest,
) -> Option<Staying> {
    let closer = manager.closer(&session)?;
    // The session has this to its end, and must not keep what keeps the session.
    let config = Arc::downgrade(manager);
    closer.attended_by(attendance.clone(), move || {
        let manager = config.upgrade();
        manager.map(|now| now.on_ask_detached()).unwrap_or_default()
    });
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
        newest,
    })
}

/// What every session of this process is served with.
struct Host {
    home: PathBuf,
    /// What this process runs from.
    program: PathBuf,
    manager: Arc<Manager>,
    /// Cancelled by a signal to stop. For a moment there can be two sessions, and it is for
    /// both.
    stop: CancellationToken,
    /// The automation whose run this process is for.
    started_by: Option<StartedBy>,
    /// Whether that begins with a workflow.
    has_workflow: bool,
    /// Whether the session is the agent of a program, and ends with it.
    described: bool,
}

/// A session that clients can find, and nobody answers yet.
struct Published {
    session: Arc<dyn SessionHandle>,
    listener: Listener,
    file: Kept,
    record: HostRecord,
    next: Next,
}

/// A session that is being served.
struct Serving {
    session: Arc<dyn SessionHandle>,
    /// Over once the session has ended and its clients are told.
    served: JoinHandle<()>,
    /// Over once the owner is told what the session ended with.
    kept: JoinHandle<()>,
    next: Next,
}

impl Published {
    fn server(&self) -> Server {
        self.listener.server()
    }
}

impl Host {
    /// Let clients find the session that was `opened`, serve it, and tell whoever started
    /// this process that it has begun: with its `task`, when it has one.
    async fn announce(
        self: &Arc<Self>,
        opened: Opened,
        task: Option<Begins>,
    ) -> Result<Serving, Fail> {
        let published = self.publish(&opened.session).await?;
        published.server().started_with(opened.warnings.clone());
        let ready = Answer::Ready(Ready {
            session: opened.session.id(),
            socket: published.listener.path().to_path_buf(),
            warnings: opened.warnings,
            notes: opened.notes,
        });
        let unanswered = |error| failure("the session's process could not answer", &error);
        let nowhere = File::options().read(true).write(true).open("/dev/null");
        let nowhere = nowhere.map_err(unanswered)?;
        // Whoever started it closes its ends once it has the answer, and a write to one of
        // those would fail.
        dup2_stdin(&nowhere)
            .and_then(|()| dup2_stderr(&nowhere))
            .map_err(|error| unanswered(error.into()))?;
        // Before the task, whose commands run where this process is.
        let serving = self.serve(published);
        if let Some(task) = task {
            run::begin(&serving.session, task).await?;
        }
        answer_with(&ready).map_err(unanswered)?;
        dup2_stdout(&nowhere).map_err(|error| unanswered(error.into()))?;
        Ok(serving)
    }

    /// Open a socket for `session`, and say in a file where that is.
    async fn publish(
        self: &Arc<Self>,
        session: &Arc<dyn SessionHandle>,
    ) -> Result<Published, Fail> {
        let next = Next::default();
        let mover = Mover::new(Arc::clone(self), Arc::clone(&next));
        let frontend = crate::served_by(&self.manager);
        let mut server = Server::new(Arc::clone(session), frontend, SERVO_VERSION)
            .placed_by(Arc::new(mover))
            .lending(self.manager.attached_env(session));
        if let Some(closer) = self.manager.closer(session) {
            server = server.closed_by(closer);
        }
        let listener = server
            .listen(&socket_path())
            .map_err(|error| failure("the session's process could not listen", &error))?;
        let record = HostRecord {
            session: session.id(),
            pid: std::process::id(),
            protocol: PROTOCOL,
            version: SERVO_VERSION.to_owned(),
            program: self.program.clone(),
            socket: listener.path().to_path_buf(),
            cwd: session.cwd().unwrap_or_default(),
            title: session.title().map(|title| session.redact_text(&title)),
            state: HostState::Idle,
            since: keep::now(),
            line: None,
            agents: 0,
            surfaces: 0,
            attended: false,
            automation: self.started_by.is_some(),
            no_messages: self.manager.takes_no_messages(),
            waits_for: Vec::new(),
            wants_browser: false,
            news: None,
        };
        let file = {
            let (files, record) = (HostFiles::new(&self.home), record.clone());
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
        self.manager.before_release(session, move || {
            let file = kept.lock().unwrap_or_else(PoisonError::into_inner).take();
            let _ = file.map(HostFile::remove);
        });
        Ok(Published {
            session: Arc::clone(session),
            listener,
            file,
            record,
            next,
        })
    }

    /// Serve a session that clients can find, which is the one this process is for now.
    fn serve(&self, published: Published) -> Serving {
        let Published {
            session,
            listener,
            file,
            record,
            next,
        } = published;
        // Its commands resolve paths and read the config from where they run. The folder the
        // terminal was started in can be another one, and can be removed.
        if let Some(folder) = session.cwd() {
            let _ = std::env::set_current_dir(folder);
        }
        self.manager.log_panics(session.id());
        let attendance = listener.server().attendance();
        let (counted, seen) = (attendance.clone(), attendance.clone());
        let (manager, of) = (Arc::clone(&self.manager), Arc::clone(&session));
        let (statuses, whose) = (Arc::clone(&manager), Arc::clone(&of));
        let (store, whom) = (SessionStore::new(&self.home), session.id());
        let beside = Beside {
            ended: Arc::new(move |ended| {
                let _ = store.note_ended(&whom, &ended);
            }),
            surfaces: Box::new(move || counted.borrow().surfaces),
            attended: Box::new(move || seen.borrow().in_view > 0),
            closing: Box::new(move || manager.is_closing(&of)),
            needs: Box::new(move || need_of(&statuses.statuses(&whose).unwrap_or_default())),
            browser: self.manager.given().browser.clone(),
        };
        let kept = tokio::spawn(keep::keep(
            file,
            record,
            Arc::clone(&session),
            beside,
            self.telling(&session),
        ));
        let mut patience = match self.described {
            true => Patience::OF_A_PROGRAM,
            false => Patience::default(),
        };
        if let Some(empty) = EMPTY_STAYS.get() {
            patience.empty = *empty;
        }
        let staying = staying(
            &self.manager,
            Arc::clone(&session),
            &listener,
            attendance,
            patience,
            Newest::of(&self.home),
        );
        let stop = self.stop.clone();
        // Both are over only once the session is: its clients are told of the end before it
        // is done with it.
        let served = tokio::spawn(async move {
            match staying {
                Some(staying) => {
                    tokio::join!(listener.serve(), staying.keep(stop));
                }
                None => listener.serve().await,
            }
        });
        Serving {
            session,
            served,
            kept,
            next,
        }
    }

    /// What tells the owner about `session` while nobody shows it.
    fn telling(&self, session: &Arc<dyn SessionHandle>) -> Telling {
        let tui = self.manager.style(session).map(|(_, tui)| tui);
        let tui = tui.unwrap_or_default();
        let by: Option<Arc<dyn Notify>> = match tui.notify_detached {
            NotifyDetached::System => Some(Arc::new(Program::HERE)),
            NotifyDetached::Off => None,
        };
        let of = match &self.started_by {
            Some(automation) => notify::told_of(tui.shown.notifications, automation.tells),
            None => tui.shown.notifications,
        };
        let telling = Telling::new(by, of, &self.home);
        match self.has_workflow {
            true => telling.with_workflow(),
            false => telling,
        }
    }
}

/// What the first of `statuses` that waits for the owner needs of them. One that panics says
/// nothing, and the session goes on.
fn need_of(statuses: &[Arc<dyn StatusContribution>]) -> Option<OwnerNeed> {
    statuses.iter().find_map(|status| {
        catch_unwind(AssertUnwindSafe(|| status.needs_owner())).unwrap_or_default()
    })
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
