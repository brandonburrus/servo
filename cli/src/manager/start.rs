//! The start of a surface: what is settled before its first session, and what it has to ask.
//!
//! Only a manager that is for a surface has a [`Start`]. A host and `servo run` settle
//! their project before they make a manager, and have none.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use servo_agent_core::{LoadedConfig, ProjectConfigPolicy, ProjectWalk, Sources};
use servo_agent_sdk::{
    Error, Result, ResumeTarget, SessionMeta, StartupAnswer, StartupStep, Warning,
};
use tokio::task::AbortHandle;

use super::{Manager, failed, finished, presentation_of, settle_leftovers};
use crate::app;
use crate::args::Fail;
use crate::assemble;
use crate::forks;
use crate::plugins;
use crate::trust;
use crate::unsaved;
use crate::verbs::Load;

/// What a surface was started with.
pub(crate) struct Launch {
    /// The frontend's id, for plugin runtime refusals.
    pub(crate) frontend: String,
    /// The session the command line asked to bring back.
    pub(crate) resume: Option<ResumeTarget>,
}

/// The start of the surface a manager is for.
pub(super) struct Start {
    launch: Launch,
    state: Mutex<State>,
    /// What it loaded, until a session is opened with it or an edit makes it old.
    loaded: Mutex<Option<app::Startup>>,
    /// The one pass over what a killed servo left running, once made, and what it found:
    /// which session is being brought back, and where it is stored.
    leftovers: OnceLock<Option<SessionMeta>>,
    /// The one deletion of the runs that were not to be saved that a surface makes, once
    /// made, and what there is to say about it.
    swept: OnceLock<Vec<String>>,
}

/// How far a start is.
enum State {
    /// Nobody has asked for it.
    Waiting,
    /// It runs.
    Settling(AbortHandle),
    /// The person is asked about the surface's own project.
    Asking(trust::Question),
    /// What they answered takes effect.
    Answering,
    /// It is over, and sessions can be opened.
    Ready,
    /// The person is asked about the folder of a session that they chose from a list, which
    /// a surface can show before its own start.
    AskingAbout {
        dir: PathBuf,
        question: trust::Question,
        /// Whether the start is over.
        is_started: bool,
    },
    /// It could not be done. Kept for the command line to say: what crosses the plugin API
    /// has lost which part of it was the hint.
    Failed(Fail),
    /// An answer ended it, and this is to be said once the surface is gone.
    Left(String),
}

impl State {
    /// Whether the start is over, when nothing is under way that a session has to wait for.
    fn at_rest(&self) -> Option<bool> {
        match self {
            Self::Waiting => Some(false),
            Self::Ready => Some(true),
            Self::AskingAbout { is_started, .. } => Some(*is_started),
            _ => None,
        }
    }

    fn resting(is_started: bool) -> Self {
        match is_started {
            true => Self::Ready,
            false => Self::Waiting,
        }
    }
}

impl Start {
    pub(super) fn new(launch: Launch) -> Self {
        Self {
            launch,
            state: Mutex::new(State::Waiting),
            loaded: Mutex::default(),
            leftovers: OnceLock::new(),
            swept: OnceLock::new(),
        }
    }

    pub(super) fn frontend(&self) -> &str {
        &self.launch.frontend
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn becomes(&self, state: State) {
        *self.state() = state;
    }

    fn loaded(&self) -> MutexGuard<'_, Option<app::Startup>> {
        self.loaded.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `fail` as a frontend is given it, and kept as it is for the command line.
    fn failed(&self, fail: Fail) -> Error {
        let error = failed(fail.clone());
        self.becomes(State::Failed(fail));
        error
    }

    fn sweep(&self) -> &[String] {
        self.swept.get_or_init(unsaved::sweep_unsaid)
    }

    fn settle_leftovers(&self) -> Option<&SessionMeta> {
        self.leftovers
            .get_or_init(|| settle_leftovers(self.launch.resume.as_ref()?))
            .as_ref()
    }

    /// Where the session to bring back is stored, once that is known.
    fn folder(&self) -> Option<&Path> {
        Some(Path::new(&self.leftovers.get()?.as_ref()?.cwd))
    }
}

/// What a manager that is for no surface says to a surface.
fn no_surface() -> Error {
    Error::Invalid("this process has no surface to start".to_owned())
}

fn under_way() -> Error {
    Error::Invalid("a session cannot be chosen while startup is under way".to_owned())
}

fn nothing_asked() -> Error {
    Error::Invalid("there is no question to answer".to_owned())
}

impl Manager {
    fn start(&self) -> Option<&Start> {
        self.inner.start.as_ref()
    }

