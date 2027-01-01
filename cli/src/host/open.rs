//! Finding the host of a session, or starting one.

use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use servo_agent_core::connection::{Client, Connected, RemoteSession};
use servo_agent_core::host::{HostFiles, HostRecord, HostState};
use servo_agent_core::{ConfigOverride, ProjectConfigPolicy, SessionStore, StoreError};
use servo_agent_plugin_sdk::protocol::connection::{ClientKind, Hello};
use servo_agent_plugin_sdk::{
    Error, PermissionMode, ReasoningEffort, Result, SessionDriver as _, SessionId, SessionRef as _,
    Warning, WorktreeChoice,
};
use tokio::net::UnixStream;
use tokio::process::Command;
use tokio::sync::OnceCell;
use tokio::time::timeout;

use super::start::{Asked, Launched, Start, launch};
use super::{NAME, Runs, blocking, early};
use crate::args::Fail;
use crate::manager::failed;
use crate::sessions::stopping::stop_idle;
use crate::update::version::Version;
use crate::version::VERSION as SERVO_VERSION;
use crate::{servo_paths, sessions};

/// How long a host may take to be ready, and how long a session that another process has is
/// waited for.
///
/// Many tests start hosts at once, and on a busy disk each takes close to ten seconds, so there
/// it only ends a test that hangs.
const PATIENCE: Duration = Duration::from_secs(if cfg!(test) { 60 } else { 10 });

/// How long a host may take that makes a worktree first, which git needs its time for: the
/// worktree plugin gives up on one of its commands after a minute.
const PATIENCE_WITH_GIT: Duration = Duration::from_secs(3 * 60);

/// How long a session that runs may take over what it is told, before it is asked whether it
/// is at work.
const MOMENT: Duration = Duration::from_secs(1);

/// What to do about a process that was found where a session's own should be. Its number is in
/// what went wrong.
pub(crate) const CHECK_IT: &str =
    "ps -p with its number shows what a process is; end it yourself if it is Servo's";

/// How long to wait before a session that another process has is looked at again.
const NEXT_LOOK: Duration = Duration::from_millis(50);

/// What starts a host from `program`.
pub(super) fn command(program: &Path) -> std::result::Result<Command, Fail> {
    let mut host = Command::new(program);
    host.arg0(NAME);
    // It moves to the folder of its session, and these must not move with it.
    for (name, path) in servo_paths::relative(|name| std::env::var_os(name)) {
        let path = std::path::absolute(path)
            .map_err(|error| Fail::new(error.to_string(), super::start::HINT))?;
        host.env(name, path);
    }
    Ok(host)
}

/// What went wrong when there is no copy to start a host from.
pub(super) const NO_COPY: &str = "the program of the session's process could not be prepared";

/// The hosts of one Servo home.
pub(crate) struct Hosts {
    home: PathBuf,
    /// What connects to them.
    client: ClientKind,
    /// Whether that draws what widgets show.
    widgets: AtomicBool,
    /// The program a host is started from, by way of a copy that no update changes.
    program: PathBuf,
    runs: OnceCell<Runs>,
    patience: Duration,
}

/// A session that was reached, with what there is to say of how it was opened.
#[derive(Debug)]
pub(crate) struct Reached<J = Arc<RemoteSession>> {
    pub(crate) session: J,
    pub(crate) warnings: Vec<Warning>,
    pub(crate) notes: Vec<String>,
}

/// A run that goes on in its host, with what there is to say of how its session was opened.
#[derive(Debug)]
pub(crate) struct Begun {
    pub(crate) session: SessionId,
    pub(crate) warnings: Vec<Warning>,
    pub(crate) notes: Vec<String>,
}

/// What a connection to a host becomes, for whoever opens its session.
///
/// Of the errors in both, the inner one is of a host that has ended meanwhile, and the outer
/// one is there to stay.
pub(crate) trait Joining: Sized + Send + Sync {
    /// Greet the host of `id` at the other end of `stream`.
    fn greet(
        stream: UnixStream,
        hello: Hello,
        id: &SessionId,
    ) -> impl Future<Output = Result<Result<Self>>> + Send;

