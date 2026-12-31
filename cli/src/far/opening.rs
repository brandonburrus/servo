//! Opening the sessions of the other machine, and letting go of them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use servo_agent_core::connection::{Client, RemoteSession};
use servo_agent_sdk::protocol::PermissionMode;
use servo_agent_sdk::protocol::connection::{ClientKind, Hello};
use servo_agent_sdk::protocol::rpc::{
    Answers, ListBranches, Need, OpenSession, OpenedSession, StartSession, TrustAnswer,
    TrustFolder, TrustNeed, Which,
};
use servo_agent_sdk::{
    CreateOpts, EndReason, Error, ForkOpts, Forked, ListFilter, Listing, ModelNames, Opened,
    Placed, Presentation, PromptAdornment, Reconnected, Result, ResumeOpts, ResumeTarget,
    SessionControl, SessionDriver as _, SessionHandle, SessionId, SessionLibrary as _,
    SessionOps as _, SessionRef as _, SessionSurfaces, Sessions, SlashCommandEntry, StartupAnswer,
    StartupQuestion, StartupStep, StatusContribution, Warning, display_safe,
};
use tokio::io::DuplexStream;

use super::asks;
use super::commands;
use super::link::{Came, Connection, Link};
use super::ssh::{self, Again};
use crate::args::{Fail, TerminalArgs};
use crate::host::{ENDS, LETS_GO, OpenHere, Own, within};
use crate::manager::failed;
use crate::version::VERSION as SERVO_VERSION;

/// How long the branch of a folder is taken for what it was. The terminal asks in its loop.
const BRANCH_HOLDS: Duration = Duration::from_secs(5);

/// A session that is open there and not on screen.
struct Ready {
    opened: OpenedSession,
    stream: DuplexStream,
}

/// What was said on the command line for the first session, and is asked for once.
#[derive(Default)]
struct First {
    asked: Option<OpenSession>,
    /// What it needs before it can be opened, once its machine has said so.
    needs: Option<TrustNeed>,
    ready: Option<Ready>,
    /// Said of how it opened, beside what its machine says.
    warning: Option<Warning>,
    name: Option<String>,
    /// The mode for a stored one. A new one starts in it.
    mode: Option<PermissionMode>,
}

/// The branch of a folder there, as it was last heard.
#[derive(Default)]
struct Branch {
    name: Option<String>,
    asked: Option<Instant>,
}

/// Opens every session on the machine at the other end of `link`.
pub(super) struct Far {
    link: Arc<Connection>,
    machine: String,
    first: Mutex<First>,
    /// What the owner said of the project, for the next session in it.
    trust: Mutex<Option<TrustAnswer>>,
    /// What was asked last about the project of a session that was picked from the list.
    picked: Mutex<Option<TrustNeed>>,
    open: OpenHere,
    branches: Arc<Mutex<HashMap<PathBuf, Branch>>>,
    own: Own,
    presentation: Presentation,
    names: ModelNames,
}

fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Far {
    /// Opens `asked` first, as `terminal` says, unless the person is to pick a session.
    pub(super) fn new(
        link: Link,
        machine: &str,
        asked: Option<OpenSession>,
        terminal: &TerminalArgs,
    ) -> Self {
        let stored = asked
            .iter()
            .any(|asked| matches!(asked.which, Which::Id(_)));
        let first = First {
            asked,
            name: terminal.name.clone(),
            mode: terminal.permissions.filter(|_| stored),
            ..First::default()
        };
        Self {
            link: Arc::new(Connection::new(link)),
            machine: machine.to_owned(),
            first: Mutex::new(first),
            trust: Mutex::default(),
            picked: Mutex::default(),
            open: OpenHere::default(),
            branches: Arc::default(),
            own: Own::default(),
            presentation: Presentation::default(),
            names: ModelNames::default(),
        }
    }

    /// The same with what this machine shows it in.
    pub(super) fn shown_as(
        mut self,
        own: Own,
        presentation: Presentation,
        names: ModelNames,
    ) -> Self {
        self.own = own.with_commands(|all| commands::of_the_terminal(&self.machine, all));
        self.presentation = presentation;
        self.names = names;
        self
    }

    pub(super) fn connection(&self) -> Arc<Connection> {
        Arc::clone(&self.link)
    }

    /// The folder that the session on screen works in.
    pub(super) fn folder(&self) -> Option<PathBuf> {
        self.open.newest().and_then(|session| session.cwd())
    }

    pub(super) fn link(&self) -> Arc<Link> {
        self.link.now()
    }

    /// Connect again without asking anybody for anything.
    pub(super) async fn connects_quietly(&self) -> Result<()> {
        let machine = &self.machine;
        match ssh::connect_again(machine, false).await {
            Ok(Again::Connected(link)) => {
                self.link.is(link);
                Ok(())
            }
            Ok(Again::NotYet) => Err(Error::Other(format!(
                "Lost the connection to {machine}. Trying again"
            ))),
            Ok(Again::Asks) => Err(Error::Other(format!(
                "Lost the connection to {machine}. Leave, and run servo --on {machine} to give SSH \
                 your passphrase"
            ))),
            Err(fail) => Err(failed(fail)),
        }
    }

    /// Open what was asked for first, or say what has to be asked about it.
    async fn open_first(&self) -> Result<Option<TrustNeed>> {
        let asked = held(&self.first).asked.clone();
        let Some(mut asked) = asked else {
            return Ok(None);
        };
        asked.answers = self.answers();
        match self.link.now().open(&asked).await? {
            Came::Opened { opened, stream } => {
                let mut first = held(&self.first);
                first.asked = None;
                first.ready = Some(Ready { opened, stream });
                Ok(None)
            }
            Came::Needs(Need::Trust(need)) => {
                held(&self.first).needs = Some(need.clone());
                Ok(Some(need))
            }
            Came::Needs(need) => Err(self.refused(&need, &asked.which)),
        }
    }

    pub(super) fn answers(&self) -> Answers {
        Answers::default().with_trust(held(&self.trust).clone())
    }

    /// Open `which` when nothing was opened for it before.
    async fn open(&self, which: Which) -> Result<Ready> {
        let asked = asks(which).with_answers(self.answers());
        match self.link.now().open(&asked).await? {
            Came::Opened { opened, stream } => Ok(Ready { opened, stream }),
            Came::Needs(need) => Err(self.refused(&need, &asked.which)),
        }
    }

    /// Why a session was not opened, and what its owner can do about it there.
    pub(super) fn refused(&self, need: &Need, which: &Which) -> Error {
        let machine = &self.machine;
        let session = match which {
            Which::Id(id) => format!("session {id}"),
            _ => "the session".to_owned(),
        };
        let stop = match which {
            Which::Id(id) => format!("end it there: ssh {machine}, then servo session stop {id}"),
            _ => format!("run servo there: ssh {machine}, then servo"),
        };
        failed(match need {
            Need::Provider => Fail::new(
                format!("Servo on {machine} has no model provider"),
                format!("set one up there: ssh {machine}, then servo"),
            ),
            Need::Trust(need) => Fail::new(
                format!(
                    "project {} on {machine} is not trusted",
                    need.root.display()
                ),
                format!("open it from a new terminal with servo --on {machine} to be asked"),
            ),
            Need::StopOld(old) => Fail::new(
                format!(
                    "{session} runs in Servo {}, which is too old to attach to",
                    display_safe(&old.version)
                ),
                stop,
            ),
            Need::Locked(holder) => {
                let by = holder.pid.map(|pid| format!(" {pid}")).unwrap_or_default();
                Fail::new(
                    format!("{session} is in use by process{by} on {machine}"),
                    "try again when that has ended",
                )
            }
            _ => Fail::new(
                format!("Servo on {machine} asks for something that this Servo does not know"),
                "update this one: servo update",
            ),
        })
    }

    /// Put `ready` on screen.
    async fn join(&self, ready: Ready) -> Result<(Arc<RemoteSession>, Opened)> {
        let hello = Hello::new(ClientKind::Surface, SERVO_VERSION).with_widgets(true);
        let connected = Client::over(ready.stream, hello).await?;
        let session = RemoteSession::join(connected).await?;
        self.open.remember(&session);
        if let Some(cwd) = session.cwd() {
            self.ask_branch(&cwd);
        }
        let opened = Opened::new(session.clone())
            .with_warnings(ready.opened.warnings)
            .with_notes(ready.opened.notes);
        Ok((session, opened))
    }

    /// What starts a session like `id`, if nobody wrote in that one yet.
    fn unused(&self, id: &SessionId) -> Option<StartSession> {
        let open = self.open.all();
        let session = open.iter().rev().find(|session| session.id() == *id)?;
        // The first message gives it one. What it stands at is not known any more.
        if session.title().is_some() {
            return None;
        }
        Some(StartSession::new(session.cwd()?).with_model(Some(session.model())))
    }

    /// Take the first session, if this is what opens it, with what was said for it alone.
    async fn first(&self) -> Result<Option<Opened>> {
        // Nobody asked what it needs yet when a surface opens it straight away.
        if held(&self.first).asked.is_some()
            && let Some(need) = self.open_first().await?
        {
            let trust = Need::Trust(need);
            return Err(self.refused(&trust, &Which::New(StartSession::default())));
        }
        let (ready, warning, name, mode) = {
            let mut first = held(&self.first);
            let Some(ready) = first.ready.take() else {
                return Ok(None);
            };
            (
                ready,
                first.warning.take(),
                first.name.take(),
                first.mode.take(),
            )
        };
        let (session, mut opened) = self.join(ready).await?;
        opened.warnings.extend(warning);
        if let Some(mode) = mode {
            session.set_permission_mode(mode).await?;
        }
        if let Some(name) = name
            && let Err(error) = session.rename(&name).await
        {
            opened.warnings.push(Warning::new(
                format!("the session was not named: {error}"),
                format!("/rename {name} names it once it has a message"),
            ));
        }
        Ok(Some(opened))
    }

    /// Ask in the background which branch `cwd` is on.
    fn ask_branch(&self, cwd: &Path) {
        {
            let mut branches = held(&self.branches);
            let branch = branches.entry(cwd.to_owned()).or_default();
            if branch.asked.is_some_and(|at| at.elapsed() < BRANCH_HOLDS) {
                return;
            }
            branch.asked = Some(Instant::now());
        }
        let (link, branches) = (self.link.now(), Arc::clone(&self.branches));
        let cwd = cwd.to_owned();
        tokio::spawn(async move {
            // What cannot be read has no branch, as in a folder of this machine.
            let found = link.call(&ListBranches::new(cwd.clone())).await;
            // One that is not heard of now is what it was.
            if link.is_lost() {
                return;
            }
            let name = found.ok().and_then(|found| found.current);
            held(&branches).entry(cwd).or_default().name = name;
        });
    }
}