    /// The directory the surface reads its settings from, unless that was a
    /// worktree since removed.
    pub(crate) fn surface_dir(&self) -> Option<PathBuf> {
        let folder = self.start()?.folder()?;
        folder.is_dir().then(|| folder.to_path_buf())
    }

    /// Run startup, which is done once.
    pub(super) async fn run_startup(&self) -> Result<StartupStep> {
        let Some(start) = self.start() else {
            return Ok(StartupStep::ready(StartupAnswer::proceed()));
        };
        let work = {
            // Held from the look to the write, so of two calls one starts it.
            let mut state = start.state();
            if state.at_rest() != Some(false) {
                return Err(Error::Invalid(
                    "startup runs once, and was asked for already".to_owned(),
                ));
            }
            let manager = self.clone();
            let work = tokio::task::spawn_blocking(move || {
                let start = manager.start().ok_or_else(no_surface)?;
                manager.settle(start).map_err(|fail| start.failed(fail))
            });
            *state = State::Settling(work.abort_handle());
            work
        };
        finished("the startup", work).await
    }

    fn settle(&self, start: &Start) -> std::result::Result<StartupStep, Fail> {
        // Ahead of everything, as for every start, and here and not before the frontend:
        // one a crash cut short can take stopping processes and waiting for git.
        start.sweep();
        // A resume settles what a killed servo left running before anything that can
        // fail: a config that will not load must not end the command with those
        // processes still writing to the workspace. The resume itself is what commits
        // the verdicts, so this pass only stops what is still running.
        //
        // It also says where the session was stored, and that is where the settings
        // come from: a resume runs in the directory the session was started in, so
        // resuming project A from project B must read A's config and not B's.
        if let Some(meta) = start.settle_leftovers() {
            // Refused before anything is opened or asked: a session cannot run where
            // there is no longer a folder.
            forks::come_back(meta, self.given())?;
            assemble::has_its_folder(&meta.id, &meta.cwd)?;
        }
        let policy = ProjectConfigPolicy::RequireTrust;
        let sources = app::sources_at(start.folder(), policy, self.given())?;
        self.settle_project(&sources.of_a_start())
    }

    /// Decide what the project `sources` name may bring, and load it.
    ///
    /// One that has to be asked about is loaded too, without what it may not bring: what
    /// is wrong with the person's own plugins is said before the question is.
    pub(super) fn settle_project(
        &self,
        sources: &Sources,
    ) -> std::result::Result<StartupStep, Fail> {
        let trust::Inspection { question, loaded } = trust::inspect(sources)?;
        let answer = self.start_from(loaded, None)?;
        let (state, step) = match question {
            Some(question) => {
                let ask = question.question();
                (State::Asking(question), StartupStep::Ask(ask))
            }
            None => (State::Ready, StartupStep::ready(answer)),
        };
        if let Some(start) = self.start() {
            start.becomes(state);
        }
        Ok(step)
    }

    /// Decide what the project of `dir` may bring to a session there. It changes nothing for
    /// the surface, whose own project is settled by [`Manager::settle_project`].
    pub(super) fn settle_elsewhere(&self, dir: &Path) -> Result<StartupStep> {
        let start = self.start().ok_or_else(no_surface)?;
        {
            let mut state = start.state();
            let is_started = state.at_rest().ok_or_else(under_way)?;
            // Nothing that was asked about a session before this one can be answered now.
            *state = State::resting(is_started);
        }
        let Some(question) = self.projects().settle(dir).map_err(failed)? else {
            return Ok(StartupStep::ready(StartupAnswer::proceed()));
        };
        let ask = question.question();
        let mut state = start.state();
        let is_started = state.at_rest().ok_or_else(under_way)?;
        *state = State::AskingAbout {
            dir: dir.to_path_buf(),
            question,
            is_started,
        };
        Ok(StartupStep::Ask(ask))
    }

