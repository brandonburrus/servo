//! The sessions of a terminal, each in a process of its own.

mod new_mode;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use async_trait::async_trait;
use servo_agent_core::connection::RemoteSession;
use servo_agent_core::host::{HostRecord, HostState};
use servo_agent_core::{OnDisconnect, StoreError};
use servo_agent_plugin_sdk::{
    CreateOpts, Dictation, EndReason, Error, FileDiff, ForkChanges, ForkOpts, ForkStart, Forked,
    ListFilter, Listing, ModelNames, Opened, Placed, Presentation, PromptAdornment,
    ReasoningEffort, Result, ResumeOpts, ResumeTarget, SessionControl, SessionHandle, SessionId,
    SessionLibrary as _, SessionRef as _, SessionSurfaces, SessionWaits, Sessions,
    SlashCommandEntry, StartupAnswer, StartupStep, StatusContribution, Taken, TurnHold, Warning,
};

use self::new_mode::NewMode;
pub(crate) use self::new_mode::TOLD_FILE;
use super::early;
use super::here::{ENDS, LETS_GO, OpenHere, Own, within};
use super::library::Library;
use super::news::Told;
use super::open::{Hosts, Reached};
use super::start::{Asked, Start};
use crate::args::Resume;
use crate::manager::{Manager, failed, workspace};
use crate::sessions::running;
use crate::update::admin::{MOVES, Updates};
use crate::update::daily::Daily;
use crate::update::version::Version;
use crate::{assemble, sessions};

/// Opens every session in its host. Everything else is `manager`'s, which opens none.
pub(crate) struct Hosted {
    manager: Arc<Manager>,
    hosts: Arc<Hosts>,
    library: Arc<Library>,
    own: Arc<Mutex<Own>>,
    open: OpenHere,
    /// What it has told of the sessions of other hosts.
    told: Mutex<Told>,
    newer: Daily,
    new_mode: NewMode,
    updates: Arc<Updates>,
}

impl Hosted {
    pub(super) fn new(manager: Arc<Manager>, hosts: Hosts, own: Own) -> Self {
        let hosts = Arc::new(hosts);
        let updates = Updates::new(Manager::clone(&manager), Arc::clone(&hosts));
        let library = Library::new(Arc::clone(&hosts), manager.projects().clone());
        Self {
            manager,
            hosts,
            library: Arc::new(library),
            own: Arc::new(Mutex::new(own)),
            open: OpenHere::default(),
            told: Mutex::default(),
            newer: Daily::default(),
            new_mode: NewMode::default(),
            updates: Arc::new(updates),
        }
    }

    /// The sessions there are to choose among.
    pub(crate) fn library(&self) -> Arc<Library> {
        Arc::clone(&self.library)
    }

    /// What replaces the program that the terminal runs.
    pub(crate) fn updates(&self) -> Arc<Updates> {
        Arc::clone(&self.updates)
    }

    /// The version that the newest session of this terminal is to go on in, if it or the
    /// terminal is of an older one.
    async fn there(&self) -> Option<Version> {
        let there = self.updates.there().await?;
        let own = Version::running()?;
        // An older one may not be able to open what this one wrote.
        if there != own {
            return (there > own).then_some(there);
        }
        let session = self.open.newest()?.id();
        let host = self.hosts.host_of(&session).await.ok()??;
        (Version::parse(&host.version)? < there).then_some(there)
    }

    /// Open `session`, which works in `dir` if that is known and is for `purpose`, and
    /// remember it as one of this terminal's.
    async fn reached(
        &self,
        session: Asked,
        dir: Option<&Path>,
        effort: Option<ReasoningEffort>,
        purpose: Purpose,
    ) -> Result<Opened> {
        let asked = self.manager.first();
        let first = asked.is_some();
        let asked = asked.unwrap_or_default();
        let start = Start {
            permissions: asked.permissions.mode,
            effort,
            read_only: asked.read_only,
            purpose: purpose.of,
            read_only_if_held: purpose.read_only,
            only_command: purpose.only_command,
            handed_off_from: purpose.handed_off_from,
            name: asked.name,
            base: asked.base,
            agent: asked.agent,
            walk: self.manager.startup_walk(),
            ..self.library.start_in(session, dir)
        };
        let others = async {
            match first {
                true => self.hosts.all().await.unwrap_or_default(),
                false => Vec::new(),
            }
        };
        let (reached, others) = tokio::join!(self.hosts.open(&start, first), others);
        let Reached {
            session,
            warnings,
            mut notes,
        } = reached?;
        early::end();
        session.on_unread(self.manager.log_unread(session.id()));
        self.manager.note_opened();
        // One that cannot be marked is only shown as new for longer.
        let _ = self.library.mark_seen(&session.id()).await;
        notes.extend(running::others(&others, &session.id()));
        self.open.remember(&session);
        Ok(Opened::new(session)
            .with_warnings(warnings)
            .with_notes(notes))
    }

