//! The sessions a frontend opens, assembled from the store on demand.
//!
//! This is the composition root the plugin API describes: a frontend asks for a
//! session and gets a handle, without assembling a config, a prompt, a command
//! table and a log of its own. What it does not get is a say in the order those
//! are settled in — that is [`crate::assemble`], behind this one path, which
//! `servo run` opens through too, so the surfaces cannot drift.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, Weak};

use async_trait::async_trait;
use servo_agent_core::{
    Background, Closer, DiscardEvents, FirstNames, Held, LoadedConfig, NewChat, NewSession,
    OpenSession, PendingSearch, ProjectConfigPolicy, ProjectWalk, SessionStore, Sources, Started,
    StoreError, StoredLog, TuiConfig, is_in_chats,
};
use servo_agent_sdk::{
    ConfigAdmin, CreateOpts, EndReason, Error, FileDiff, ForkChanges, ForkOpts, ForkStart, Forked,
    HookOutcome, HookPayload, HookPoint, ListFilter, Listing, ModelNames, OpenOptions, Opened,
    PermissionMode, PermissionModeSource, Placed, PluginAdmin, PluginRuntimeView, Presentation,
    PromptAdornment, Reaped, ReasoningEffort, ReasoningInfo, Result, ResumeOpts, ResumeTarget,
    SessionControl, SessionHandle, SessionSource, SessionSurfaces, Sessions, SlashCommandEntry,
    StartupAnswer, StartupStep, StatusContribution, Taken, ThemeAdmin, TurnHold, WorktreeAdmin,
    WorktreeChoice, WorktreeRemoved,
};
use servo_agent_sdk::{SessionId, SessionMeta, Warning};
use tokio::task::{AbortHandle, JoinHandle};

use crate::agent::RunAs;
use crate::app::{self, Given};
use crate::args::{Access, Fail, Resume};
use crate::assemble::{self, Built, First, Installed, Opening, Request};
use crate::child::check_limits_kept;
use crate::config;
use crate::forks;
use crate::forks::take::{self, Fork, Log};
use crate::logging::LoggingCell;
use crate::packages::admin::Owned;
use crate::plugins;
use crate::projects::Projects;
use crate::run;
use crate::sessions;
use crate::telemetry::TelemetryCell;
use crate::trust;
use crate::unsaved;
use crate::verbs::Load;
use crate::worktree::{Made, Placement, Worktrees};

use crate::version::VERSION as SERVO_VERSION;

pub(crate) mod facts;
mod owner;

pub(crate) use owner::{Assembled, Move, Unopened};

/// How many stored sessions a listing returns without a limit of its own.
const LIST_LIMIT: usize = 50;

/// What a resume says when the target names no session it could open.
///
/// Spelled once because a frontend has to tell it apart from every other reason a
/// resume failed: a lock another process holds and a config that would not load
/// are answers the caller needs, and "no session to resume" is not one of them.
pub(crate) const NO_SESSION: &str = "no session to resume";

/// The process's one manager.
///
/// Two sessions open at once are two sessions, not two harnesses, so a frontend
/// shares this rather than building one per surface. A clone is the same manager,
/// for work that outlives the call that asked for it.
#[derive(Clone)]
pub(crate) struct Manager {
    inner: Arc<Inner>,
    /// Whether `Auto` is settled before a session is stored.
    at_once: bool,
}

/// What every clone of a [`Manager`] shares.
struct Inner {
    /// What closing each session this manager opened and has not closed takes.
    ///
    /// A `SessionHandle` cannot be ended from the outside — that is the point of
    /// the handle being read-and-send-only — so the closer that came back with
    /// it is kept here, keyed by the id its handle reports.
    open: Mutex<BTreeMap<SessionId, Registered>>,
    /// The process's one OTLP handle, shared by every session and child.
    telemetry: TelemetryCell,
    /// The process's one local diagnostic log, shared by every session and child.
    logging: LoggingCell,
    /// What the command line says of every config read, and how session loads treat an
    /// untrusted project's gated config.
    projects: Projects,
    /// The startup question the surface still has to ask, and where session
    /// settings are read from when its answer changes them.
    question: Mutex<Option<Pending>>,
    /// What startup loaded, until a session is opened with it or an edit makes it
    /// old.
    startup_load: Mutex<Option<app::Startup>>,
    /// What the process that began this start found in the project, for the first session
    /// opened here.
    walk: Mutex<ProjectWalk>,
    /// Where the last search of a project found its files, for what the surface shows and
    /// checks beside a session. Nothing of the project is opened on it alone.
    seen: Mutex<ProjectWalk>,
    /// The search of the project that startup left to do, until a session is ready.
    search: Mutex<Option<PendingSearch>>,
    /// Where the surface's session settings come from, once startup has found that a
    /// session to bring back is stored somewhere other than here.
    cwd: OnceLock<PathBuf>,
    /// The one pass over what a killed servo left running, once made, and what it found:
    /// which session is being brought back, and where it is stored.
    leftovers: OnceLock<Option<SessionMeta>>,
    /// The one deletion of the runs that were not to be saved that a surface makes, once
    /// made, and what there is to say about it.
    swept: OnceLock<Vec<String>>,
    /// What the surface this manager is for was started with, when it is for one.
    launch: Option<Launch>,
    /// The one run of startup there is, from when it was asked for.
    settling: Mutex<Option<AbortHandle>>,
    /// Why startup failed, for the command line to say: what crosses the plugin API
    /// has lost which part of it was the hint.
    unsettled: Mutex<Option<Fail>>,
    /// What the command line says once the surface is gone, if an answer to it ended it.
    farewell: OnceLock<String>,
    /// The warnings about the process, rather than about any one session, that
    /// have been reported: what the plugins, the config, and the prompt budget have
    /// to say is the same for the next session, and is said once.
    ///
    /// Kept as what was said and not as a flag, because a session opened later can
    /// have something new to say: a resume into another project loads that
    /// project's skills and config, and a warning no session has reported yet is
    /// news whichever session it comes with.
    announced: Mutex<BTreeSet<String>>,
    /// The catalog refreshes the sessions started, for an owner that ends.
    refreshes: Mutex<Vec<JoinHandle<()>>>,
    /// What the command line asked of the first session opened: a flag is about the
    /// session it was typed for.
    first: Mutex<First>,
    /// Where the sessions after the first are started, which is where that one was.
    source: Mutex<Option<SessionSource>>,
    /// Whether a session was opened at all.
    opened: OnceLock<()>,
    /// The handles [`Sessions::close`] is ending or has ended, so closing one
    /// again does nothing but wait for the first: a command that removes its own
    /// session's worktree closes it before the surface showing it does.
    closed: Mutex<Vec<Closing>>,
}

/// What a surface was started with.
pub(crate) struct Launch {
    /// The frontend's id, for plugin runtime refusals.
    pub(crate) frontend: String,
    /// The session the command line asked to bring back.
    pub(crate) resume: Option<ResumeTarget>,
}

/// A question that waits for its answer.
struct Pending {
    question: trust::Question,
    /// The folder of the session it is about, when it is not about the whole surface.
    about: Option<PathBuf>,
}

/// A handle being closed, with the lock held until its close has finished.
type Closing = (Weak<dyn SessionHandle>, Arc<tokio::sync::Mutex<()>>);

/// One session this manager opened, and the handle it was opened for.
///
/// The id alone is not an identity: a resume reuses the id of the session it
/// continues, so a handle kept from the session that ended and a handle on the
/// one that replaced it report the same name. Closing by name would end the
/// session a caller never opened.
struct Registered {
    /// Weak, because the manager is not a way to keep a closed session alive.
    session: Weak<dyn SessionHandle>,
    closer: Closer,
    /// The directory the session runs in, which is the one its project config
    /// is read from: a resume can bring one from another project.
    workspace: String,
    /// What the session is wired with now, which a reload replaces.
    installed: Arc<Mutex<Installed>>,
    /// Where the session may move before its first prompt, until it is asked.
    deferred: Option<Deferred>,
    /// Weak like the session: only an owner that is still driving it asks.
    background: Weak<Background>,
    /// Whether another session took its place, with everything it had.
    moved: bool,
}

/// A session created with `WorktreeChoice::Auto`, whose place `worktree.auto`
/// decides when its first prompt is about to be sent. It is kept with the
/// setting off too, since the person can turn it on before sending.
#[derive(Clone, Debug)]
struct Deferred {
    /// The directory the session works in, which a worktree would branch from.
    source: PathBuf,
    /// The worktree settings the session was built with.
    worktrees: Worktrees,
    /// How the session was opened, which its replacement is too.
    open: OpenOptions,
    /// Whether it is deleted once it has ended, which its replacement is too.
    unsaved: bool,
    /// What the command line asked of it, which its replacement is held to as well.
    first: First,
}

impl Registered {
    /// Whether `session` is the instance this entry was opened for.
    fn holds(&self, session: &Arc<dyn SessionHandle>) -> bool {
        holds(&self.session, session)
    }
}

/// Whether the instance `opened` names is the one `session` drives.
///
/// A weak reference compared as an allocation rather than as an id: two handles
/// that outlive each other under the same name are still two sessions.
fn holds(opened: &Weak<dyn SessionHandle>, session: &Arc<dyn SessionHandle>) -> bool {
    opened
        .upgrade()
        .is_some_and(|open| Arc::ptr_eq(&open, session))
}

/// What a listing hands a frontend.
///
/// [`SessionStore::list`] has already ordered the entries by the log's own
/// activity, so truncating here takes the newest before the limit and agrees
/// with the order `resume(Latest)` chooses in: a limit of one names the newest
/// session listed. Every session is listed,
/// children included, so that newest may be a child; `resume(Latest)` takes the
/// newest a person started and a child is resumed by its id (while the session
/// that started it is still stored), which is why the listing is where a child is
/// found. A session that could not be read is told of rather than
/// dropped, because the frontends show those and the manager writes to no terminal
/// of its own.
fn listing(listed: servo_agent_core::Listed, limit: usize) -> Listing {
    let mut entries = listed.entries;
    entries.truncate(limit);
    let warnings = sessions::skipped_warnings(&listed.skipped);
    let unread = listed.skipped.into_iter();
    let unread =
        unread.map(|skipped| servo_agent_sdk::Skipped::new(skipped.id, skipped.error.to_string()));
    Listing::default()
        .with_entries(entries)
        .with_unread(unread.collect())
        .with_warnings(warnings)
        .with_unsaved(listed.unsaved)
}

/// What a session that is about to be made is.
pub(crate) struct Fresh {
    /// Where it works.
    pub(crate) worktree: WorktreeChoice,
    /// Whether it is deleted once it has ended.
    pub(crate) unsaved: bool,
    /// The folder made for it, when it is a chat.
    pub(crate) chat: Option<NewChat>,
    /// Where the first message was typed, for a session that is made because the one it was
    /// typed in moves.
    pub(crate) before: Option<FirstNames>,
    /// What the command line asked of it.
    pub(crate) first: First,
}

/// What an opener settled before the session itself is built.
struct Settled {
    store: SessionStore,
    left_behind: Vec<Reaped>,
    rewrite: bool,
    unsettled: bool,
    /// The sessions below the one being resumed, held until it has said what it found.
    descendants: Vec<assemble::DescendantOpen>,
    /// What the frontend is already owed, before the build adds its own.
    warnings: Vec<Warning>,
    /// Where the session may move before its first prompt, for `Auto`.
    deferred: Option<Deferred>,
    /// How the caller asked for the session to be opened.
    open: OpenOptions,
    /// What to say about where the session was made.
    notes: Vec<String>,
    /// Where the first message was typed, if that was in the session it takes the place of.
    before: Option<FirstNames>,
    /// What the command line asked of it.
    first: First,
}

/// A session and the log it was opened on, apart: the history moves on to the
/// one thing that keeps it.
fn taken(mut open: OpenSession) -> (Arc<OpenSession>, StoredLog) {
    let log = open.take_log();
    (Arc::new(open), log)
}