    /// Take the answer to the question that is open. With none open there is nothing that
    /// `accept` could be about, so it is refused and never read as leave to go on.
    pub(super) fn answered(&self, accept: bool) -> Result<StartupAnswer> {
        let start = self.start().ok_or_else(no_surface)?;
        let mut state = start.state();
        match std::mem::replace(&mut *state, State::Answering) {
            State::Asking(question) => {
                drop(state);
                self.answered_here(start, question, accept)
                    .map_err(|fail| start.failed(fail))
            }
            State::AskingAbout {
                dir,
                question,
                is_started,
            } => {
                // It ends with the list still up, so why it failed is said there.
                *state = State::resting(is_started);
                drop(state);
                self.answered_elsewhere(&dir, question, accept)
                    .map_err(failed)
            }
            other => {
                *state = other;
                Err(nothing_asked())
            }
        }
    }

    fn answered_here(
        &self,
        start: &Start,
        question: trust::Question,
        accept: bool,
    ) -> std::result::Result<StartupAnswer, Fail> {
        match question.answer(accept)? {
            trust::Decision::Quit(farewell) => {
                start.becomes(State::Left(farewell));
                Ok(StartupAnswer::stop())
            }
            trust::Decision::Continue { loaded, warning } => {
                let answer = self.start_from(*loaded, warning)?;
                start.becomes(State::Ready);
                Ok(answer)
            }
        }
    }

    fn answered_elsewhere(
        &self,
        dir: &Path,
        question: trust::Question,
        accept: bool,
    ) -> std::result::Result<StartupAnswer, Fail> {
        let trust::Decision::Continue { loaded, warning } = question.answer(accept)? else {
            return Ok(StartupAnswer::stop());
        };
        self.projects().treat(dir, loaded.sources().project_config);
        Ok(StartupAnswer::proceed().with_warnings(warning.into_iter().collect()))
    }

    /// Open sessions under `config` from here on, the first of them with it, and say what
    /// that changes for the surface.
    pub(super) fn start_from(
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
        if let Some(start) = self.start() {
            *start.loaded() = Some(app::Startup { config, plugins });
        }
        Ok(answer)
    }

    /// Delete the runs that are over and were not to be saved, and give back what there is
    /// to say about it, which waits until the terminal is the person's again. A caller
    /// that finds the deletion under way waits for it.
    pub(crate) fn sweep_once(&self) -> &[String] {
        self.start().map_or(&[], Start::sweep)
    }

    /// Stop what a killed servo left running in the session this surface brings back, and
    /// say where that session is stored.
    ///
    /// There is one pass, and a caller that finds it under way waits for it. Another pass
    /// could not stand in for that: the one under way holds the session's lock, so a second
    /// is turned away at once.
    pub(crate) fn settle_leftovers_once(&self) -> Option<&SessionMeta> {
        self.start()?.settle_leftovers()
    }

    /// Whether startup was asked for and is still running.
    ///
    /// It says itself when it is over, before whoever waits for it hears of it, so a
    /// frontend that has been given an answer is never taken for one that left without.
    pub(crate) fn is_settling(&self) -> bool {
        self.start().is_some_and(
            |start| matches!(&*start.state(), State::Settling(work) if !work.is_finished()),
        )
    }

    /// What to say to a person who has left the surface, in the terminal it gave back.
    pub(crate) fn farewell(&self) -> Option<String> {
        match &*self.start()?.state() {
            State::Left(farewell) => Some(farewell.clone()),
            _ => None,
        }
    }

    /// What startup failed on, when that is the failure `error` is.
    pub(crate) fn unsettled_by(&self, error: &Error) -> Option<Fail> {
        match &*self.start()?.state() {
            State::Failed(fail) if failed(fail.clone()) == *error => Some(fail.clone()),
            _ => None,
        }
    }

    /// What startup loaded, once: whatever asks after reads the files.
    pub(crate) fn take_startup(&self) -> Option<app::Startup> {
        let startup = self.start()?.loaded().take();
        if let Some(startup) = &startup {
            self.saw(trust::walk_of(&startup.config));
        }
        startup
    }

    /// Whether startup settled on a model, until a session is opened or the config changes.
    pub(crate) fn started_with_model(&self) -> bool {
        self.start().is_some_and(|start| {
            start.loaded().as_ref().is_some_and(|startup| {
                let setup = startup.config.prompt_setup();
                setup.runtime.default_model().is_some()
            })
        })
    }

    /// Where startup found the files of the project, until a session is opened or the
    /// config changes.
    pub(super) fn startup_seen(&self) -> Option<ProjectWalk> {
        let loaded = self.start()?.loaded();
        loaded
            .as_ref()
            .map(|startup| trust::walk_of(&startup.config))
    }
}