    /// Take over what `answer` brings of the terminal's own. The plugins were loaded again for
    /// it, and what those contribute belongs together: the key starts the microphone that
    /// `/voice` sets up and whose status is shown.
    fn take_own(&self, answer: &StartupAnswer) {
        if let (Some(commands), Some(statuses), Some(dictations)) =
            (&answer.commands, &answer.statuses, &answer.dictations)
        {
            *self.own() = Own::of(commands, statuses, dictations);
        }
    }

    fn own(&self) -> MutexGuard<'_, Own> {
        self.own.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Go to the folder of a session that is open here if a command in a host removed the one
    /// this process stands in, from which it could read no config and open no session.
    fn leave_removed_folder(&self) {
        if std::env::current_dir().is_ok() {
            return;
        }
        let open = self.open.all();
        let mut folders = open.iter().filter_map(|session| session.cwd());
        if let Some(folder) = folders.find(|folder| folder.is_dir()) {
            let _ = std::env::set_current_dir(folder);
        }
    }
}

/// What a session is opened for.
#[derive(Default)]
struct Purpose {
    /// What a plugin opens it for.
    of: Option<String>,
    /// Whether it only reads where that can be enforced.
    read_only: bool,
    /// The one command that its model can run.
    only_command: Option<String>,
    /// The session whose handoff its first message is.
    handed_off_from: Option<SessionId>,
}

#[async_trait]
impl Sessions for Hosted {
    /// Of `opts.open` only the effort is sent: a terminal opens sessions as a person's, which
    /// is what a host opens.
    async fn create(&self, opts: CreateOpts) -> Result<Opened> {
        let dir = opts.cwd.clone();
        let new = Asked::New {
            cwd: opts.cwd,
            model: opts.model,
            worktree: opts.worktree,
            unsaved: opts.unsaved,
        };
        let purpose = Purpose {
            of: opts.purpose,
            read_only: opts.read_only,
            only_command: opts.only_command,
            handed_off_from: opts.handed_off_from,
        };
        self.reached(new, dir.as_deref(), opts.open.effort, purpose)
            .await
    }

    async fn resume(&self, opts: ResumeOpts) -> Result<Opened> {
        let Found {
            mut id,
            mut dir,
            skipped,
        } = stored(opts.target, opts.cwd).await?;
        let mut agent = None;
        if let Some(top) = self.hosts.runs_in(&id).await? {
            // What is asked for with the agent is not meant for the session it runs in.
            let first = self.manager.first();
            let for_it = opts.model.is_some()
                || opts.open.effort.is_some()
                || first.is_some_and(|first| first.permissions.mode.is_some());
            if for_it || self.open.shows(&top) {
                return Err(self.hosts.held(&id).await?);
            }
            dir = None;
            agent = Some(std::mem::replace(&mut id, top));
        }
        // The host would end both when one of them is closed.
        if let Some(pid) = self.open.shows(&id).then(std::process::id) {
            let locked = StoreError::SessionLocked { id, pid: Some(pid) };
            return Err(Error::Locked(sessions::fail(locked).message().to_owned()));
        }
        let model = opts.model;
        let stored = Asked::Stored { id, model };
        let mut opened = self
            .reached(stored, dir.as_deref(), opts.open.effort, Purpose::default())
            .await?;
        opened.warnings.splice(0..0, skipped);
        Ok(opened.with_agent(agent))
    }

    async fn list(&self, filter: ListFilter) -> Result<Listing> {
        self.manager.list(filter).await
    }

    async fn fork(&self, opts: ForkOpts) -> Result<Forked> {
        self.manager.fork(opts).await
    }

    async fn fork_start(&self, opts: &ForkOpts) -> Result<ForkStart> {
        self.manager.fork_start(opts).await
    }

    async fn fork_changes(&self, session: &SessionId) -> Result<ForkChanges> {
        self.manager.fork_changes(session).await
    }