/// The question about the project that `need` names, in the words of a start on its machine.
fn question(need: &TrustNeed) -> StartupQuestion {
    let why = need.why.as_deref().map(|why| format!(": {why}"));
    let why = why.unwrap_or_default();
    let root = need.root.display();
    let untrusted = format!("Project {root} is not trusted{why}.");
    let decline = match need.opens_without {
        true => "Decline and open without its config",
        false => "Decline and quit",
    };
    let (detail, asks) = match need.keys.is_empty() {
        true => (untrusted, "Trust this project?"),
        false => (
            format!("This config sets {}. {untrusted}", need.keys.join(", ")),
            "Trust this project and load its config?",
        ),
    };
    let choices = vec!["Trust".to_owned(), decline.to_owned()];
    StartupQuestion::new(detail, asks, choices)
}

#[async_trait]
impl Sessions for Far {
    /// The first one is what the command line says. Any after it is started from the one on
    /// screen, and works in its folder: `opts` can name only a folder of this machine.
    async fn create(&self, opts: CreateOpts) -> Result<Opened> {
        if let Some(first) = self.first().await? {
            return Ok(first);
        }
        let new = StartSession::new(self.folder().unwrap_or_default())
            .with_model(opts.model)
            .with_effort(opts.open.effort)
            .with_worktree(opts.worktree);
        let ready = self.open(Which::New(new)).await?;
        Ok(self.join(ready).await?.1)
    }