    /// Tell a session that ran before, in `host`, what `start` has for it, and give back what
    /// to say of that.
    fn tell(
        &self,
        hosts: &Hosts,
        host: &HostRecord,
        start: &Start,
    ) -> impl Future<Output = Result<Result<Vec<Warning>>>> + Send;
}

impl Hosts {
    pub(crate) fn new(home: PathBuf, program: PathBuf) -> Self {
        Self {
            home,
            client: ClientKind::Surface,
            widgets: AtomicBool::new(false),
            program,
            runs: OnceCell::new(),
            patience: PATIENCE,
        }
    }

    pub(crate) fn home(&self) -> &Path {
        &self.home
    }

    /// These hosts for a client that is a `client`.
    pub(super) fn of(self, client: ClientKind) -> Self {
        Self { client, ..self }
    }

    /// These hosts for a surface that draws what widgets show.
    pub(super) fn with_widgets(self) -> Self {
        self.draw_widgets(true);
        self
    }

    /// Say whether the surface draws what widgets show, for the sessions it opens from now on.
    pub(crate) fn draw_widgets(&self, draws: bool) {
        self.widgets.store(draws, Ordering::Relaxed);
    }

    /// The same hosts for a look at a session from somewhere else, which nobody is at.
    pub(crate) fn for_preview(&self) -> Self {
        Self::new(self.home.clone(), self.program.clone()).of(ClientKind::Preview)
    }

    /// Open the stored session `id` as it was left, for somebody who only has something to
    /// tell it.
    pub(crate) async fn open_stored(
        &self,
        id: SessionId,
        overrides: Vec<ConfigOverride>,
        project: ProjectConfigPolicy,
    ) -> Result<Reached> {
        let session = Asked::Stored { id, model: None };
        let start = Start::plain(session, overrides.into(), project);
        self.open(&start, true).await
    }

    /// The session `id` in the host it has, or nothing when no process has it. None is
    /// started for it, and one that is ending is waited for: its hooks can take minutes.
    pub(crate) async fn running(&self, id: &SessionId) -> Result<Option<Arc<RemoteSession>>> {
        let mut give_up = None;
        loop {
            let mut unreached = None;
            match self.record(id).await? {
                Some(host) if host.state == HostState::Ending => give_up = None,
                Some(host) => match self.reach(id, &host.socket, host.pid).await? {
                    Ok(session) => return Ok(Some(session)),
                    Err(error) => unreached = Some(error),
                },
                None if self.holder(id).await?.is_none() => return Ok(None),
                None => {}
            }
            // As for one that is opened: its host starts or ends right now, or it is in a
            // process that is no host.
            let give_up = give_up.get_or_insert_with(|| Instant::now() + self.patience);
            if Instant::now() >= *give_up {
                return Err(match unreached {
                    Some(error) => error,
                    None => self.held(id).await?,
                });
            }
            tokio::time::sleep(NEXT_LOOK).await;
        }
    }

    /// Open the session `start` asks for: in the host it has, or else in a new one.
    ///
    /// `first` is whether the command line asked for this one. How a session asks before it
    /// runs a command was chosen in it, so one that runs keeps that when a terminal goes to
    /// it later.
    pub(super) async fn open(&self, start: &Start, first: bool) -> Result<Reached> {
        self.open_as(start, first).await
    }