fn announced_key(warning: &Warning) -> String {
    format!("{}\0{}", warning.message, warning.hint)
}

impl Manager {
    /// The manager, with the model catalogue read from this directory's config.
    ///
    /// A config that will not load leaves the catalogue empty rather than failing
    /// here: the failure belongs to whoever asks for a session, and reporting it
    /// as "no models" from a listing nobody asked to run would hide the reason.
    /// The manager for a test surface that has already chosen how to treat untrusted config.
    #[cfg(test)]
    pub(crate) fn with_policy(policy: ProjectConfigPolicy) -> Self {
        Self::new(policy, Given::default())
    }

    /// The manager for a command that has settled how to treat the project.
    pub(crate) fn new(policy: ProjectConfigPolicy, overrides: Given) -> Self {
        Self::started(policy, None, overrides)
    }

    /// The manager for a surface, which knows nothing of the project yet:
    /// [`SessionControl::startup`] settles that.
    ///
    /// Until it has, an untrusted project's config is left out of whatever is opened,
    /// because no one has been asked about it.
    pub(crate) fn for_surface(launch: Launch, overrides: Given) -> Self {
        Self::started(
            ProjectConfigPolicy::IgnoreUntrusted,
            Some(launch),
            overrides,
        )
    }

    fn started(policy: ProjectConfigPolicy, launch: Option<Launch>, overrides: Given) -> Self {
        Self {
            at_once: false,
            inner: Arc::new(Inner {
                closed: Mutex::new(Vec::new()),
                open: Mutex::new(BTreeMap::new()),
                telemetry: TelemetryCell::new(),
                logging: LoggingCell::new(),
                projects: Projects::new(policy, overrides),
                question: Mutex::new(None),
                startup_load: Mutex::new(None),
                walk: Mutex::default(),
                seen: Mutex::default(),
                search: Mutex::default(),
                cwd: OnceLock::new(),
                leftovers: OnceLock::new(),
                swept: OnceLock::new(),
                launch,
                settling: Mutex::new(None),
                unsettled: Mutex::new(None),
                farewell: OnceLock::new(),
                announced: Mutex::new(BTreeSet::new()),
                refreshes: Mutex::new(Vec::new()),
                first: Mutex::default(),
                source: Mutex::default(),
                opened: OnceLock::new(),
            }),
        }
    }

    /// Run `work` on the blocking pool. A frontend awaits these calls on the task
    /// that draws and reads keys, and `work` can walk a whole project to decide on
    /// trust.
    ///
    /// Work that has started runs to its end even when the caller is dropped, so a
    /// write takes everything that has to follow it into the same `work`.
    async fn on_blocking_pool<T: Send + 'static>(
        &self,
        what: &str,
        work: impl FnOnce(&Self) -> Result<T> + Send + 'static,
    ) -> Result<T> {
        let manager = self.clone();
        finished(what, tokio::task::spawn_blocking(move || work(&manager))).await
    }

    /// The same manager, opening its first session as `first` says.
    pub(crate) fn starting_with(self, first: First) -> Self {
        *self.sessions_source() = first.source;
        *self
            .inner
            .first
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = first;
        self
    }

    fn sessions_source(&self) -> MutexGuard<'_, Option<SessionSource>> {
        self.inner
            .source
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// What the first session is to be, for whoever opens it: the ones after it are
    /// what the config says.
    fn take_first(&self) -> First {
        std::mem::take(
            &mut *self
                .inner
                .first
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()),
        )
    }

    /// What the first session is to be, for a host that opens it in this one's place, until
    /// [`note_opened`](Self::note_opened) says that one has. A session that is asked for
    /// again after a refusal is to be the same.
    pub(crate) fn first(&self) -> Option<First> {
        let first = self.inner.first.lock();
        (!self.has_opened()).then(|| first.unwrap_or_else(|poison| poison.into_inner()).clone())
    }

    /// The session the command line asked for was opened, by a host in this one's place.
    pub(crate) fn note_opened(&self) {
        let _ = self.inner.opened.set(());
        self.finish_search();
    }

    /// Search the project for what startup did not look for, now that a session is ready.
    fn finish_search(&self) {
        if let Some(search) = self.search().take() {
            trust::finish_apart(search);
        }
    }

    fn search(&self) -> MutexGuard<'_, Option<PendingSearch>> {
        self.inner
            .search
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Whether this manager ever opened a session, or noted that one was opened.
    pub(crate) fn has_opened(&self) -> bool {
        self.inner.opened.get().is_some()
    }

    /// The directory the surface reads its settings from, unless that was a
    /// worktree since removed.
    pub(crate) fn surface_dir(&self) -> Option<PathBuf> {
        self.inner.cwd.get().cloned().filter(|dir| dir.is_dir())
    }

    /// What the plugins of the surface's folder contribute to the surface by the config as it
    /// is now.
    pub(crate) fn own_now(&self) -> std::result::Result<crate::host::Own, Fail> {
        let folder = self.surface_dir();
        let sources = app::sources_at(folder.as_deref(), self.policy(), self.given())?;
        let (_, _, set) = app::load_from(&sources.with_walk(self.seen()), Load::Listing)?;
        Ok(crate::host::Own::of(
            &plugins::commands(&set),
            &plugins::statuses(&set),
            &plugins::dictations(&set),
        ))
    }

    /// Settle what [`SessionControl::startup`] is asked for, keeping why it could not be.
    fn settle(&self) -> Result<StartupStep> {
        // Ahead of everything, as for every start, and here and not before the frontend:
        // one a crash cut short can take stopping processes and waiting for git.
        self.sweep_once();
        // A resume settles what a killed servo left running before anything that can
        // fail: a config that will not load must not end the command with those
        // processes still writing to the workspace. The resume itself is what commits
        // the verdicts, so this pass only stops what is still running.
        //
        // It also says where the session was stored, and that is where the settings
        // come from: a resume runs in the directory the session was started in, so
        // resuming project A from project B must read A's config and not B's.
        if let Some(meta) = self.settle_leftovers_once() {
            // Refused before anything is opened or asked: a session cannot run where
            // there is no longer a folder.
            forks::come_back(meta, self.given())
                .and_then(|()| assemble::has_its_folder(&meta.id, &meta.cwd))
                .map_err(|fail| self.unsettled(fail))?;
            let _ = self.inner.cwd.set(PathBuf::from(&meta.cwd));
        }
        app::sources_at(
            self.inner.cwd.get().map(PathBuf::as_path),
            ProjectConfigPolicy::RequireTrust,
            self.given(),
        )
        .and_then(|sources| self.settle_project(&sources.of_a_start()))
        .map_err(|fail| self.unsettled(fail))
    }

    /// `fail` as a frontend is given it, and kept as it is for the command line.
    fn unsettled(&self, fail: Fail) -> Error {
        let error = failed(fail.clone());
        *self
            .inner
            .unsettled
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some(fail);
        error
    }

    /// Delete the runs that are over and were not to be saved, and give back what there is
    /// to say about it, which waits until the terminal is the person's again. A caller
    /// that finds the deletion under way waits for it.
    pub(crate) fn sweep_once(&self) -> &[String] {
        self.inner.swept.get_or_init(unsaved::sweep_unsaid)
    }

    /// Stop what a killed servo left running in the session this surface brings back, and
    /// say where that session is stored.
    ///
    /// There is one pass, and a caller that finds it under way waits for it. Another pass
    /// could not stand in for that: the one under way holds the session's lock, so a second
    /// is turned away at once.
    pub(crate) fn settle_leftovers_once(&self) -> Option<&SessionMeta> {
        self.inner
            .leftovers
            .get_or_init(|| {
                let launch = self.inner.launch.as_ref()?;
                settle_leftovers(launch.resume.as_ref()?)
            })
            .as_ref()
    }

    /// Decide what the project `sources` name may bring, and load it.
    ///
    /// One that has to be asked about is loaded too, without what it may not bring: what
    /// is wrong with the person's own plugins is said before the question is.
    fn settle_project(&self, sources: &Sources) -> std::result::Result<StartupStep, Fail> {
        let trust::Inspection { question, loaded } = trust::inspect(sources)?;
        let answer = self.start_from(loaded, None)?;
        let Some(question) = question else {
            return Ok(StartupStep::ready(answer));
        };
        let ask = question.question();
        self.asks(Some(Pending {
            question,
            about: None,
        }));
        Ok(StartupStep::Ask(ask))
    }

    /// Wait for the answer to `pending`, and to nothing that was asked before.
    fn asks(&self, pending: Option<Pending>) {
        *self
            .inner
            .question
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = pending;
    }

    /// Decide what the project of `dir` may bring to a session there. It changes nothing for
    /// the surface, whose own project is settled by [`Manager::settle_project`].
    fn settle_elsewhere(&self, dir: &Path) -> std::result::Result<StartupStep, Fail> {
        let Some(question) = self.projects().settle(dir)? else {
            self.asks(None);
            return Ok(StartupStep::ready(StartupAnswer::proceed()));
        };
        let ask = question.question();
        self.asks(Some(Pending {
            question,
            about: Some(dir.to_path_buf()),
        }));
        Ok(StartupStep::Ask(ask))
    }

    /// Open sessions under `config` from here on, the first of them with it, and say what
    /// that changes for the surface.
    fn start_from(
        &self,
        config: LoadedConfig,
        warning: Option<Warning>,
    ) -> std::result::Result<StartupAnswer, Fail> {
        let setup = config.prompt_setup();
        // Every program a plugin names has to be able to run, since a session does.
        let plugins =
            plugins::register(&setup.plugins, &setup.pricing, config.sources(), Load::Full)
                .map_err(app::fail_plugin)?;
        self.projects().treat_all(config.sources().project_config);
        *self.search() = config.sources().pending_search();
        let answer = StartupAnswer::proceed()
            .with_warnings(warning.into_iter().collect())
            .with_commands(Some(plugins::commands(&plugins)))
            .with_prompt_adornments(Some(plugins::adornments(&plugins)))
            .with_statuses(Some(plugins::statuses(&plugins)))
            .with_dictations(Some(plugins::dictations(&plugins)))
            .with_presentation(Some(presentation_of(&setup.tui)));
        *self
            .inner
            .startup_load
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some(app::Startup { config, plugins });
        Ok(answer)
    }

    /// Whether startup was asked for and is still running.
    ///
    /// The pool marks the work as finished before whoever waits for it hears of it, so a
    /// frontend that has been given an answer is never taken for one that left without.
    pub(crate) fn is_settling(&self) -> bool {
        self.inner
            .settling
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .as_ref()
            .is_some_and(|work| !work.is_finished())
    }

    /// What to say to a person who has left the surface, in the terminal it gave back.
    pub(crate) fn farewell(&self) -> Option<&str> {
        self.inner.farewell.get().map(String::as_str)
    }

    /// What startup failed on, when that is the failure `error` is.
    pub(crate) fn unsettled_by(&self, error: &Error) -> Option<Fail> {
        self.inner
            .unsettled
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
            .filter(|fail| failed(fail.clone()) == *error)
    }

    /// What startup loaded, once: whatever asks after reads the files.
    pub(crate) fn take_startup(&self) -> Option<app::Startup> {
        let startup = self
            .inner
            .startup_load
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take();
        if let Some(startup) = &startup {
            self.saw(trust::walk_of(&startup.config));
        }
        startup
    }

    /// Whether startup settled on a model, until a session is opened or the config changes.
    pub(crate) fn started_with_model(&self) -> bool {
        self.inner
            .startup_load
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .as_ref()
            .is_some_and(|startup| {
                let setup = startup.config.prompt_setup();
                setup.runtime.default_model().is_some()
            })
    }

    /// What startup found in the project, once, for a process that opens the first session in
    /// place of this one.
    pub(crate) fn startup_walk(&self) -> ProjectWalk {
        self.take_startup()
            .map_or_else(ProjectWalk::default, |startup| {
                trust::walk_of(&startup.config)
            })
    }

    /// Where startup, or else the last search, found the files of a project. Whoever is given
    /// it still reads them, and searches again when one is gone or a new one is where a start
    /// opens files.
    pub(crate) fn seen(&self) -> ProjectWalk {
        let startup = self
            .inner
            .startup_load
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .as_ref()
            .map(|startup| trust::walk_of(&startup.config));
        if let Some(walk) = startup {
            return walk;
        }
        self.inner
            .seen
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    /// Keep `walk` for what is asked next, unless it found nothing out.
    fn saw(&self, walk: ProjectWalk) {
        if walk != ProjectWalk::default() {
            *self
                .inner
                .seen
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()) = walk;
        }
    }

    /// The same manager, opening its first session in a project that was walked for it.
    pub(crate) fn after_walk(self, walk: ProjectWalk) -> Self {
        self.saw(walk.clone());
        *self.walk() = walk;
        self
    }

    fn walk(&self) -> MutexGuard<'_, ProjectWalk> {
        self.inner
            .walk
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// The same manager, settling `WorktreeChoice::Auto` before it stores a
    /// session rather than before the first send: `servo run` knows its prompt
    /// already, so there is no unused session to leave behind.
    pub(crate) fn placing_at_once(mut self) -> Self {
        self.at_once = true;
        self
    }

    /// What the command line says of every config read.
    pub(crate) fn given(&self) -> &Given {
        self.projects().given()
    }

    pub(crate) fn policy(&self) -> ProjectConfigPolicy {
        self.projects().policy()
    }

    /// What was settled about projects, for what opens sessions beside this manager.
    pub(crate) fn projects(&self) -> &Projects {
        &self.inner.projects
    }

    /// Build the session `open` and `settled` describe, then drive it in a task.
    async fn build(
        &self,
        settled: Settled,
        prepared: app::Prepared,
        (session, log): (Arc<OpenSession>, StoredLog),
        workspace: String,
        resuming: bool,
    ) -> std::result::Result<Assembled, Unopened> {
        let Settled {
            store,
            left_behind,
            rewrite,
            unsettled,
            descendants,
            warnings,
            deferred,
            open,
            notes,
            before,
            first,
        } = settled;
        // A new session was checked before it was stored; a resumed one is
        // checked here, before anything is written to its log.
        if resuming {
            accepted(&prepared, &open, &first).map_err(Unopened::Refused)?;
        }
        let plugin_warnings = prepared.plugins.warnings().to_vec();
        let mut built = assemble::build(Request {
            store,
            open: session,
            log,
            prepared,
            workspace: workspace.clone(),
            resuming,
            left_behind,
            rewrite,
            unsettled,
            descendants,
            params: open.params,
            output_schema: open.output_schema,
            limits: open.limits,
            effort: open.effort,
            // A surface renders what it subscribes to; the log is written either
            // way, so nothing is forwarded unless the caller asked for it.
            forward: open.forward.unwrap_or_else(|| Arc::new(DiscardEvents)),
            asks: open.asks,
            owner_questions: open.owner_questions,
            approve: open.approval,
            telemetry: self.inner.telemetry.clone(),
            logging: self.inner.logging.clone(),
            policy: self.policy(),
            first,
        })
        .await
        .map_err(Unopened::Failed)?;
        if let Some(names) = before {
            built.session.set_first_names(names);
        }
        let mut assembled = self.drive(built, warnings, plugin_warnings, workspace, deferred)?;
        assembled.notes = notes;
        Ok(assembled)
    }

    /// The process-wide warnings that have not been reported yet, each once.
    fn unannounced(&self, warnings: Vec<Warning>) -> Vec<Warning> {
        let said = self
            .inner
            .announced
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let mut fresh: Vec<Warning> = Vec::new();
        for warning in warnings {
            let key = announced_key(&warning);
            if !said.contains(&key) && !fresh.iter().any(|seen| announced_key(seen) == key) {
                fresh.push(warning);
            }
        }
        fresh
    }

    /// Drive a built session, and record the way to end it.
    ///
    /// `warnings` is what this session settled, which is its own to say.
    /// `process_wide` and what the build reports are about the process, and are said
    /// by whichever session first has them.
    fn drive(
        &self,
        built: Built,
        mut warnings: Vec<Warning>,
        mut process_wide: Vec<Warning>,
        workspace: String,
        deferred: Option<Deferred>,
    ) -> std::result::Result<Assembled, Unopened> {
        let Built {
            session,
            fanout,
            children,
            hosted,
            installed,
            warnings: reported,
            shadowed,
            refresh,
        } = built;
        process_wide.extend(reported);
        let fresh = self.unannounced(process_wide);
        warnings.extend(fresh.iter().cloned());
        let shadowed = self.unannounced(shadowed);
        // A surface outlives the fetch; only an owner that ends waits for it.
        if let Some(refresh) = refresh {
            self.keep_refresh(refresh);
        }
        self.note_opened();
        let background = session
            .background()
            .map_or_else(Weak::new, |background| Arc::downgrade(&background));
        let Started {
            session, closer, ..
        } = servo_agent_core::start(session, hosted, children, fanout);
        self.registry().map_err(Unopened::Manager)?.insert(
            session.id(),
            Registered {
                session: Arc::downgrade(&session),
                closer,
                workspace,
                installed,
                deferred,
                background,
                moved: false,
            },
        );
        // Only a session that opened has said them: an open that failed leaves them
        // for the next.
        self.inner
            .announced
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .extend(
                fresh
                    .into_iter()
                    .chain(shadowed.iter().cloned())
                    .map(|warning| announced_key(&warning)),
            );
        Ok(Assembled {
            session,
            warnings,
            shadowed,
            notes: Vec::new(),
        })
    }

    /// Stop keeping `session`, and hand back what closing it takes.
    fn take(&self, session: &Arc<dyn SessionHandle>) -> Result<Registered> {
        let id = session.id();
        // Removed only for the instance this handle names. The lock is released
        // before the close is awaited: teardown reads the store, and holding the
        // registry across it would stop every other session being opened.
        let mut open = self.registry()?;
        match open.get(&id) {
            Some(registered) if registered.holds(session) => open.remove(&id),
            _ => None,
        }
        .ok_or_else(|| Error::Invalid(format!("session {id} is not one this manager opened")))
    }

    fn closed(&self) -> MutexGuard<'_, Vec<Closing>> {
        self.inner
            .closed
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// The sessions this manager is driving, or the reason it stopped.
    fn registry(&self) -> Result<MutexGuard<'_, BTreeMap<SessionId, Registered>>> {
        self.inner
            .open
            .lock()
            .map_err(|_| Error::Other("the session registry was poisoned".to_owned()))
    }
}