    async fn resume(&self, opts: ResumeOpts) -> Result<Opened> {
        let opened = match self.first().await? {
            Some(first) => first,
            None => {
                let ResumeTarget::Id(id) = opts.target else {
                    return Err(Error::Invalid("no session was named".to_owned()));
                };
                let id = SessionId::from(id);
                if self.open.shows(&id) {
                    return Err(Error::Locked(format!("session {id} is open here already")));
                }
                let ready = self.open(Which::Id(id)).await?;
                self.join(ready).await?.1
            }
        };
        if let Some(model) = &opts.model {
            opened.session.set_model(model).await?;
        }
        if let Some(effort) = &opts.open.effort {
            opened.session.set_reasoning(Some(effort.as_str())).await?;
        }
        Ok(opened)
    }

    /// All of them, since the one who asks looks for a name.
    async fn list(&self, _: ListFilter) -> Result<Listing> {
        Ok(self.stored().await?.listing)
    }

    async fn fork(&self, _: ForkOpts) -> Result<Forked> {
        Err(self.not_here("its sessions cannot be forked"))
    }

    /// The session says which models it has.
    fn models(&self) -> Vec<String> {
        Vec::new()
    }

    async fn close(&self, session: Arc<dyn SessionHandle>, _: EndReason) -> Result<()> {
        let remote = self.open.remote(&session)?;
        // Its host ends that one by itself, and would end what it goes on as.
        if remote.is_moved() {
            return within(LETS_GO, &remote, "answer", remote.leave()).await;
        }
        within(ENDS, &remote, "end", remote.stop()).await
    }

    /// The session goes on, whether its owner left or this terminal was lost.
    async fn leave(&self, session: Arc<dyn SessionHandle>, reason: EndReason) -> Result<()> {
        let remote = self.open.remote(&session)?;
        if reason == EndReason::Completed || remote.activity().ended {
            return within(LETS_GO, &remote, "answer", remote.leave()).await;
        }
        remote.hang_up(true);
        Ok(())
    }
}

impl Far {
    fn lost(&self) -> Error {
        let machine = &self.machine;
        Error::Other(format!(
            "Lost the connection to {machine}. The session goes on there."
        ))
    }

    fn not_here(&self, what: &str) -> Error {
        let machine = &self.machine;
        failed(Fail::new(
            format!("this terminal shows {machine}, so {what} from it"),
            format!("run servo there: ssh {machine}, then servo"),
        ))
    }
}

impl Drop for Far {
    fn drop(&mut self) {
        self.link.now().says_goodbye();
    }
}

#[async_trait]
impl SessionControl for Far {
    async fn startup(&self) -> Result<StartupStep> {
        Ok(match self.open_first().await? {
            Some(need) => StartupStep::Ask(question(&need)),
            None => StartupStep::ready(StartupAnswer::proceed()),
        })
    }

    async fn startup_in(&self, dir: &Path) -> Result<StartupStep> {
        let settled = self.link().call(&TrustFolder::new(dir.to_owned())).await?;
        *held(&self.picked) = settled.needs.clone();
        Ok(match settled.needs {
            Some(need) => StartupStep::Ask(question(&need)),
            None => StartupStep::ready(StartupAnswer::proceed()),
        })
    }

