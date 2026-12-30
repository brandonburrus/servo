//! The sessions of a terminal, each in a process of its own.

mod new_mode;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use async_trait::async_trait;
use servo_agent_core::connection::RemoteSession;
use servo_agent_core::host::HostState;
use servo_agent_core::{OnDisconnect, StoreError};
use servo_agent_sdk::{
    CreateOpts, Dictation, EndReason, Error, FileDiff, ForkChanges, ForkOpts, ForkStart, Forked,
    ListFilter, Listing, ModelNames, Opened, Placed, Presentation, PromptAdornment,
    ReasoningEffort, Result, ResumeOpts, ResumeTarget, SessionControl, SessionHandle, SessionId,
    SessionLibrary as _, SessionRef as _, SessionSurfaces, Sessions, SlashCommandEntry,
    StartupAnswer, StartupStep, StatusContribution, Taken, Warning,
};

use self::new_mode::NewMode;
pub(crate) use self::new_mode::TOLD_FILE;
use super::early;
use super::library::Library;
use super::news::Told;
use super::open::{Hosts, Reached};
use super::start::{Asked, Start};
use crate::args::Resume;
use crate::manager::{Manager, failed, workspace};
use crate::sessions::running;
use crate::update::admin::Updates;
use crate::update::daily::Daily;
use crate::{assemble, sessions};

/// How long a host has to answer that a surface leaves.
const LETS_GO: Duration = Duration::from_secs(5);

/// How long a host has to end, as long as `servo session stop` gives it.
const ENDS: Duration = Duration::from_secs(10);

/// What the terminal's own build contributes to it, whichever session it shows.
#[derive(Default)]
pub(crate) struct Own {
    commands: Vec<Arc<SlashCommandEntry>>,
    statuses: Vec<Arc<dyn StatusContribution>>,
    dictations: Vec<Arc<dyn Dictation>>,
}

impl Own {
    /// Of `commands` only those that act on the terminal itself are kept: those for a
    /// session are its host's to run.
    pub(crate) fn of(
        commands: &[Arc<SlashCommandEntry>],
        statuses: &[Arc<dyn StatusContribution>],
        dictations: &[Arc<dyn Dictation>],
    ) -> Self {
        let commands = commands.iter().filter(|command| command.is_for_surface());
        Self {
            commands: commands.cloned().collect(),
            statuses: statuses.to_vec(),
            dictations: dictations.to_vec(),
        }
    }

    /// Whether `other` has the same things, whichever load of the plugins made them.
    fn is_like(&self, other: &Self) -> bool {
        fn same<T>(own: &[T], other: &[T], name: impl Fn(&T) -> &str) -> bool {
            own.iter().map(&name).eq(other.iter().map(&name))
        }
        same(&self.commands, &other.commands, |command| command.name())
            && same(&self.statuses, &other.statuses, |status| status.id())
            && same(&self.dictations, &other.dictations, |source| source.id())
    }
}

/// Opens every session in its host. Everything else is `manager`'s, which opens none.
pub(crate) struct Hosted {
    manager: Arc<Manager>,
    hosts: Arc<Hosts>,
    library: Arc<Library>,
    own: Arc<Mutex<Own>>,
    /// What was opened here and is still held by somebody.
    open: Mutex<Vec<Weak<RemoteSession>>>,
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
            open: Mutex::default(),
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
        self.manager.note_opened();
        // One that cannot be marked is only shown as new for longer.
        let _ = self.library.mark_seen(&session.id()).await;
        notes.extend(running::others(&others, &session.id()));
        self.remember(&session);
        Ok(Opened::new(session)
            .with_warnings(warnings)
            .with_notes(notes))
    }

    fn remember(&self, session: &Arc<RemoteSession>) {
        let mut open = self.open();
        open.retain(|session| session.strong_count() > 0);
        open.push(Arc::downgrade(session));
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

    fn open(&self) -> MutexGuard<'_, Vec<Weak<RemoteSession>>> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the session `id` is open here, and was neither left nor has ended.
    fn shows(&self, id: &SessionId) -> bool {
        let open = self.open();
        open.iter()
            .filter_map(Weak::upgrade)
            .filter(|session| session.id() == *id && !session.is_moved())
            .any(|session| !session.was_let_go() && !session.activity().ended)
    }

    /// Go to the folder of a session that is open here if a command in a host removed the one
    /// this process stands in, from which it could read no config and open no session.
    fn leave_removed_folder(&self) {
        if std::env::current_dir().is_ok() {
            return;
        }
        let open = self.open();
        let mut folders = open
            .iter()
            .filter_map(Weak::upgrade)
            .filter_map(|session| session.cwd());
        if let Some(folder) = folders.find(|folder| folder.is_dir()) {
            let _ = std::env::set_current_dir(folder);
        }
    }

    /// What was opened here as `session`. Another terminal has a handle with the same ID.
    fn remote(&self, session: &Arc<dyn SessionHandle>) -> Result<Arc<RemoteSession>> {
        let wanted = Arc::as_ptr(session).cast::<()>();
        let open = self.open();
        open.iter()
            .filter_map(Weak::upgrade)
            .find(|opened| std::ptr::eq(Arc::as_ptr(opened).cast(), wanted))
            .ok_or_else(|| Error::Invalid(format!("session {} was not opened here", session.id())))
    }
}