/// The error for a `worktree` setting that was written while the session
/// waiting on it could not read it again, so the person does not write it twice.
fn saved_only(key: &str, error: &Error) -> Error {
    Error::Invalid(format!(
        "{key} was saved, but this session could not read the settings again, so its first prompt follows the old ones: {error}"
    ))
}

/// The workspace a frontend named, as the absolute string the store records.
///
/// A session is recorded under one spelling of its directory and looked up by it
/// again, so what a caller typed is not what the store keeps: a `.` recorded
/// verbatim is a session no other directory can find, and a path whose bytes are
/// not UTF-8 has no spelling to record at all. `None` stays `None`, which is what
/// tells a listing every workspace and a create the process's own.
///
/// Nothing but a directory is a workspace: `canonicalize` succeeds for a regular
/// file, and a session recorded under one is a session no turn can ever run in.
fn named(path: Option<&Path>) -> Result<Option<String>> {
    path.map(workspace).transpose()
}

/// Make the folder of a new chat, when `dir` is where chats are, or else the folder this process
/// is in.
fn new_chat(dir: Option<PathBuf>) -> std::result::Result<Option<NewChat>, Fail> {
    let home = sessions::home()?;
    let Some(dir) = dir.or_else(|| std::env::current_dir().ok()) else {
        return Ok(None);
    };
    if !is_in_chats(&home, &dir) {
        return Ok(None);
    }
    let chat = SessionStore::new(&home).new_chat();
    chat.map(Some).map_err(sessions::fail)
}

/// Settle the commands a killed servo left running, for a resume that may never
/// get as far as opening the session it names.
///
/// [`Manager::resume`] runs the same pass, and it is there the verdicts are
/// committed. This one is for the failure in between: a config or a plugin set
/// that will not load ends the command, and the processes a killed run left behind
/// must not still be writing to the workspace when it does, which includes the ones
/// a session below it left: they are stopped here too, and let go of, with their
/// verdicts kept in their own sessions for the resume that follows. Nothing is said about
/// a failure of its own — a resume that cannot reach its session reports that
/// itself, with more to say about it.
///
/// What it hands back is the workspace the session was stored in, because the
/// surface that starts next reads its settings from the directory the session
/// runs in: resuming project A from project B must load A's config, and by the
/// time the resume itself has loaded it the plugin set is already built. `None`
/// when the store cannot say — nothing stored yet, or a target that does not
/// resolve — which leaves the settings the ones where the command was typed.
pub(crate) fn settle_leftovers(target: &ResumeTarget) -> Option<SessionMeta> {
    let cwd = std::env::current_dir().ok()?;
    let here = workspace(&cwd).ok()?;
    let request = match target {
        ResumeTarget::Latest => Resume::Latest,
        ResumeTarget::Id(id) => Resume::Id(id.clone()),
        _ => return None,
    };
    // The opening settles what is in the directory's `run/` and hands the lock
    // back; it is dropped here, and the resume that follows takes it again. The
    // index it reads the workspace from is the one the store keeps beside the log,
    // so this is a read of the meta and not a second pass over the history.
    let opening = assemble::opening(Some(&request), Some(&here)).ok()?;
    let opened = opening.locked?.into_session().ok()?;
    Some(opened.meta())
}

pub(crate) fn workspace(path: &Path) -> Result<String> {
    let absolute = path.canonicalize().map_err(|error| {
        Error::Invalid(format!(
            "{} is not a directory this process can use: {error}",
            path.display()
        ))
    })?;
    if !absolute.is_dir() {
        return Err(Error::Invalid(format!(
            "{} is not a directory this process can use",
            path.display()
        )));
    }
    absolute.to_str().map(ToOwned::to_owned).ok_or_else(|| {
        Error::Invalid(format!(
            "{} is not a path this build can record",
            path.display()
        ))
    })
}

impl Manager {
    fn toggle_plugin(
        &self,
        session: Option<&Arc<dyn SessionHandle>>,
        name: &str,
        enabled: bool,
    ) -> Result<servo_agent_sdk::PluginToggle> {
        self.toggle(session, name, enabled).map_err(failed)
    }

    /// [`Manager::toggle_plugin`], keeping the hint apart for a caller that
    /// reports it on its own.
    fn toggle(
        &self,
        session: Option<&Arc<dyn SessionHandle>>,
        name: &str,
        enabled: bool,
    ) -> std::result::Result<servo_agent_sdk::PluginToggle, Fail> {
        // An edit is one that whatever opens next has to see.
        self.take_startup();
        let Uses {
            sources,
            set,
            runtime,
            stored_key,
        } = self.uses(session)?;
        let reload_sources = sources.clone();
        servo_agent_core::admin::set_enabled(
            servo_agent_core::admin::ToggleRequest {
                sources: &sources,
                set: &set,
                id: name,
                enabled,
                required: plugins::REQUIRED,
                runtime: &runtime,
                stored_key: stored_key.as_ref(),
            },
            || plugins::validate_candidate(&sources, name, enabled),
            || {
                let (_, set) = plugins::load_validated(&reload_sources, enabled)?;
                Ok(set)
            },
        )
        .map_err(app::fail_plugin)
    }