    async fn fork_file(&self, changes: &ForkChanges, file: usize) -> Result<FileDiff> {
        self.manager.fork_file(changes, file).await
    }

    async fn fork_take(&self, session: &SessionId, seen: &str) -> Result<Taken> {
        self.manager.fork_take(session, seen).await
    }

    async fn fork_untake(&self, session: &SessionId) -> Result<Taken> {
        self.manager.fork_untake(session).await
    }

    async fn close(&self, session: Arc<dyn SessionHandle>, _: EndReason) -> Result<()> {
        let remote = self.open.remote(&session)?;
        // Its host ends that one by itself, and would end what it goes on as.
        if remote.is_moved() {
            return within(LETS_GO, &remote, "answer", remote.leave()).await;
        }
        // Another terminal may have come since this one last heard who is there.
        let ending = async { remote.leave_ending().await.map(drop) };
        let closed = within(ENDS, &remote, "end", ending).await;
        self.leave_removed_folder();
        closed
    }

    /// A person leaves with [`EndReason::Completed`], and the session goes on. With any other
    /// reason the terminal is lost: the host sees that by itself, and decides as the user's
    /// config says, which is told here without waiting for it.
    async fn leave(&self, session: Arc<dyn SessionHandle>, reason: EndReason) -> Result<()> {
        let remote = self.open.remote(&session)?;
        // Of one that has ended there is only to hear whether it ended well.
        if reason == EndReason::Completed || remote.activity().ended {
            let left = within(LETS_GO, &remote, "answer", remote.leave()).await;
            self.leave_removed_folder();
            return left;
        }
        let manager = Arc::clone(&self.manager);
        let wanted = tokio::task::spawn_blocking(move || manager.on_disconnect()).await;
        let standing = remote.standing();
        let others = remote.activity().surfaces.is_some_and(|all| all > 1);
        let stays = wanted.unwrap_or_default() == OnDisconnect::Detach
            && (standing.used || !standing.empty);
        remote.hang_up(others || stays);
        Ok(())
    }
}

/// A stored session that was looked for.
struct Found {
    id: SessionId,
    /// Where it works, if that can be read.
    dir: Option<PathBuf>,
    /// What was passed over to find it.
    skipped: Vec<Warning>,
}

/// The stored session `target` names, seen from `cwd`.
async fn stored(target: ResumeTarget, cwd: PathBuf) -> Result<Found> {
    let request = match target {
        ResumeTarget::Latest => Resume::Latest,
        ResumeTarget::Id(id) => Resume::Id(id),
        _ => {
            return Err(Error::Invalid(
                "the resume target is not one this build recognizes".to_owned(),
            ));
        }
    };
    let here = workspace(&cwd)?;
    tokio::task::spawn_blocking(move || {
        let (store, _) = sessions::store().map_err(failed)?;
        let mut skipped = Vec::new();
        let id = assemble::resolve(&store, &request, &here, &mut skipped)?;
        let dir = store.cwd_of(&id);
        Ok(Found { id, dir, skipped })
    })
    .await
    .map_err(|error| Error::Other(format!("the session could not be looked for: {error}")))?
}

#[async_trait]
impl SessionControl for Hosted {
    async fn startup(&self) -> Result<StartupStep> {
        let step = self.manager.startup().await?;
        if let StartupStep::Ready(answer) = &step {
            self.take_own(answer);
        }
        Ok(step)
    }

    async fn answer_startup(&self, accept: bool) -> Result<StartupAnswer> {
        let answer = self.manager.answer_startup(accept).await?;
        // One about a single session brings none, and leaves what the terminal has.
        self.take_own(&answer);
        Ok(answer)
    }

    async fn startup_in(&self, dir: &Path) -> Result<StartupStep> {
        self.manager.startup_in(dir).await
    }

    /// Ask the host, which moves the session if it is to have a worktree, and join the one
    /// that took its place.
    async fn before_first_send(&self, session: &Arc<dyn SessionHandle>) -> Result<Placed> {
        let settled = self.open.remote(session)?.place().await?;
        let Some(moved) = settled.moved else {
            return Ok(Placed::Kept { note: settled.note });
        };
        let next: Arc<RemoteSession> = self.hosts.join_as_is(&moved.session_id).await?;
        next.was_typed_in(session.id());
        self.open.remember(&next);
        // The host may be gone by the time that it is asked why.
        let note = settled
            .note
            .unwrap_or_else(|| format!("this session goes on as {}", moved.session_id));
        let opened = Opened::new(next).with_warnings(moved.warnings);
        Ok(Placed::Moved { opened, note })
    }