    async fn answer_startup(&self, accept: bool) -> Result<StartupAnswer> {
        let picked = held(&self.picked).take();
        if let Some(need) = picked {
            if !accept && !need.opens_without {
                return Ok(StartupAnswer::stop());
            }
            // It is said when the session is opened, which is what the answer is for.
            *held(&self.trust) = Some(TrustAnswer::new(accept, need.digest));
            return Ok(StartupAnswer::proceed());
        }
        let Some(need) = held(&self.first).needs.take() else {
            return Ok(StartupAnswer::proceed());
        };
        if !accept && !need.opens_without {
            return Ok(StartupAnswer::stop());
        }
        *held(&self.trust) = Some(TrustAnswer::new(accept, need.digest));
        if self.open_first().await?.is_some() {
            return Err(failed(Fail::new(
                "the project content changed while waiting for the trust answer",
                "run servo again to review the current project content",
            )));
        }
        if !accept {
            let (root, machine) = (need.root.display(), &self.machine);
            held(&self.first).warning = Some(Warning::new(
                format!("project {root} is not trusted, so its config was not loaded"),
                format!("to trust it, open it again with servo --on {machine}"),
            ));
        }
        Ok(StartupAnswer::proceed())
    }

    fn is_cut_off(&self) -> bool {
        self.link.now().is_lost()
    }

    async fn reconnect(&self, id: &SessionId, may_ask: bool) -> Result<Reconnected> {
        // One that opened no session may have been left.
        if self.is_cut_off() {
            match ssh::connect_again(&self.machine, may_ask).await {
                Ok(Again::Connected(link)) => self.link.is(link),
                Ok(Again::NotYet) => return Ok(Reconnected::NotYet),
                Ok(Again::Asks) => return Ok(Reconnected::Asks),
                Err(fail) => return Err(failed(fail)),
            }
        }
        let opened = async {
            let ready = match (self.open(Which::Id(id.clone())).await, self.unused(id)) {
                // Nothing keeps one that nobody wrote in once the terminal is gone.
                (Err(_), Some(anew)) if !self.is_cut_off() => self.open(Which::New(anew)).await?,
                (ready, _) => ready?,
            };
            self.join(ready).await
        };
        match opened.await {
            Ok((_, opened)) => Ok(Reconnected::Opened(opened)),
            // It went again meanwhile.
            Err(_) if self.is_cut_off() => Ok(Reconnected::NotYet),
            Err(error) => Err(error),
        }
    }

    async fn before_first_send(&self, session: &Arc<dyn SessionHandle>) -> Result<Placed> {
        // The terminal asks this too when a session says no more, to hear why.
        if self.is_cut_off() {
            return Err(self.lost());
        }
        let settled = self.open.remote(session)?.place().await?;
        let Some(moved) = settled.moved else {
            return Ok(Placed::Kept { note: settled.note });
        };
        let ready = self.open(Which::Id(moved.session_id.clone())).await?;
        let (next, _) = self.join(ready).await?;
        next.was_typed_in(session.id());
        let note = settled
            .note
            .unwrap_or_else(|| format!("this session goes on as {}", moved.session_id));
        let opened = Opened::new(next).with_warnings(moved.warnings);
        Ok(Placed::Moved { opened, note })
    }
}

impl SessionSurfaces for Far {
    /// How a terminal looks is its own machine's, whatever folder it shows.
    fn presentation(&self, _: &Path) -> Presentation {
        self.presentation.clone()
    }

    fn model_names(&self, _: &Path) -> ModelNames {
        self.names.clone()
    }

    fn branch(&self, cwd: &Path) -> Option<String> {
        self.ask_branch(cwd);
        held(&self.branches).get(cwd)?.name.clone()
    }

    fn slash_commands(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<SlashCommandEntry>>> {
        let session = self.open.remote(session).ok()?;
        Some(self.own.commands_with(&session))
    }

    fn prompt_adornments(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<dyn PromptAdornment>>> {
        Some(self.open.remote(session).ok()?.prompt_adornments())
    }

    fn statuses(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<dyn StatusContribution>>> {
        let session = self.open.remote(session).ok()?;
        Some(self.own.statuses_with(&session))
    }
}

#[cfg(test)]
pub(super) mod tests;