    /// What `session` depends on, or a session started here now when there is none, with
    /// the config and the plugins of the folder it works in.
    fn uses(&self, session: Option<&Arc<dyn SessionHandle>>) -> std::result::Result<Uses, Fail> {
        // What this manager keeps about the session asking, when one is and this
        // manager opened it.
        let live = match session {
            Some(handle) => self
                .registry()
                .map_err(|error| Fail::new(error.to_string(), "this is a bug in servo"))?
                .get(&handle.id())
                .filter(|registered| registered.holds(handle))
                .map(|registered| {
                    let workspace = PathBuf::from(&registered.workspace);
                    (handle, workspace, Arc::clone(&registered.installed))
                }),
            None => None,
        };
        // The session's own workspace, or else the surface's.
        let cwd = live
            .as_ref()
            .map(|(_, workspace, _)| workspace.clone())
            .or_else(|| self.surface_dir());
        let policy = self.policy();
        let frontend = self
            .inner
            .launch
            .as_ref()
            .map(|launch| launch.frontend.clone());
        let sources = app::sources_at(cwd.as_deref(), policy, self.given())?;
        let (sources, setup, set) = app::load_from(&sources.with_walk(self.seen()), Load::Listing)?;
        let walk = sources.walk();
        self.saw(walk.clone());
        let sources = sources.with_walk(walk);
        let selected_model = session.map(|handle| handle.model());
        let selected_model = selected_model
            .as_deref()
            .filter(|model| !model.trim().is_empty());
        let executor = session
            .and_then(|handle| handle.sandbox())
            .map(|posture| posture.executor)
            .or_else(|| Some(setup.runtime.sandbox_mode().to_owned()));
        // The config on disk is what the next run or reload gets. The session
        // may be running on something an edit has since moved away from, and
        // that is what must not be taken from under it.
        let next_stored_key = setup.runtime.stored_key(selected_model);
        let (provider_api, context_policy, stored_key) = match &live {
            Some((handle, _, installed)) => {
                let installed = installed
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner());
                let model = handle.model();
                (
                    Some(installed.provider_api(&model)),
                    installed.context_policy.clone(),
                    installed.stored_key(&model).or(next_stored_key),
                )
            }
            None => (
                setup
                    .runtime
                    .provider_api(selected_model)
                    .or_else(|| setup.runtime.default_provider_api()),
                set.context_policy().id().to_owned(),
                next_stored_key,
            ),
        };
        let runtime = PluginRuntimeView::default()
            .with_active_frontend(frontend)
            .with_provider_api(provider_api)
            .with_executor(executor)
            .with_context_policy(Some(context_policy));
        Ok(Uses {
            sources,
            set,
            runtime,
            stored_key,
        })
    }

    /// The folder `session` works in, when this manager has it open.
    fn workspace_of(&self, session: &Arc<dyn SessionHandle>) -> Result<Option<PathBuf>> {
        let registry = self.registry()?;
        let registered = registry
            .get(&session.id())
            .filter(|registered| registered.holds(session));
        Ok(registered.map(|registered| PathBuf::from(&registered.workspace)))
    }

    /// The sources a config command reads and writes: the user file this process
    /// resolved, whatever workspace the surface is in.
    pub(crate) fn config_sources(&self) -> std::result::Result<servo_agent_core::Sources, Fail> {
        Ok(app::process_sources()?
            .with_overrides(&self.given().overrides)
            .with_overrides(&self.given().entries.now()))
    }

    /// The sources of what is the owner's in every folder: the user config and the themes.
    /// Another session can have removed the folder this process stands in, and nothing of
    /// that is read from there.
    fn user_sources(&self) -> servo_agent_core::Sources {
        let here = std::env::current_dir().unwrap_or_default();
        servo_agent_core::Sources::from_process_in(here)
            .with_plugins_check(crate::plugins::takes)
            .with_overrides(&self.given().overrides)
    }

    /// One config write, with `<id>.disabled` toggled for `session` when there is
    /// one: what that session is using is what a disable is refused for.
    fn write_config(
        &self,
        session: Option<&Arc<dyn SessionHandle>>,
        write: impl FnOnce(
            &servo_agent_core::Sources,
            &dyn Fn(&str, bool) -> std::result::Result<servo_agent_sdk::PluginToggle, Fail>,
        ) -> std::result::Result<servo_agent_sdk::ConfigChange, Fail>,
    ) -> Result<servo_agent_sdk::ConfigChange> {
        // An edit is one that whatever opens next has to see.
        self.take_startup();
        let sources = self.user_sources().with_walk(self.seen());
        write(&sources, &|id, enabled| self.toggle(session, id, enabled)).map_err(failed)
    }

    /// The config of the project at `cwd`, else of the surface's folder, which has to be
    /// trusted.
    fn project_sources(&self, cwd: Option<PathBuf>) -> Result<servo_agent_core::Sources> {
        let cwd = cwd.or_else(|| self.surface_dir());
        let policy = ProjectConfigPolicy::RequireTrust;
        app::sources_at(cwd.as_deref(), policy, self.given()).map_err(failed)
    }
}

impl Manager {
    /// Build the new session `opening` and `prepared` describe, in the worktree
    /// `worktree` asks for. `prepare_in` prepares it again in one made now.
    pub(crate) async fn create_prepared(
        &self,
        opening: Opening,
        prepared: app::Prepared,
        new: Fresh,
        open: OpenOptions,
        prepare_in: impl FnOnce(&str) -> std::result::Result<app::Prepared, Fail> + Send + 'static,
    ) -> std::result::Result<Assembled, Unopened> {
        let Opening {
            store,
            cwd,
            left_behind,
            rewrite,
            unsettled,
            ..
        } = opening;
        let Fresh {
            worktree,
            unsaved,
            chat,
            before,
            first,
        } = new;
        // git runs on the blocking pool, off the thread driving the sessions.
        let asked = open.clone();
        let at_once = self.at_once;
        let held = first.clone();
        let (prepared, deferred, notes, warnings) = tokio::task::spawn_blocking(move || {
            // Refused while nothing is stored: the worktree's own config decides
            // for a session made in one, and a worktree refused here is discarded.
            let base = held.base.as_deref();
            let mut arranged = arranged(prepared, worktree, base, at_once, &asked, |path| {
                let next = prepare_in(path)?;
                accepted(&next, &asked, &held)?;
                Ok(next)
            })?;
            accepted(&arranged.0, &asked, &held)?;
            if let Some(deferred) = &mut arranged.1 {
                deferred.unsaved = unsaved;
                // Its permissions are carried over as they are when it moves.
                deferred.first = First {
                    permissions: assemble::StartPermissions::default(),
                    ..held
                };
            }
            Ok(arranged)
        })
        .await
        .map_err(|error| {
            Unopened::Manager(Error::Other(format!(
                "the session's worktree could not be settled: {error}"
            )))
        })?
        .map_err(Unopened::Refused)?;
        let workspace = assemble::workspace(None, &prepared, &cwd);
        let session = {
            let workspace = workspace.clone();
            let model_id = prepared.config.model.id.clone();
            let provider = prepared.config.model.provider.clone();
            let api = prepared.config.endpoint.api.clone();
            let creator = store.clone();
            tokio::task::spawn_blocking(move || {
                let new = NewSession {
                    cwd: workspace,
                    model: model_id,
                    provider,
                    api,
                    servo_version: SERVO_VERSION.to_owned(),
                };
                match chat {
                    Some(chat) => creator.create_chat(chat, new, unsaved),
                    None if unsaved => creator.create_unsaved(new),
                    None => creator.create(new),
                }
            })
            .await
            .map_err(|error| {
                Unopened::Manager(Error::Other(format!(
                    "the session could not be created: {error}"
                )))
            })?
            .map_err(|error| Unopened::Failed(sessions::fail(error)))?
        };
        let settled = Settled {
            store,
            left_behind,
            rewrite,
            unsettled,
            descendants: Vec::new(),
            warnings,
            deferred,
            open,
            notes,
            before,
            first,
        };
        self.build(settled, prepared, taken(session), workspace, false)
            .await
    }

    /// Bring back the session `opening` locked, as `prepare` prepares it once
    /// its index has been read.
    async fn resume_opened(
        &self,
        opening: Opening,
        open: OpenOptions,
        first: First,
        said: Option<fn(&Warning)>,
        prepare: impl FnOnce(&OpenSession) -> std::result::Result<app::Prepared, Fail> + Send + 'static,
    ) -> std::result::Result<Assembled, Unopened> {
        let Opening {
            store,
            cwd: started_in,
            locked,
            left_behind,
            rewrite,
            unsettled,
            recovery,
            skipped,
            descendants,
        } = opening;
        let Some(locked) = locked else {
            return Err(Unopened::Manager(Error::Invalid(NO_SESSION.to_owned())));
        };
        // The index read, the log repair, the config load, and the key resolution
        // block on files; they run on the blocking pool so the runtime can keep
        // driving the surface while they do.
        let given = self.given().clone();
        let (stored, torn, prepared, stored_cwd) =
            tokio::task::spawn_blocking(move || -> std::result::Result<_, Unopened> {
                // The index is read and the log repaired on the same lock, which is
                // where an unreadable log or an unidentified directory fails the
                // resume.
                let (stored, mut torn) = assemble::scan(locked).map_err(Unopened::Store)?;
                // An owner with a command line says it now, so a resume that
                // fails after this has still said it.
                if let Some(say) = said
                    && let Some(warning) = torn.take()
                {
                    say(&warning);
                }
                let stored_cwd = stored.meta().cwd;
                forks::come_back(&stored.meta(), &given)
                    .and_then(|()| assemble::has_its_folder(&stored.meta().id, &stored_cwd))
                    .map_err(Unopened::Refused)?;
                let prepared = prepare(&stored).map_err(Unopened::Failed)?;
                Ok((stored, torn, prepared, stored_cwd))
            })
            .await
            .map_err(|error| {
                Unopened::Manager(Error::Other(format!(
                    "the session could not be resumed: {error}"
                )))
            })??;
        let mut warnings = skipped;
        // A command the reconciliation could not settle may still be writing to
        // the workspace, so the frontend is told before it draws anything.
        warnings.extend(recovery);
        // A torn record is dropped rather than guessed at, but the frontend is
        // told: a conversation that quietly lost its last command is worse. The
        // message is kept bare, because every frontend adds its own `warning:`.
        warnings.extend(torn);
        let workspace = assemble::workspace(Some(stored_cwd), &prepared, &started_in);
        let settled = Settled {
            store,
            left_behind,
            rewrite,
            unsettled,
            descendants,
            warnings,
            // A resumed session keeps the directory it was started in.
            deferred: None,
            open,
            notes: Vec::new(),
            before: None,
            first,
        };
        self.build(settled, prepared, taken(stored), workspace, true)
            .await
    }
}

impl Manager {
    /// Open a new session as `opts` asks, over `opening` when the caller already
    /// settled one.
    pub(crate) async fn create_in(
        &self,
        opening: Option<Opening>,
        opts: CreateOpts,
    ) -> std::result::Result<Assembled, Unopened> {
        self.create_as(opening, opts, None, self.take_first()).await
    }