/// What a plugin opens a session for.
#[derive(Default)]
struct Purpose {
    of: Option<String>,
    /// Whether it only reads where that can be enforced.
    read_only: bool,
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
            if for_it || self.shows(&top) {
                return Err(self.hosts.held(&id).await?);
            }
            dir = None;
            agent = Some(std::mem::replace(&mut id, top));
        }
        // The host would end both when one of them is closed.
        if let Some(pid) = self.shows(&id).then(std::process::id) {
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

    fn models(&self) -> Vec<String> {
        self.manager.models()
    }

    async fn close(&self, session: Arc<dyn SessionHandle>, _: EndReason) -> Result<()> {
        let remote = self.remote(&session)?;
        // Its host ends that one by itself, and would end what it goes on as.
        if remote.is_moved() {
            return within(LETS_GO, &remote, "answer", remote.leave()).await;
        }
        let closed = within(ENDS, &remote, "end", remote.stop()).await;
        self.leave_removed_folder();
        closed
    }

    /// A person leaves with [`EndReason::Completed`], and the session goes on. With any other
    /// reason the terminal is lost: the host sees that by itself, and decides as the user's
    /// config says, which is told here without waiting for it.
    async fn leave(&self, session: Arc<dyn SessionHandle>, reason: EndReason) -> Result<()> {
        let remote = self.remote(&session)?;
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

/// Wait for what the host of `session` was asked to do, which is to `what`. A host that hangs
/// must not hold a person up.
async fn within(
    limit: Duration,
    session: &RemoteSession,
    what: &str,
    work: impl Future<Output = Result<()>>,
) -> Result<()> {
    let done = tokio::time::timeout(limit, work).await;
    done.unwrap_or_else(|_| {
        // What else waits for its answer would hold this process up.
        session.hang_up(true);
        Err(Error::Timeout(format!(
            "session {} did not {what} within {} seconds, so it was left running",
            session.id(),
            limit.as_secs()
        )))
    })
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
        let settled = self.remote(session)?.place().await?;
        let Some(moved) = settled.moved else {
            return Ok(Placed::Kept { note: settled.note });
        };
        let next: Arc<RemoteSession> = self.hosts.join_as_is(&moved.session_id).await?;
        next.was_typed_in(session.id());
        self.remember(&next);
        // The host may be gone by the time that it is asked why.
        let note = settled
            .note
            .unwrap_or_else(|| format!("this session goes on as {}", moved.session_id));
        let opened = Opened::new(next).with_warnings(moved.warnings);
        Ok(Placed::Moved { opened, note })
    }

    async fn holder(&self, id: &SessionId) -> Result<Option<u32>> {
        self.manager.holder(id).await
    }

    async fn news(&self) -> Vec<String> {
        let session = self.open().iter().rev().find_map(Weak::upgrade);
        let new_mode = self.new_mode.line(self.hosts.home(), session);
        let newer = self.newer.news(&self.updates).into_iter();
        let newer = newer.chain(new_mode.await);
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

    /// A name that both have is the terminal's own.
    fn slash_commands(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<SlashCommandEntry>>> {
        let theirs = self.remote(session).ok()?.slash_commands();
        let own = self.own().commands.clone();
        let has = |name: &str| {
            let mut own = own.iter();
            own.any(|own| own.name() == name || own.aliases().contains(&name))
        };
        let theirs = theirs.into_iter().filter(|command| !has(command.name()));
        Some(own.iter().cloned().chain(theirs).collect())
    }

    fn prompt_adornments(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<dyn PromptAdornment>>> {
        Some(self.remote(session).ok()?.prompt_adornments())
    }

    /// What the session is waiting for comes before what the terminal does, such as a
    /// download that `/voice` began.
    fn statuses(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<dyn StatusContribution>>> {
        let mut statuses = self.remote(session).ok()?.statuses();
        statuses.extend(self.own().statuses.iter().cloned());
        Some(statuses)
    }

    fn dictations(&self, session: &Arc<dyn SessionHandle>) -> Option<Vec<Arc<dyn Dictation>>> {
        self.remote(session).ok()?;
        Some(self.own().dictations.clone())
    }
}

#[cfg(test)]
mod tests;