    async fn hold_turns(&self, id: &SessionId) -> Result<Option<TurnHold>> {
        self.manager.hold_turns(id).await
    }

    async fn holder(&self, id: &SessionId) -> Result<Option<u32>> {
        self.manager.holder(id).await
    }

    async fn news(&self) -> Vec<String> {
        let session = self.open.newest();
        let new_mode = self.new_mode.line(self.hosts.home(), session);
        // What is there now is noted before anything can take its place.
        let there = self.there().await;
        let newer = self.newer.news(&self.updates);
        let moves = there.filter(|_| self.updates.says_that_it_moves());
        let moves = moves.map(|there| format!("Servo {there} is installed. {MOVES}"));
        let newer = newer.into_iter().chain(moves).chain(new_mode.await);
        let Some(hosts) = self.hosts.all().await else {
            return newer.collect();
        };
        let looked_at = self.library.looked_at();
        let mut told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
        let told = told.look(hosts, looked_at.as_ref());
        newer.chain(told).collect()
    }

    async fn waiting(&self) -> usize {
        let hosts = self.hosts.all().await.unwrap_or_default();
        hosts
            .iter()
            .filter(|host| host.surfaces == 0 && host.state == HostState::NeedsYou)
            .count()
    }

    async fn moves_on(&self, id: &SessionId) -> bool {
        self.open
            .newest()
            .is_some_and(|session| session.id() == *id)
            && self.there().await.is_some()
    }

    fn move_on(&self, id: &SessionId) {
        self.updates.move_on(id.clone());
    }

    async fn waits(&self, id: &SessionId) -> SessionWaits {
        let hosts = self.hosts.all().await.unwrap_or_default();
        waits_around(id, &hosts)
    }
}

fn waits_around(id: &SessionId, hosts: &[HostRecord]) -> SessionWaits {
    let titled = |host: &HostRecord| {
        let title = host.title.clone();
        title.unwrap_or_else(|| "another session".to_owned())
    };
    let waits = |host: &HostRecord, on: &SessionId| {
        let mut waits = host.waits_for.iter();
        waits.any(|wait| wait.session == *on)
    };
    let this = hosts.iter().find(|host| host.session == *id);
    let on = hosts
        .iter()
        .filter(|host| this.is_some_and(|this| waits(this, &host.session)))
        .map(|host| (titled(host), host.state == HostState::NeedsYou));
    let by = hosts.iter().filter(|host| waits(host, id)).map(titled);
    SessionWaits::new(on.collect(), by.collect())
}

/// What the plugins of the session's host contribute, beside what the terminal's own do for
/// the terminal. What listens is only the terminal's.
impl SessionSurfaces for Hosted {
    /// A plugin that was turned on or off brings or takes what the terminal has of it. All
    /// else stays, such as a download that `/voice` began. So do its settings, which are
    /// read when the terminal starts.
    fn reloaded(&self, _: &Arc<dyn SessionHandle>) {
        let manager = Arc::clone(&self.manager);
        let own = Arc::clone(&self.own);
        // It reads files, and the terminal draws meanwhile.
        tokio::task::spawn_blocking(move || {
            // Held while the config is read, so that what is read last counts.
            let mut own = own.lock().unwrap_or_else(PoisonError::into_inner);
            // One that does not load changes nothing, and the session has said so.
            if let Ok(now) = manager.own_now()
                && !own.is_like(&now)
            {
                *own = now;
            }
        });
    }

    /// The terminal reads the same files as the host.
    fn presentation(&self, cwd: &Path) -> Presentation {
        self.manager.presentation(cwd)
    }

    fn model_names(&self, cwd: &Path) -> ModelNames {
        self.manager.model_names(cwd)
    }

    fn slash_commands(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<SlashCommandEntry>>> {
        let session = self.open.remote(session).ok()?;
        Some(self.own().commands_with(&session))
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
        Some(self.own().statuses_with(&session))
    }

    fn dictations(&self, session: &Arc<dyn SessionHandle>) -> Option<Vec<Arc<dyn Dictation>>> {
        self.open.remote(session).ok()?;
        Some(self.own().dictations.clone())
    }
}

#[cfg(test)]
mod tests;