    /// [`create_in`](Self::create_in), for a session the command line asked for as
    /// `first` says. One that takes the place of another reads the names in its first
    /// message as `before` says.
    async fn create_as(
        &self,
        opening: Option<Opening>,
        opts: CreateOpts,
        before: Option<FirstNames>,
        first: First,
    ) -> std::result::Result<Assembled, Unopened> {
        // A frontend's session is the top of its tree: nothing spawned above it
        // to inherit a model from, and no stored log to resume.
        let CreateOpts {
            cwd: asked,
            mut model,
            mut worktree,
            unsaved,
            purpose,
            read_only,
            only_command,
            handed_off_from,
            mut open,
            ..
        } = opts;
        let policy = self.policy();
        let mut first = first;
        first.purpose = purpose.or(first.purpose);
        first.read_only_if_held |= read_only;
        first.only_command = only_command.or(first.only_command);
        first.handed_off_from = handed_off_from.or(first.handed_off_from);
        first.source = first.source.or(*self.sessions_source());
        if first.agent.is_some() {
            let dir = asked.clone().or_else(|| self.surface_dir());
            let overrides = self.given().clone();
            let settling = (first, model, open, worktree);
            (first, model, open, worktree) = tokio::task::spawn_blocking(move || {
                let (mut first, mut model, mut open, worktree) = settling;
                first.define(dir.as_deref(), &mut model, &mut open, policy, &overrides)?;
                // One it could not write to is of no use.
                let worktree = match &first.run_as {
                    Some(spec) => run::defined_worktree(spec, worktree, Access::Human)?,
                    None => worktree,
                };
                Ok((first, model, open, worktree))
            })
            .await
            .map_err(|error| {
                Unopened::Manager(Error::Other(format!(
                    "the agent definition could not be read: {error}"
                )))
            })?
            .map_err(Unopened::Refused)?;
        }
        if first.read_only() {
            // The flags are refused together, so one asked for here comes from a definition.
            if matches!(worktree, WorktreeChoice::New(_)) {
                return Err(Unopened::Refused(Fail::new(
                    "this agent definition works in a worktree of its own, which a read-only \
                     session cannot have",
                    "drop --read-only, or pass --no-worktree",
                )));
            }
            worktree = WorktreeChoice::Off;
        }
        // One that is started where a chat works is a chat too, with a folder of its own.
        let dir = asked.clone().or_else(|| self.surface_dir());
        let chat = tokio::task::spawn_blocking(move || new_chat(dir))
            .await
            .map_err(|error| {
                Unopened::Manager(Error::Other(format!(
                    "the folder of the chat could not be made: {error}"
                )))
            })?
            .map_err(Unopened::Refused)?;
        let asked = match &chat {
            Some(chat) => {
                worktree = WorktreeChoice::Off;
                Some(chat.folder().to_path_buf())
            }
            None => asked,
        };
        let branching = matches!(worktree, WorktreeChoice::New(_));
        let prepare_model = model.clone();
        let again = self.given().clone();
        let overrides = again.clone();
        let asks = open.clone();
        let manager = self.clone();
        // The store's opening, the config load, the key resolution, and the
        // session's directory are all filesystem work; a current-thread runtime
        // has no other thread to drive the frontend while they run.
        let (opening, prepared) = tokio::task::spawn_blocking(move || {
            // A new worktree branches from the directory asked for, or else from
            // the one this surface started in.
            let asked = match branching {
                true => asked.or_else(|| manager.surface_dir()),
                false => asked,
            };
            let here = named(asked.as_deref()).map_err(Unopened::Manager)?;
            let startup = manager.take_startup();
            let walk = std::mem::take(&mut *manager.walk());
            let opening = match opening {
                Some(opening) => opening,
                None => assemble::opening(None, here.as_deref()).map_err(Unopened::Store)?,
            };
            let prepared = assemble::prepare_opening(
                startup,
                walk,
                prepare_model.as_deref(),
                here.as_deref(),
                policy,
                manager.given(),
            )
            .and_then(|prepared| {
                facts::informed(prepared, &asks, || {
                    let (model, cwd) = (prepare_model.as_deref(), here.as_deref());
                    assemble::prepare_with_policy(model, cwd, policy, &overrides)
                })
            })
            .map_err(Unopened::Failed)?;
            Ok::<_, Unopened>((opening, prepared))
        })
        .await
        .map_err(|error| {
            Unopened::Manager(Error::Other(format!(
                "the session could not be opened: {error}"
            )))
        })??;
        let new = Fresh {
            worktree,
            unsaved,
            chat,
            before,
            first,
        };
        self.create_prepared(opening, prepared, new, open, move |path| {
            assemble::prepare_with_policy(model.as_deref(), Some(path), policy, &again)
        })
        .await
    }

    /// Bring back the session `opening` locked, on `model` when one is asked for.
    /// `said` is told a torn log as soon as it is read.
    pub(crate) async fn resume_in(
        &self,
        opening: Opening,
        model: Option<String>,
        open: OpenOptions,
        said: Option<fn(&Warning)>,
    ) -> std::result::Result<Assembled, Unopened> {
        let policy = self.policy();
        let overrides = self.given().clone();
        let mut first = self.take_first();
        let (mut model, mut open) = (model, open);
        if first.agent.is_some() {
            // Where the session is, as its config is read there. In a host that is not where
            // the terminal was started.
            let stored = opening
                .locked
                .as_ref()
                .and_then(servo_agent_core::LockedDir::cwd);
            let dir = stored.map(PathBuf::from).or_else(|| self.surface_dir());
            let given = overrides.clone();
            (first, model, open) = tokio::task::spawn_blocking(move || {
                first.define(dir.as_deref(), &mut model, &mut open, policy, &given)?;
                Ok((first, model, open))
            })
            .await
            .map_err(|error| {
                Unopened::Manager(Error::Other(format!(
                    "the agent definition could not be read: {error}"
                )))
            })?
            .map_err(Unopened::Refused)?;
        }
        let startup = self.take_startup();
        let walk = std::mem::take(&mut *self.walk());
        let asks = open.clone();
        self.resume_opened(opening, open, first, said, move |stored| {
            // The stored provider is what the session resumes on, and a provider
            // that has since been removed or lost its key would fail here: the
            // override is read into the spec so the replacement is chosen before
            // setup.
            let spec = assemble::spec(model.as_deref(), Some(stored));
            let cwd = stored.meta().cwd;
            let prepared = assemble::prepare_opening(
                startup,
                walk,
                spec.as_deref(),
                Some(&cwd),
                policy,
                &overrides,
            )?;
            facts::informed(prepared, &asks, || {
                assemble::prepare_with_policy(spec.as_deref(), Some(&cwd), policy, &overrides)
            })
        })
        .await
    }

    /// What the names in the message that `session` moves for mean: the person who typed
    /// it saw the files of `source`, committed or not, and the skills of this session.
    fn first_names(&self, session: &Arc<dyn SessionHandle>, source: &Path) -> FirstNames {
        let protected = session.sandbox().map(|posture| posture.protected_paths);
        FirstNames {
            session: session.id(),
            folder: source.to_path_buf(),
            protected: protected.unwrap_or_default(),
            commands: self.slash_commands(session).unwrap_or_default(),
        }
    }

    /// Settle where a session created with `WorktreeChoice::Auto` belongs.
    pub(crate) async fn place(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> std::result::Result<Move, Unopened> {
        self.place_once(session, |_| async { Ok(()) }).await
    }

    /// The same, with a last thing to do for a session that is about to take the place of
    /// `session`. If that fails, nothing has moved.
    pub(crate) async fn place_once<F>(
        &self,
        session: &Arc<dyn SessionHandle>,
        ready: impl FnOnce(Arc<dyn SessionHandle>) -> F,
    ) -> std::result::Result<Move, Unopened>
    where
        F: Future<Output = std::result::Result<(), Fail>>,
    {
        let Some(deferred) = self.take_deferred(session).map_err(Unopened::Manager)? else {
            return Ok(Move::Kept { note: None });
        };
        // With the setting off nothing is being decided, so no hook is asked.
        if !deferred.worktrees.auto() {
            return Ok(Move::Kept { note: None });
        }
        // Whatever else the session is sent waits for this, and goes on where it is if this
        // fails. One that has done something already is not taken away from what it did.
        let Some(held) = self.hold(session).await else {
            return Ok(Move::Kept { note: None });
        };
        let moved = self.make_place(session, &deferred, held, ready).await;
        if moved.is_err() {
            // Nothing was decided about where the session belongs, so the next send asks
            // again.
            self.restore_deferred(session, deferred)
                .map_err(Unopened::Manager)?;
        }
        moved
    }

    async fn hold(&self, session: &Arc<dyn SessionHandle>) -> Option<Held> {
        let closer = self.registered(session, |registered| registered.closer.clone())?;
        closer.hold().await
    }

    /// Give the session a worktree if it is to have one, and a session in it that takes its
    /// place and reads what is `held` back. What fails after the worktree is there takes it
    /// away again, so that a retry does not draw a second one beside it.
    async fn make_place<F>(
        &self,
        session: &Arc<dyn SessionHandle>,
        deferred: &Deferred,
        held: Held,
        ready: impl FnOnce(Arc<dyn SessionHandle>) -> F,
    ) -> std::result::Result<Move, Unopened>
    where
        F: Future<Output = std::result::Result<(), Fail>>,
    {
        let mut payload = HookPayload::new(HookPoint::WorktreeCreate);
        payload.source = Some("auto".to_owned());
        payload.cwd = Some(deferred.source.display().to_string());
        payload.root = deferred
            .worktrees
            .resolved_root()
            .map(|root| root.display().to_string());
        if let Some(reason) = hook_refusal(session.fire_hook(payload).await) {
            return Err(Unopened::Manager(Error::Invalid(format!(
                "Automatic worktree placement was blocked: {reason}"
            ))));
        }
        let placing = deferred.clone();
        let placement =
            tokio::task::spawn_blocking(move || placing.worktrees.place(&placing.source))
                .await
                .map_err(|error| {
                    Unopened::Manager(Error::Other(format!(
                        "the session's worktree could not be settled: {error}"
                    )))
                })?;
        let made = match placement.map_err(Unopened::Refused)? {
            Placement::Kept(note) => return Ok(Move::Kept { note }),
            Placement::Made(made) => made,
        };
        let opened = match self.replace(session, deferred, &made).await {
            Ok(opened) => match ready(Arc::clone(&opened.session)).await {
                Ok(()) => Ok(opened),
                Err(fail) => {
                    // Nobody has used it, so it leaves nothing behind.
                    let _ = self.close(opened.session, EndReason::Error).await;
                    Err(Unopened::Failed(fail))
                }
            },
            Err(error) => Err(error),
        };
        let mut opened = match opened {
            Ok(opened) => opened,
            Err(error) => {
                let source = deferred.source.clone();
                let created = made.created.clone();
                let worktrees = deferred.worktrees.clone();
                let _ =
                    tokio::task::spawn_blocking(move || worktrees.discard(&source, &created)).await;
                return Err(error);
            }
        };
        if let Some(there) = self.hold(&opened.session).await {
            held.hand_on(&there).await;
        }
        if let Ok(mut open) = self.registry()
            && let Some(left) = open.get_mut(&session.id())
            && left.holds(session)
        {
            left.moved = true;
        }
        let note = made.lines().join("\n");
        opened.warnings.extend(made.warnings);
        Ok(Move::Moved {
            opened: Box::new(opened),
            note,
        })
    }

    /// Open the session that takes the place of `session` in the worktree that was `made`
    /// for it, with what the owner has chosen.
    async fn replace(
        &self,
        session: &Arc<dyn SessionHandle>,
        deferred: &Deferred,
        made: &Made,
    ) -> std::result::Result<Assembled, Unopened> {
        let opts = replacement(
            deferred,
            &made.created.path,
            session.model(),
            session.reasoning().effort.as_deref(),
        );
        let names = self.first_names(session, &deferred.source);
        let first = First {
            // The owner may have changed it since.
            name: session.title(),
            ..deferred.first.clone()
        };
        // Boxed, because a replacement is opened by the path that opened this one.
        let mut opened = Box::pin(self.create_as(None, opts, Some(names), first)).await?;
        if let Some(effort) = carried_effort(&session.reasoning(), &opened.session.reasoning())
            && let Err(error) = opened.session.set_reasoning(Some(&effort)).await
        {
            opened.warnings.push(Warning::new(
                format!("the reasoning effort {effort} was not carried into the worktree: {error}"),
                "set the reasoning effort again in the new worktree session, then retry",
            ));
        }
        // The mode the owner chose is this session's and in no config, so the
        // replacement would otherwise run what the owner asked to see first.
        if let Some(mode) = chosen_mode(session).await
            && let Err(error) = opened.session.set_permission_mode(mode).await
        {
            opened.warnings.push(Warning::new(
                format!(
                    "permission mode {} was not saved in the worktree's session: {error}",
                    mode.as_str()
                ),
                "check it with /permissions before the next message",
            ));
        }
        Ok(opened)
    }
}

impl Manager {
    /// Do `work` with the fork `session`, whose log it adds to. The fork can be open here,
    /// in another process, or nowhere.
    async fn with_fork(
        &self,
        session: &SessionId,
        work: impl FnOnce(&Fork<'_>, Log<'_>) -> std::result::Result<Taken, Fail> + Send + 'static,
    ) -> Result<Taken> {
        let here = {
            let registry = self.registry()?;
            registry
                .get(session)
                .and_then(|open| open.session.upgrade())
        };
        take::with(self.given(), session, here, work).await
    }
}

#[async_trait]
impl Sessions for Manager {
    async fn create(&self, opts: CreateOpts) -> Result<Opened> {
        Ok(self.create_in(None, opts).await?.into())
    }