    /// [`Self::open`] for whoever makes something else of the connection.
    pub(crate) async fn open_as<J: Joining>(
        &self,
        start: &Start,
        first: bool,
    ) -> Result<Reached<J>> {
        let Asked::Stored { id, .. } = &start.session else {
            return self.launch(start).await?.map_err(|lost| {
                let taken = || "the new session is in use by another process".to_owned();
                lost.unwrap_or_else(|| Error::Other(taken()))
            });
        };
        let mut give_up = None;
        let (mut looked, mut started) = (false, false);
        loop {
            let mut unreached = None;
            if let Some(host) = self.host_of(id).await? {
                // The commands of a program's agent run in one program, which is another then.
                if start.given.agent.is_some() {
                    return Err(self.held(id).await?);
                }
                // Nothing is lost when one of an older Servo makes way for this one.
                // One that does not end is joined as it is.
                if is_older(&host) && stop_idle(&self.home, &host).await.unwrap_or(false) {
                    continue;
                }
                match self.join(&host, start, first).await? {
                    Ok(joined) => return Ok(joined),
                    Err(error) => unreached = Some(error),
                }
            } else if !looked || self.holder(id).await?.is_none() {
                // Whether another process has the session is found out by the host. To test
                // it here first could refuse the session to one that is just starting.
                match self.launch(start).await? {
                    Ok(opened) => return Ok(opened),
                    // Somebody ended it at once. One that ends each time does so by itself.
                    Err(Some(error)) if started => return Err(error),
                    Err(lost) => (started, unreached) = (lost.is_some(), lost),
                }
            }
            // Its host starts or ends right now, or it is in a process that is no host. That is
            // known from here on, and to find out can have taken longer than it is waited for.
            let give_up = give_up.get_or_insert_with(|| Instant::now() + self.patience);
            if Instant::now() >= *give_up {
                return Err(match unreached {
                    Some(error) => error,
                    None => self.held(id).await?,
                });
            }
            looked = true;
            tokio::time::sleep(NEXT_LOOK).await;
        }
    }

    /// Join the session `id` in the host that has it, and change nothing in it.
    pub(crate) async fn join_as_is<J: Joining>(&self, id: &SessionId) -> Result<J> {
        match self.host_of(id).await? {
            Some(host) => self.reach(id, &host.socket, host.pid).await?,
            None => Err(Error::Other(format!("session {id} is over already"))),
        }
    }

    /// Start a host for the run that `start` has, and leave it to itself once it has the
    /// task. There is none when another process has the session.
    ///
    /// The start can wait for its owner at the keychain, so it has as long as it takes. Only
    /// from a screen, which cannot say what is waited for, it has a limit.
    pub(crate) async fn begin(&self, start: &Start) -> std::result::Result<Option<Begun>, Fail> {
        let from_screen = start.run.as_ref().is_some_and(|run| run.from_screen);
        let limit = match from_screen {
            // Its config may ask for a worktree.
            true => PATIENCE_WITH_GIT,
            false => Duration::MAX,
        };
        match self.start(start, limit).await? {
            Launched::Locked => Ok(None),
            Launched::Ready(starting, ready) => {
                starting.let_go();
                Ok(Some(Begun {
                    session: ready.session,
                    warnings: ready.warnings,
                    notes: ready.notes,
                }))
            }
        }
    }

    /// Start a host and connect to it.
    ///
    /// The inner error is nothing when another process has the session, and otherwise of a
    /// host that ended as soon as it had started.
    async fn launch<J: Joining>(
        &self,
        start: &Start,
    ) -> Result<std::result::Result<Reached<J>, Option<Error>>> {
        match self.start(start, patience(start)).await.map_err(failed)? {
            Launched::Locked => Ok(Err(None)),
            Launched::Ready(starting, ready) => {
                let pid = starting.pid();
                let reached = self.reach(&ready.session, &ready.socket, pid).await?;
                let session = match reached {
                    Ok(session) => session,
                    Err(error) => return Ok(Err(Some(error))),
                };
                starting.let_go();
                Ok(Ok(Reached {
                    session,
                    warnings: ready.warnings,
                    notes: ready.notes,
                }))
            }
        }
    }

    /// The copy that hosts are started from, made when there is none yet.
    async fn kept(&self) -> std::result::Result<&Runs, Fail> {
        let runs = || Runs::from(&self.home, self.program.clone(), NO_COPY);
        self.runs.get_or_try_init(runs).await
    }

    /// Have every host that is started from here run the program that is there now, whatever
    /// takes its place later.
    pub(crate) async fn keep_program(&self) -> std::result::Result<(), Fail> {
        self.kept().await.map(drop)
    }