    async fn resume(&self, opts: ResumeOpts) -> Result<Opened> {
        let ResumeOpts {
            target,
            cwd,
            model,
            open,
            ..
        } = opts;
        let request = match target {
            ResumeTarget::Latest => Resume::Latest,
            ResumeTarget::Id(id) => Resume::Id(id),
            _ => {
                return Err(Error::Invalid(
                    "the resume target is not one this build recognizes".to_owned(),
                ));
            }
        };
        let here = self
            .on_blocking_pool("the resume", move |_| workspace(&cwd))
            .await?;
        let opening = assemble::opening_without_blocking(Some(request), Some(here)).await?;
        Ok(self.resume_in(opening, model, open, None).await?.into())
    }

    async fn list(&self, filter: ListFilter) -> Result<Listing> {
        let limit = filter.limit.unwrap_or(LIST_LIMIT);
        let filter_cwd = filter.cwd;
        // A listing stats and reads every session's log, and canonicalizes
        // workspaces: none of that belongs on the thread driving the surface.
        tokio::task::spawn_blocking(move || {
            let (store, _) = sessions::store().map_err(failed)?;
            let cwd = named(filter_cwd.as_deref())?;
            let listed = store
                .list(cwd.as_deref())
                .map_err(|error| failed(sessions::fail(error)))?;
            Ok(listing(listed, limit))
        })
        .await
        .map_err(|error| Error::Other(format!("the listing did not finish: {error}")))?
    }

    async fn fork(&self, opts: ForkOpts) -> Result<Forked> {
        // A fork copies files, which may be large, so it runs where a blocking
        // copy cannot stall the surface that asked for it.
        self.on_blocking_pool("the fork", move |manager| {
            let (store, _) = sessions::store().map_err(failed)?;
            let source = store
                .resolve(&opts.source)
                .map_err(|error| failed(sessions::fail(error)))?;
            forks::Asked::of(&store, &source, &opts, manager.given())
                .fork()
                .map_err(failed)
        })
        .await
    }

    async fn fork_start(&self, opts: &ForkOpts) -> Result<ForkStart> {
        let opts = opts.clone();
        // It compares files, as many as the checkout has.
        self.on_blocking_pool("the comparison", move |manager| {
            let (store, _) = sessions::store().map_err(failed)?;
            let source = store
                .resolve(&opts.source)
                .map_err(|error| failed(sessions::fail(error)))?;
            forks::Asked::of(&store, &source, &opts, manager.given())
                .start()
                .map_err(failed)
        })
        .await
    }

    async fn fork_changes(&self, session: &SessionId) -> Result<ForkChanges> {
        let id = session.clone();
        self.on_blocking_pool("the comparison", move |manager| {
            let (store, _) = sessions::store().map_err(failed)?;
            Fork::stored(&store, &id, manager.given())
                .and_then(|fork| fork.changes())
                .map_err(failed)
        })
        .await
    }

    async fn fork_file(&self, changes: &ForkChanges, file: usize) -> Result<FileDiff> {
        let no_file = || Error::Invalid("there is no such file".to_owned());
        let file = changes.files.get(file).cloned().ok_or_else(no_file)?;
        let id = changes.session.clone();
        self.on_blocking_pool("the comparison", move |manager| {
            let (store, _) = sessions::store().map_err(failed)?;
            Fork::stored(&store, &id, manager.given())
                .and_then(|fork| fork.file(&file))
                .map_err(failed)
        })
        .await
    }

    async fn fork_take(&self, session: &SessionId, seen: &str) -> Result<Taken> {
        let seen = seen.to_owned();
        self.with_fork(session, move |fork, log| fork.take(log, Some(&seen)))
            .await
    }

    async fn fork_untake(&self, session: &SessionId) -> Result<Taken> {
        let id = session.clone();
        // Named by the session it came into, a take is found by when it was.
        let last = self.on_blocking_pool("the search", move |_| {
            let (store, _) = sessions::store().map_err(failed)?;
            Fork::taken_last(&store, &id).map_err(failed)
        });
        let fork = last.await?;
        self.with_fork(fork.as_ref().unwrap_or(session), |fork, log| {
            fork.untake(log)
        })
        .await
    }

    fn models(&self) -> Vec<String> {
        Vec::new()
    }

    async fn close(&self, session: Arc<dyn SessionHandle>, reason: EndReason) -> Result<()> {
        // Decided in one step, so of two calls for a handle one closes it and
        // the other returns only once that is done.
        let first = {
            let mut closed = self.closed();
            closed.retain(|(handle, _)| handle.strong_count() > 0);
            match closed.iter().find(|(handle, _)| holds(handle, &session)) {
                Some((_, done)) => Err(Arc::clone(done)),
                None => {
                    let registered = self.take(&session)?;
                    let done = Arc::new(tokio::sync::Mutex::new(()));
                    // A lock nothing else has seen is free to take.
                    let held = Arc::clone(&done).try_lock_owned().ok();
                    closed.push((Arc::downgrade(&session), done));
                    Ok((registered, held))
                }
            }
        };
        match first {
            Err(done) => {
                drop(done.lock().await);
                Ok(())
            }
            Ok((registered, _held)) => {
                let ended = registered.closer.close(reason).await;
                if registered.moved {
                    forget(&session).await;
                } else {
                    crate::storage::ended(&*session).await;
                    self.tidy(&session).await;
                }
                ended
            }
        }
    }
}

/// The store that holds `session`, unless it is in none.
fn store_of(session: &Arc<dyn SessionHandle>) -> Option<SessionStore> {
    let dir = session.dir();
    dir.as_deref().and_then(Path::parent).map(SessionStore::at)
}

/// Delete the log of `session`, which has ended, if it has one. All it says is that a hook
/// was asked and what was chosen, and the session that took its place has the latter.
async fn forget(session: &Arc<dyn SessionHandle>) {
    let id = session.id();
    let Some(store) = store_of(session) else {
        return;
    };
    // One that cannot be deleted stays, as a session that says nothing.
    let deleted = move || {
        let locked = crate::agent::lock(&store, &id).ok()?;
        store.remove(locked).ok()
    };
    let _ = tokio::task::spawn_blocking(deleted).await;
}

#[async_trait]
impl SessionControl for Manager {
    async fn startup(&self) -> Result<StartupStep> {
        if self.inner.launch.is_none() {
            return Ok(StartupStep::ready(StartupAnswer::proceed()));
        }
        let work = {
            // Held from the look to the write, so of two calls one starts it.
            let mut settling = self
                .inner
                .settling
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if settling.is_some() {
                return Err(Error::Invalid(
                    "startup runs once, and was asked for already".to_owned(),
                ));
            }
            let manager = self.clone();
            let work = tokio::task::spawn_blocking(move || manager.settle());
            *settling = Some(work.abort_handle());
            work
        };
        finished("the startup", work).await
    }

    async fn answer_startup(&self, accept: bool) -> Result<StartupAnswer> {
        self.on_blocking_pool("the startup answer", move |manager| {
            let Some(question) = manager
                .inner
                .question
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .take()
            else {
                return Ok(StartupAnswer::proceed());
            };
            let Pending { question, about } = question;
            if let Some(dir) = about {
                // It ends with the list still up, so why it failed is said there.
                let decision = question.answer(accept).map_err(failed)?;
                let trust::Decision::Continue { loaded, warning } = decision else {
                    return Ok(StartupAnswer::stop());
                };
                manager
                    .projects()
                    .treat(&dir, loaded.sources().project_config);
                let warnings = warning.into_iter().collect();
                return Ok(StartupAnswer::proceed().with_warnings(warnings));
            }
            let decision = question
                .answer(accept)
                .map_err(|fail| manager.unsettled(fail))?;
            let (config, warning) = match decision {
                trust::Decision::Quit(farewell) => {
                    let _ = manager.inner.farewell.set(farewell);
                    return Ok(StartupAnswer::stop());
                }
                trust::Decision::Continue { loaded, warning } => (*loaded, warning),
            };
            manager
                .start_from(config, warning)
                .map_err(|fail| manager.unsettled(fail))
        })
        .await
    }

    async fn startup_in(&self, dir: &Path) -> Result<StartupStep> {
        let dir = dir.to_path_buf();
        self.on_blocking_pool("the project of that session", move |manager| {
            manager.settle_elsewhere(&dir).map_err(failed)
        })
        .await
    }

    async fn before_first_send(&self, session: &Arc<dyn SessionHandle>) -> Result<Placed> {
        Ok(match self.place(session).await? {
            Move::Kept { note } => Placed::Kept { note },
            Move::Moved { opened, note } => Placed::Moved {
                opened: (*opened).into(),
                note,
            },
        })
    }

    async fn hold_turns(&self, id: &SessionId) -> Result<Option<TurnHold>> {
        let id = id.clone();
        tokio::task::spawn_blocking(move || {
            let (store, _) = sessions::store().map_err(failed)?;
            match store.hold_turns(&id) {
                // One that is gone runs none.
                Err(StoreError::NotFound(_)) => Ok(Some(Box::new(()) as TurnHold)),
                Ok(lock) => Ok(lock.map(|lock| Box::new(lock) as TurnHold)),
                Err(error) => Err(failed(sessions::fail(error))),
            }
        })
        .await
        .map_err(|error| Error::Other(format!("the session could not be held: {error}")))?
    }

    async fn holder(&self, id: &SessionId) -> Result<Option<u32>> {
        let id = id.clone();
        tokio::task::spawn_blocking(move || {
            let (store, _) = sessions::store().map_err(failed)?;
            match store.holder(&id) {
                // A run that is not saved can end between a listing and this.
                Err(StoreError::NotFound(_)) => Ok(None),
                held => held.map_err(|error| failed(sessions::fail(error))),
            }
        })
        .await
        .map_err(|error| Error::Other(format!("the holder lookup did not finish: {error}")))?
    }
}

impl SessionSurfaces for Manager {
    fn presentation(&self, cwd: &Path) -> Presentation {
        presentation_of(&app::tui_at_policy(Some(cwd), self.policy(), self.given()))
    }

    fn model_names(&self, cwd: &Path) -> ModelNames {
        let (names, walk) =
            app::names_at_policy(Some(cwd), self.policy(), self.given(), self.seen());
        self.saw(walk);
        names
    }

    fn slash_commands(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<SlashCommandEntry>>> {
        let installed = self
            .registry()
            .ok()?
            .get(&session.id())
            .filter(|registered| registered.holds(session))
            .map(|registered| Arc::clone(&registered.installed))?;
        let installed = installed
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        Some(installed.slash_commands())
    }

    fn prompt_adornments(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<dyn PromptAdornment>>> {
        let installed = self
            .registry()
            .ok()?
            .get(&session.id())
            .filter(|registered| registered.holds(session))
            .map(|registered| Arc::clone(&registered.installed))?;
        let installed = installed
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        Some(installed.prompt_adornments.clone())
    }

    fn statuses(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<dyn StatusContribution>>> {
        let installed = self
            .registry()
            .ok()?
            .get(&session.id())
            .filter(|registered| registered.holds(session))
            .map(|registered| Arc::clone(&registered.installed))?;
        let installed = installed
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        Some(installed.statuses.clone())
    }

    fn auto_merge(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Option<Arc<dyn servo_agent_sdk::AutoMerge>> {
        let installed = self
            .registry()
            .ok()?
            .get(&session.id())
            .filter(|registered| registered.holds(session))
            .map(|registered| Arc::clone(&registered.installed))?;
        let installed = installed
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        installed.auto_merge.clone()
    }

    fn jobs(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Option<Arc<dyn servo_agent_sdk::SessionJobs>> {
        let installed = self
            .registry()
            .ok()?
            .get(&session.id())
            .filter(|registered| registered.holds(session))
            .map(|registered| Arc::clone(&registered.installed))?;
        let installed = installed
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        installed.jobs.clone()
    }

    fn widgets(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Option<Arc<dyn servo_agent_sdk::Widgets>> {
        let installed = self
            .registry()
            .ok()?
            .get(&session.id())
            .filter(|registered| registered.holds(session))
            .map(|registered| Arc::clone(&registered.installed))?;
        let installed = installed
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        installed.widgets.clone()
    }

    fn dictations(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<dyn servo_agent_sdk::Dictation>>> {
        let installed = self
            .registry()
            .ok()?
            .get(&session.id())
            .filter(|registered| registered.holds(session))
            .map(|registered| Arc::clone(&registered.installed))?;
        let installed = installed
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        Some(installed.dictations.clone())
    }
}

/// What a session cannot do without, and where that was read from.
struct Uses {
    sources: servo_agent_core::Sources,
    set: servo_agent_core::PluginSet,
    runtime: PluginRuntimeView,
    stored_key: Option<servo_agent_core::StoredKey>,
}

#[async_trait]
impl PluginAdmin for Manager {
    async fn plugins(&self) -> Result<Vec<servo_agent_sdk::PluginListing>> {
        self.on_blocking_pool("the plugin listing", |manager| {
            let folder = manager.surface_dir();
            let sources = app::sources_at(folder.as_deref(), manager.policy(), manager.given())
                .map_err(failed)?;
            let (sources, _, set) =
                app::load_from(&sources.with_walk(manager.seen()), Load::Listing)
                    .map_err(failed)?;
            manager.saw(sources.walk());
            Ok(servo_agent_core::admin::listing(&set, plugins::REQUIRED))
        })
        .await
    }

    async fn plugins_for_session(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Result<Vec<servo_agent_sdk::PluginListing>> {
        let session = Arc::clone(session);
        self.on_blocking_pool("the plugin listing", move |manager| {
            let uses = manager.uses(Some(&session)).map_err(failed)?;
            Ok(servo_agent_core::admin::session_listing(
                &uses.set,
                plugins::REQUIRED,
                &uses.runtime,
                uses.stored_key.as_ref(),
            ))
        })
        .await
    }

    async fn set_plugin_enabled(
        &self,
        name: &str,
        enabled: bool,
    ) -> Result<servo_agent_sdk::PluginToggle> {
        let name = name.to_owned();
        self.on_blocking_pool("the plugin change", move |manager| {
            manager.toggle_plugin(None, &name, enabled)
        })
        .await
    }

    async fn set_plugin_enabled_for_session(
        &self,
        session: &Arc<dyn SessionHandle>,
        name: &str,
        enabled: bool,
    ) -> Result<servo_agent_sdk::PluginToggle> {
        let (session, name) = (Arc::clone(session), name.to_owned());
        self.on_blocking_pool("the plugin change", move |manager| {
            manager.toggle_plugin(Some(&session), &name, enabled)
        })
        .await
    }

    async fn edit_plugin_setting(
        &self,
        edit: &servo_agent_sdk::SettingEdit,
    ) -> Result<servo_agent_sdk::SettingEditReport> {
        let edit = edit.clone();
        if edit.keep_trust {
            for_a_person("a project's trust is not renewed")?;
        }
        self.on_blocking_pool("the setting edit", move |manager| {
            let sources = app::sources_at(
                manager.surface_dir().as_deref(),
                manager.policy(),
                manager.given(),
            )
            .map_err(failed)?;
            servo_agent_core::edit_plugin_setting(&sources, &edit)
                .map_err(|error| failed(app::fail_from(error)))
        })
        .await
    }

    async fn approve_entry(
        &self,
        plugin: &str,
        name: &str,
        definition: &servo_agent_sdk::Sha256Hex,
    ) -> Result<()> {
        for_a_person("nothing is approved")?;
        let (plugin, name) = (plugin.to_owned(), name.to_owned());
        let definition = definition.clone();
        self.on_blocking_pool("the approval", move |manager| {
            let sources = app::sources_at(
                manager.surface_dir().as_deref(),
                manager.policy(),
                manager.given(),
            )
            .map_err(failed)?;
            servo_agent_core::approve_plugin_entry(&sources, &plugin, &name, &definition)
                .map(drop)
                .map_err(|error| failed(app::fail_from(error)))
        })
        .await
    }

    fn packages(&self) -> Option<Arc<dyn servo_agent_sdk::packages::PackageAdmin>> {
        for_a_person("no Agent Plugin is changed").ok()?;
        Some(Arc::new(Owned::new(self.user_sources())))
    }
}

/// Refuse what only a person may do when a command that the model ran started this process.
pub(crate) fn for_a_person(what: &str) -> Result<()> {
    match Access::from_env() {
        Access::Human => Ok(()),
        Access::AgentBash => Err(Error::Invalid(format!(
            "{what} from a command that the model ran"
        ))),
    }
}

#[async_trait]
impl ConfigAdmin for Manager {
    async fn config_list(&self) -> Result<Vec<servo_agent_sdk::ConfigEntry>> {
        self.on_blocking_pool("the config listing", |manager| {
            let sources = manager.config_sources().map_err(failed)?;
            config::entries(&sources).map_err(failed)
        })
        .await
    }

    async fn config_settings(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Result<Vec<servo_agent_sdk::ConfigSetting>> {
        let session = Arc::clone(session);
        self.on_blocking_pool("the settings", move |manager| {
            let folder = manager.workspace_of(&session)?;
            let sources = app::sources_at(
                folder.or_else(|| manager.surface_dir()).as_deref(),
                manager.policy(),
                manager.given(),
            )
            .map_err(failed)?;
            config::settings(&sources).map_err(failed)
        })
        .await
    }

    async fn config_get(&self, key: &str) -> Result<Option<serde_json::Value>> {
        let key = key.to_owned();
        self.on_blocking_pool("the config read", move |manager| {
            let sources = manager.config_sources().map_err(failed)?;
            config::get(&sources, &key).map_err(failed)
        })
        .await
    }

    async fn config_set(&self, key: &str, value: &str) -> Result<servo_agent_sdk::ConfigChange> {
        let (key, value) = (key.to_owned(), value.to_owned());
        self.on_blocking_pool("the config write", move |manager| {
            manager.write_config(None, |sources, toggle| {
                config::set(sources, &key, &value, toggle)
            })
        })
        .await
    }

    async fn config_unset(&self, key: &str) -> Result<servo_agent_sdk::ConfigChange> {
        let key = key.to_owned();
        self.on_blocking_pool("the config write", move |manager| {
            manager.write_config(None, |sources, toggle| config::unset(sources, &key, toggle))
        })
        .await
    }

    async fn config_set_for_session(
        &self,
        session: &Arc<dyn SessionHandle>,
        key: &str,
        value: &str,
    ) -> Result<servo_agent_sdk::ConfigChange> {
        let session = Arc::clone(session);
        let (key, value) = (key.to_owned(), value.to_owned());
        self.on_blocking_pool("the config write", move |manager| {
            let change = manager.write_config(Some(&session), |sources, toggle| {
                config::set(sources, &key, &value, toggle)
            })?;
            manager
                .resettle(&session, &change.key)
                .map_err(|error| saved_only(&change.key, &error))?;
            Ok(change)
        })
        .await
    }

    async fn config_unset_for_session(
        &self,
        session: &Arc<dyn SessionHandle>,
        key: &str,
    ) -> Result<servo_agent_sdk::ConfigChange> {
        let (session, key) = (Arc::clone(session), key.to_owned());
        self.on_blocking_pool("the config write", move |manager| {
            let change = manager.write_config(Some(&session), |sources, toggle| {
                config::unset(sources, &key, toggle)
            })?;
            manager
                .resettle(&session, &change.key)
                .map_err(|error| saved_only(&change.key, &error))?;
            Ok(change)
        })
        .await
    }

    async fn draft_project_rule(
        &self,
        session: &Arc<dyn SessionHandle>,
        rule: &servo_agent_sdk::StricterRule,
    ) -> Result<Option<servo_agent_sdk::ConfigDraft>> {
        let (cwd, rule) = (session.cwd(), rule.clone());
        self.on_blocking_pool("the project's rules", move |manager| {
            let sources = manager.project_sources(cwd)?;
            servo_agent_core::draft_project_rule(&sources, &rule)
                .map_err(|error| failed(app::fail_from(error)))
        })
        .await
    }

    async fn add_project_rule(
        &self,
        session: &Arc<dyn SessionHandle>,
        rule: &servo_agent_sdk::StricterRule,
        draft: &servo_agent_sdk::ConfigDraft,
    ) -> Result<bool> {
        for_a_person("a project's trust is not renewed")?;
        let (cwd, rule, draft) = (session.cwd(), rule.clone(), draft.clone());
        self.on_blocking_pool("the project's rules", move |manager| {
            let sources = manager.project_sources(cwd)?;
            servo_agent_core::add_project_rule(&sources, &rule, &draft)
                .map_err(|error| failed(app::fail_from(error)))
        })
        .await
    }

    async fn draft_project_hook(
        &self,
        session: &Arc<dyn SessionHandle>,
        hook: &servo_agent_sdk::CommandHook,
    ) -> Result<Option<servo_agent_sdk::ConfigDraft>> {
        let (cwd, hook) = (session.cwd(), hook.clone());
        self.on_blocking_pool("the project's hooks", move |manager| {
            let sources = manager.project_sources(cwd)?;
            servo_agent_core::draft_project_hook(&sources, &hook)
                .map_err(|error| failed(app::fail_from(error)))
        })
        .await
    }

    async fn add_project_hook(
        &self,
        session: &Arc<dyn SessionHandle>,
        hook: &servo_agent_sdk::CommandHook,
        draft: &servo_agent_sdk::ConfigDraft,
    ) -> Result<bool> {
        for_a_person("a project's trust is not renewed")?;
        let (cwd, hook, draft) = (session.cwd(), hook.clone(), draft.clone());
        self.on_blocking_pool("the project's hooks", move |manager| {
            let sources = manager.project_sources(cwd)?;
            servo_agent_core::add_project_hook(&sources, &hook, &draft)
                .map_err(|error| failed(app::fail_from(error)))
        })
        .await
    }

    async fn write_project_part(
        &self,
        session: &Arc<dyn SessionHandle>,
        file: &Path,
        old: Option<&str>,
        new: &str,
    ) -> Result<bool> {
        for_a_person("a project's trust is not renewed")?;
        let (cwd, file) = (session.cwd(), file.to_path_buf());
        let (old, new) = (old.map(str::to_owned), new.to_owned());
        self.on_blocking_pool("the project's agents and skills", move |manager| {
            let sources = manager.project_sources(cwd)?;
            servo_agent_core::write_project_part(&sources, &file, &old, &new)
                .map_err(|error| failed(app::fail_from(error)))
        })
        .await
    }
}

#[async_trait]
impl ThemeAdmin for Manager {
    async fn themes(&self) -> Result<servo_agent_sdk::ThemeList> {
        self.on_blocking_pool("the theme listing", |manager| {
            Ok(servo_agent_core::list_themes(&manager.user_sources()))
        })
        .await
    }

    async fn theme(&self, name: &str) -> Result<servo_agent_sdk::palette::Theme> {
        let name = name.to_owned();
        self.on_blocking_pool("the theme read", move |manager| {
            servo_agent_core::load_theme(&manager.user_sources(), &name)
                .map_err(|error| failed(error.into()))
        })
        .await
    }
}

#[async_trait]
impl WorktreeAdmin for Manager {
    async fn remove_worktree(&self, path: &Path, force: bool) -> Result<WorktreeRemoved> {
        let path = path.to_path_buf();
        self.on_blocking_pool("the worktree removal", move |manager| {
            // Read from the worktree being removed, not from the surface's own
            // starting directory: a session a `/resume` switched to may be a
            // different project's, with its own `worktree.root`. One whose project
            // file was edited or deleted no longer says where Servo made it, so the
            // main checkout is asked when the worktree's own settings do not.
            let own = manager.worktrees(&path);
            let worktrees = match own {
                Ok(own) if own.manages(&path) => own,
                own => servo_agent_plugin_worktree::git::Checkout::detect(&path)
                    .and_then(|checkout| checkout.main())
                    .and_then(|main| manager.worktrees(&main).ok())
                    .filter(|main| main.manages(&path))
                    .map_or(own, Ok)
                    .map_err(failed)?,
            };
            let (store, _) = sessions::store().map_err(failed)?;
            let live = manager.live()?;
            worktrees
                .remove(&path, force, |path| holder_of(&store, &live, path))
                .map_err(refusal)
        })
        .await
    }
}

impl Manager {
    /// The worktree settings of `dir`'s project, read without resolving a
    /// provider key: removing a checkout needs no model.
    fn worktrees(&self, dir: &Path) -> std::result::Result<Worktrees, Fail> {
        let sources = app::sources_at(Some(dir), self.policy(), self.given())?;
        let loaded = LoadedConfig::read(&sources).map_err(app::fail_from)?;
        let setup = loaded.prompt_setup();
        let set = plugins::register(
            &setup.plugins,
            &setup.pricing,
            loaded.sources(),
            Load::Listing,
        )
        .map_err(|error| Fail::new(error.problem(), error.hint()))?;
        let enabled = set
            .enabled()
            .any(|manifest| manifest.id == servo_agent_plugin_worktree::ID);
        let servo_home = sources
            .servo_home()
            .map(|home| sessions::absolute_home(&home).unwrap_or(home));
        Worktrees::read(&setup.plugins, enabled, &sources.env, servo_home)
    }

    /// The sessions this manager has open, by the directory each works in.
    fn live(&self) -> Result<Vec<(SessionId, PathBuf)>> {
        Ok(self
            .registry()?
            .iter()
            .filter(|(_, registered)| registered.session.upgrade().is_some())
            .map(|(id, registered)| (id.clone(), PathBuf::from(&registered.workspace)))
            .collect())
    }

    /// A `worktree` setting written through a session that has sent nothing yet
    /// decides where that session goes, so its deferral reads the settings again.
    fn resettle(&self, session: &Arc<dyn SessionHandle>, key: &str) -> Result<()> {
        if key != "worktree" && !key.starts_with("worktree.") {
            return Ok(());
        }
        // It stays recorded while the settings are read: a first send that does not
        // wait for them goes where the ones it has say.
        let Some(source) = self.with_deferred(session, |deferred| deferred.source.clone())? else {
            return Ok(());
        };
        let worktrees = self.worktrees(&source).map_err(failed)?;
        self.with_deferred(session, |deferred| deferred.worktrees = worktrees)?;
        Ok(())
    }

    /// Read or change the deferral recorded for `session`, when it still has one.
    fn with_deferred<T>(
        &self,
        session: &Arc<dyn SessionHandle>,
        with: impl FnOnce(&mut Deferred) -> T,
    ) -> Result<Option<T>> {
        Ok(self
            .registry()?
            .get_mut(&session.id())
            .filter(|registered| registered.holds(session))
            .and_then(|registered| registered.deferred.as_mut())
            .map(with))
    }

    /// The deferral recorded for `session`, taken so only one send can act on it.
    fn take_deferred(&self, session: &Arc<dyn SessionHandle>) -> Result<Option<Deferred>> {
        Ok(self
            .registry()?
            .get_mut(&session.id())
            .filter(|registered| registered.holds(session))
            .and_then(|registered| registered.deferred.take()))
    }

    /// Put back a deferral a send took and could not act on.
    fn restore_deferred(&self, session: &Arc<dyn SessionHandle>, deferred: Deferred) -> Result<()> {
        if let Some(registered) = self
            .registry()?
            .get_mut(&session.id())
            .filter(|registered| registered.holds(session))
        {
            registered.deferred = Some(deferred);
        }
        Ok(())
    }
}

/// The session working in `path` or below it, with the process that holds it:
/// one this manager has open, or a stored one whose lock a process holds. A run that
/// is not saved works in its directory like any other, so its sessions count too.
pub(crate) fn holder_of(
    store: &SessionStore,
    live: &[(SessionId, PathBuf)],
    path: &Path,
) -> std::result::Result<Option<(SessionId, u32)>, Fail> {
    // A session that has not sent a prompt is in no listing yet, so the ones
    // this process has open are asked first.
    if let Some((id, _)) = live.iter().find(|(_, cwd)| cwd.starts_with(path)) {
        return Ok(Some((id.clone(), std::process::id())));
    }
    let listed = store.list(None).map_err(sessions::fail)?;
    for meta in listed.entries.iter().chain(&listed.unsaved) {
        if !Path::new(&meta.cwd).starts_with(path) {
            continue;
        }
        match store.holder(&meta.id) {
            Ok(Some(pid)) => return Ok(Some((meta.id.clone(), pid))),
            // One that was removed since it was listed holds nothing.
            Ok(None) | Err(StoreError::NotFound(_)) => {}
            Err(error) => return Err(sessions::fail(error)),
        }
    }
    Ok(None)
}

/// How a surface presents a workspace whose terminal settings are `tui`.
pub(crate) fn presentation_of(tui: &TuiConfig) -> Presentation {
    Presentation::default()
        .with_commands(tui.bash_verbosity)
        .with_transcript(tui.transcript_verbosity)
        .with_submit_while_running(tui.submit_while_running)
        .with_editing_mode(tui.editing_mode)
        .with_diff_tint(tui.diff_tint)
        .with_notifications(tui.notifications)
        .with_thinking(tui.thinking_verbosity)
        .with_max_width(tui.max_width)
        .with_tips(tui.tips)
        .with_motion(tui.motion)
        .with_tab_status(tui.tab_status)
        .with_spelling(tui.spelling)
        .with_prompt_lights(tui.prompt_lights)
        .with_max_completions(tui.max_completions)
        .with_key_names(tui.key_names)
        .with_logo(tui.logo)
        .with_rows(tui.components.clone())
}

/// The session that takes the place of one moving into the worktree at `path`:
/// opened the same way, on the model it asks now.
fn replacement(
    deferred: &Deferred,
    path: &Path,
    model: String,
    effort: Option<&str>,
) -> CreateOpts {
    let mut open = deferred.open.clone();
    // The level the session was opened with is insisted on only while it is the
    // one in force: a model switched since may not declare it. Whatever is in
    // force is carried over once the replacement is open.
    if open.effort.as_ref().map(ReasoningEffort::as_str) != effort {
        open.effort = None;
    }
    let mut opts = CreateOpts::none()
        .with_cwd(path)
        .without_worktree()
        .with_open(open);
    if deferred.unsaved {
        opts = opts.unsaved();
    }
    if model.is_empty() {
        opts
    } else {
        opts.with_model(model)
    }
}

/// Refuse a file of a kind the prepared model is declared not to take, a flag it is not
/// known to be able to keep, and a definition this config cannot hold a run to.
fn accepted(
    prepared: &app::Prepared,
    open: &OpenOptions,
    first: &First,
) -> std::result::Result<(), Fail> {
    run::check_declared_parts(
        &prepared.config.reasoning_profile(&prepared.config.model),
        &prepared.config.model.provider,
        &prepared.config.model.id,
        &open.attachments,
    )?;
    facts::check(prepared, open)?;
    let Some(spec) = &first.run_as else {
        return Ok(());
    };
    check_limits_kept(&prepared.plugins, !spec.limits.is_empty())?;
    RunAs::of(spec, prepared).map(drop)
}

/// What [`arranged`] settled: what the session is built from, a deferral the
/// first send settles, and what to say and warn about where it works.
type Arranged = (app::Prepared, Option<Deferred>, Vec<String>, Vec<Warning>);

/// What a new session is built from, given where it was asked to work: the
/// prepared source, with a deferral for `Auto` that the first send settles (or,
/// `at_once`, the worktree made now), or a session `prepare_in` prepared again in
/// the worktree `New` made, with what to say and warn about where it works.
fn arranged(
    prepared: app::Prepared,
    choice: WorktreeChoice,
    base: Option<&str>,
    at_once: bool,
    open: &OpenOptions,
    prepare_in: impl FnOnce(&str) -> std::result::Result<app::Prepared, Fail>,
) -> std::result::Result<Arranged, Fail> {
    let (worktrees, made) = match choice {
        WorktreeChoice::Auto => {
            let worktrees = Worktrees::of(&prepared)?;
            if !at_once {
                let deferred = Some(Deferred {
                    source: prepared.cwd.clone(),
                    worktrees,
                    open: open.clone(),
                    unsaved: false,
                    first: First::default(),
                });
                return Ok((prepared, deferred, Vec::new(), Vec::new()));
            }
            match worktrees.place(&prepared.cwd)? {
                Placement::Kept(note) => {
                    return Ok((prepared, None, note.into_iter().collect(), Vec::new()));
                }
                Placement::Made(made) => (worktrees, made),
            }
        }
        WorktreeChoice::New(name) => {
            let worktrees = Worktrees::of(&prepared)?;
            let made = worktrees.create_from(&prepared.cwd, name.as_deref(), base)?;
            (worktrees, made)
        }
        _ => return Ok((prepared, None, Vec::new(), Vec::new())),
    };
    match made.workspace().and_then(prepare_in) {
        Ok(next) => Ok((next, None, made.lines(), made.warnings)),
        Err(error) => {
            worktrees.discard(&prepared.cwd, &made.created);
            Err(error)
        }
    }
}

/// The mode the owner chose for a session, apart from what its config says.
async fn chosen_mode(session: &Arc<dyn SessionHandle>) -> Option<PermissionMode> {
    let report = session.permissions().await.ok()?;
    (report.mode_source == PermissionModeSource::Session).then_some(report.mode)
}

/// The reasoning override a session carries into its replacement, if it had one.
///
/// A handle reports the effort in force, which is the model's default when
/// nothing overrode it; the replacement is on the same model with no override,
/// so a difference between the two is the override.
fn carried_effort(old: &ReasoningInfo, new: &ReasoningInfo) -> Option<String> {
    old.effort
        .clone()
        .filter(|effort| new.effort.as_ref() != Some(effort))
}

/// A refusal as the plugin API spells it, the hint kept beside the problem so a
/// command that prints it still says what to do.
fn refusal(fail: Fail) -> Error {
    Error::Invalid(fail.message())
}

/// What `work` came to on the blocking pool, once it has.
pub(crate) async fn finished<T>(what: &str, work: JoinHandle<Result<T>>) -> Result<T> {
    work.await
        .map_err(|error| Error::Other(format!("{what} did not finish: {error}")))?
}

/// Why a hook did not let an operation continue, if it did not.
fn hook_refusal(outcome: HookOutcome) -> Option<String> {
    match outcome {
        HookOutcome::Continue => None,
        HookOutcome::Block { reason }
        | HookOutcome::Deny { reason }
        | HookOutcome::Stop { reason }
        | HookOutcome::Allow { reason }
        | HookOutcome::Ask { reason } => Some(reason),
        _ => Some("blocked by a hook".to_owned()),
    }
}

/// A failure as the plugin API spells it: the readers of this boundary are
/// frontends of their own, and none of them has a command line to print a hint on.
pub(crate) fn failed(fail: Fail) -> Error {
    Error::Other(fail.message().to_owned())
}

#[cfg(test)]
pub(crate) mod tests;