    /// Start a host, and wait up to `limit` for what it answers.
    async fn start(&self, start: &Start, limit: Duration) -> std::result::Result<Launched, Fail> {
        if start.given.agent.is_some() {
            // No update puts another program in the place of what a program has with it.
            return launch(command(&self.program)?, start, limit).await;
        }
        if !start.speaks()
            && let Some((early, runs)) = early::take(&self.home, &self.program).await
        {
            // Whatever is started from here later runs the same program.
            let _ = self.runs.set(runs);
            return early.open(start, limit).await;
        }
        launch(command(&self.kept().await?.program)?, start, limit).await
    }

    /// Join the session of `host`, and tell it what `start` has for a session that runs.
    ///
    /// The inner error is of a host that has ended meanwhile, and the outer one is there to
    /// stay.
    async fn join<J: Joining>(
        &self,
        host: &HostRecord,
        start: &Start,
        first: bool,
    ) -> Result<Result<Reached<J>>> {
        let id = &host.session;
        if let Some(flag) = whole(start).filter(|_| first) {
            return Err(failed(Fail::new(
                format!("session {id} runs already, so {flag} cannot be put on it"),
                format!("end it with servo session stop {id}, then resume it with {flag}"),
            )));
        }
        let session: J = match self.reach(id, &host.socket, host.pid).await? {
            Ok(session) => session,
            Err(error) => return Ok(Err(error)),
        };
        let mut warnings = Vec::new();
        if !start.given.overrides.is_empty() {
            let flag = if start.given.simple { "--simple" } else { "-c" };
            warnings.push(Warning::new(
                format!("this session runs already, so {flag} changes nothing in it"),
                format!("end it with servo session stop {id}, then resume it with {flag}"),
            ));
        }
        match session.tell(self, host, start).await? {
            Ok(told) => warnings.extend(told),
            Err(error) => return Ok(Err(error)),
        }
        Ok(Ok(Reached {
            session,
            warnings,
            notes: Vec::new(),
        }))
    }

    /// Connect to the host of `id`: the process `pid`, which says that it listens at
    /// `socket`. The errors are as for [`Self::join`].
    async fn reach<J: Joining>(
        &self,
        id: &SessionId,
        socket: &Path,
        pid: u32,
    ) -> Result<Result<J>> {
        let stream = match Client::dial(&self.home, socket, pid).await {
            Ok(stream) => stream,
            Err(Error::Invalid(why)) => {
                return Err(failed(Fail::new(
                    format!("session {id} runs, but is not connected to: {why}"),
                    CHECK_IT,
                )));
            }
            Err(error) => return Ok(Err(error)),
        };
        // Only a person's screen has something to lend.
        let env = (self.client == ClientKind::Surface).then(super::surface_env);
        let hello = Hello::new(self.client, SERVO_VERSION)
            .with_env(env)
            .with_widgets(self.widgets.load(Ordering::Relaxed));
        match timeout(PATIENCE, J::greet(stream, hello, id)).await {
            Ok(Ok(Err(Error::Timeout(_)))) | Err(_) => Err(silent(id, pid)),
            Ok(joined) => joined,
        }
    }

    /// Whether `host` still has its session, and is not about to let it go.
    async fn runs(&self, host: &HostRecord) -> Result<bool> {
        let now = self.host_of(&host.session).await?;
        Ok(now.is_some_and(|now| now.socket == host.socket))
    }

    /// Every host that runs, unless that cannot be read.
    pub(super) async fn all(&self) -> Option<Vec<HostRecord>> {
        let files = HostFiles::new(&self.home);
        let found = tokio::task::spawn_blocking(move || files.list()).await;
        Some(found.ok()?.ok()?.hosts)
    }

    /// The host of `id`, unless it has none or that one is ending.
    pub(crate) async fn host_of(&self, id: &SessionId) -> Result<Option<HostRecord>> {
        let host = self.record(id).await?;
        Ok(host.filter(|host| host.state != HostState::Ending))
    }

    /// What the host of `id` says of itself, if it has one.
    async fn record(&self, id: &SessionId) -> Result<Option<HostRecord>> {
        let (files, id) = (HostFiles::new(&self.home), id.clone());
        let found = move || files.find(&id);
        let found = blocking("the session's process could not be looked for", found).await;
        found.map_err(failed)
    }

    /// The process that has the session `id`.
    pub(crate) async fn holder(&self, id: &SessionId) -> Result<Option<u32>> {
        let (store, id) = (SessionStore::new(&self.home), id.clone());
        let holder = move || match store.holder(&id) {
            Err(StoreError::NotFound(_)) => Ok(None),
            holder => holder,
        };
        blocking("the session could not be looked for", holder)
            .await
            .map_err(failed)
    }

    /// Why the session `id` cannot be opened while another process has it.
    pub(super) async fn held(&self, id: &SessionId) -> Result<Error> {
        let pid = self.holder(id).await?;
        if let Some(pid) = pid
            && let Some(top) = self.above(id, pid).await?
        {
            let agent = Fail::new(
                format!("session {id} is an agent that runs in session {top} (pid {pid})"),
                format!(
                    "servo session resume {top} opens that session, and /agents there shows it"
                ),
            );
            return Ok(Error::Locked(agent.message()));
        }
        let locked = StoreError::SessionLocked {
            id: id.clone(),
            pid,
        };
        Ok(Error::Locked(sessions::fail(locked).message().to_owned()))
    }

    /// The session that the agent `id` runs in, or nothing when it is no agent, when no
    /// process has it, and when it is open by itself.
    pub(super) async fn runs_in(&self, id: &SessionId) -> Result<Option<SessionId>> {
        let (store, of) = (SessionStore::new(&self.home), id.clone());
        let is_agent = move || Ok::<_, StoreError>(store.parent_of(&of).is_some());
        // Only an agent is looked at: that takes its lock for a moment.
        let is_agent = blocking("the session could not be looked for", is_agent).await;
        if !is_agent.map_err(failed)? {
            return Ok(None);
        }
        match self.holder(id).await? {
            Some(pid) => self.above(id, pid).await,
            None => Ok(None),
        }
    }

    /// The session above the agent `id` whose host is the process `pid`, which has the agent
    /// too. An agent has no host of its own, and somebody can also have opened it by itself.
    async fn above(&self, id: &SessionId, pid: u32) -> Result<Option<SessionId>> {
        let (store, hosts) = (SessionStore::new(&self.home), HostFiles::new(&self.home));
        let id = id.clone();
        let above = move || {
            let mut passed = vec![id];
            // A log that was tampered with can name its parents in a circle.
            while let Some(parent) = passed.last().and_then(|id| store.parent_of(id))
                && !passed.contains(&parent)
            {
                let host = hosts.find(&parent).ok().flatten();
                if host.is_some_and(|host| host.pid == pid && host.state != HostState::Ending) {
                    return Ok(Some(parent));
                }
                passed.push(parent);
            }
            Ok::<_, StoreError>(None)
        };
        let what = "the session that runs the agent could not be looked for";
        blocking(what, above).await.map_err(failed)
    }
}

/// The session as a terminal holds one of its own process.
impl Joining for Arc<RemoteSession> {
    async fn greet(stream: UnixStream, hello: Hello, id: &SessionId) -> Result<Result<Self>> {
        let connected = match Client::over(stream, hello).await {
            Ok(connected) => connected,
            Err(error) => return Ok(Err(error)),
        };
        let other = matches!(connected, Connected::Incompatible { .. });
        match RemoteSession::join(connected).await {
            Err(error) if other => Err(failed(Fail::new(
                error.message(),
                format!("resume it with that version, or end it with servo session stop {id}"),
            ))),
            joined => Ok(joined),
        }
    }

    async fn tell(
        &self,
        hosts: &Hosts,
        host: &HostRecord,
        start: &Start,
    ) -> Result<Result<Vec<Warning>>> {
        let model = match &start.session {
            Asked::Stored { model, .. } => model.as_deref(),
            Asked::New { .. } => None,
        };
        let effort = start.effort.as_ref();
        // What is only changed between two turns.
        let late = [model.map(|_| "-m"), effort.map(|_| "--effort")];
        let late: Vec<&str> = late.into_iter().flatten().collect();
        let mut told = pin!(tell(self, start.permissions, model, effort));
        let give_up = Instant::now() + PATIENCE;
        loop {
            match timeout(MOMENT, &mut told).await {
                Ok(Ok(())) => return Ok(Ok(Vec::new())),
                Ok(Err(error)) => {
                    // What ended took its file away before it refused this. One that was
                    // killed is gone in a moment.
                    let runs = async {
                        if hosts.runs(host).await? {
                            tokio::time::sleep(NEXT_LOOK).await;
                        }
                        hosts.runs(host).await
                    };
                    let runs = runs.await;
                    if matches!(runs, Ok(false)) {
                        return Ok(Err(error));
                    }
                    unshown(self).await;
                    return Err(runs.err().unwrap_or(error));
                }
                Err(_) if !late.is_empty() && self.activity().busy => {
                    return Ok(Ok(vec![Warning::new(
                        format!(
                            "this session is at work, and takes {} once that is done",
                            late.join(" and ")
                        ),
                        "interrupt it to have the change at once",
                    )]));
                }
                Err(_) if Instant::now() >= give_up => {
                    unshown(self).await;
                    return Err(silent(&host.session, host.pid));
                }
                Err(_) => {}
            }
        }
    }
}

/// Whether `host` is of an older Servo than this one.
fn is_older(host: &HostRecord) -> bool {
    Version::running().is_some_and(|own| Version::parse(&host.version).is_some_and(|it| it < own))
}

/// Tell a session that runs what the command line has for it.
///
/// All of it is sent at once. A session that is at work changes its model and its effort
/// only after that, and dropping this then takes neither back.
async fn tell(
    session: &RemoteSession,
    mode: Option<PermissionMode>,
    model: Option<&str>,
    effort: Option<&ReasoningEffort>,
) -> Result<()> {
    let mode = async {
        match mode {
            Some(mode) => session.set_permission_mode(mode).await,
            None => Ok(()),
        }
    };
    let model = async {
        match model {
            Some(model) => session.set_model(model).await.map(drop),
            None => Ok(()),
        }
    };
    let effort = async {
        match effort {
            Some(effort) => session.set_reasoning(Some(effort.as_str())).await.map(drop),
            None => Ok(()),
        }
    };
    tokio::try_join!(mode, model, effort).map(drop)
}

/// What to say of the session `id` when its process `pid` does not answer.
fn silent(id: &SessionId, pid: u32) -> Error {
    failed(Fail::new(
        format!("session {id} runs, but its process {pid} does not answer"),
        format!("end it with servo session stop {id}, then resume it"),
    ))
}

/// How long the host that `start` is for may take to be ready.
fn patience(start: &Start) -> Duration {
    match &start.session {
        Asked::New {
            worktree: WorktreeChoice::New(_),
            ..
        } => PATIENCE_WITH_GIT,
        // Each of them has a while of its own to start.
        _ if !start.given.plugins.is_empty() => PATIENCE_WITH_GIT,
        // The definition can ask for a worktree as well.
        Asked::New { .. } if start.agent.is_some() => PATIENCE_WITH_GIT,
        _ => PATIENCE,
    }
}

/// What `start` asks of a whole session that only a new process can give it: a session that
/// runs would go on without it while the person takes it to be in force.
fn whole(start: &Start) -> Option<&'static str> {
    let asked = [
        (start.read_only, "--read-only"),
        (start.agent.is_some(), "--agent"),
        (start.given.simple, "--simple"),
        (!start.given.plugins.is_empty(), "--plugin"),
    ];
    asked
        .into_iter()
        .find_map(|(asked, flag)| asked.then_some(flag))
}

/// Take leave of a session that is not going to be shown. A connection that only ends is a
/// terminal that was lost, for which a session may have to end.
async fn unshown(session: &RemoteSession) {
    let _ = timeout(MOMENT, session.leave()).await;
}

#[cfg(test)]
mod tests;
