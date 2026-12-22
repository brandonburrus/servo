//! The sessions a frontend opens, assembled from the store on demand.
//!
//! This is the composition root the plugin API describes: a frontend asks for a
//! session and gets a handle, without assembling a config, a prompt, a command
//! table and a log of its own. What it does not get is a say in the order those
//! are settled in — that is [`crate::assemble`], which the headless `run` uses
//! too, so the two surfaces cannot drift.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, Weak};

use async_trait::async_trait;
use servo_agent_core::{
    Closer, DiscardEvents, NewSession, OpenSession, ProjectConfigPolicy, SessionStore, Started,
};
use servo_agent_sdk::SessionId;
use servo_agent_sdk::{
    CreateOpts, EndReason, Error, ForkOpts, Forked, HookOutcome, HookPayload, HookPoint,
    ListFilter, Listing, Opened, Placed, PluginRuntimeView, Presentation, PromptAdornment, Reaped,
    ReasoningInfo, Result, ResumeOpts, ResumeTarget, SessionHandle, SessionManager, SlashCommand,
    StartupAnswer, StartupQuestion, StatusContribution, WorktreeChoice, WorktreeRemoved,
};

use crate::app;
use crate::args::{Fail, Resume};
use crate::assemble::{self, Built, Installed, Opening, Request};
use crate::config;
use crate::logging::LoggingCell;
use crate::plugins;
use crate::sessions;
use crate::telemetry::TelemetryCell;
use crate::trust;
use crate::worktree::{Placement, Worktrees};

use crate::version::VERSION as SERVO_VERSION;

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
/// shares this rather than building one per surface.
pub(crate) struct Sessions {
    /// What closing each session this manager opened and has not closed takes.
    ///
    /// A `SessionHandle` cannot be ended from the outside — that is the point of
    /// the handle being read-and-send-only — so the closer that came back with
    /// it is kept here, keyed by the id its handle reports.
    open: Mutex<BTreeMap<SessionId, Registered>>,
    /// What config names as switchable, read once because `models` cannot await.
    catalogue: Mutex<Vec<String>>,
    /// The process's one OTLP handle, shared by every session and child.
    telemetry: TelemetryCell,
    /// The process's one local diagnostic log, shared by every session and child.
    logging: LoggingCell,
    /// How session loads treat an untrusted project's gated config.
    policy: Mutex<ProjectConfigPolicy>,
    /// The startup question the surface still has to ask, and where session
    /// settings are read from when its answer changes them.
    startup: Mutex<Option<trust::Question>>,
    /// Where the surface's session settings come from.
    cwd: Option<PathBuf>,
    /// The frontend id this surface started, for plugin runtime refusals.
    frontend: Option<String>,
    /// The warnings about the process, rather than about any one session, that
    /// have been reported: what the plugins, the config, and the prompt budget have
    /// to say is the same for the next session, and is said once.
    ///
    /// Kept as what was said and not as a flag, because a session opened later can
    /// have something new to say: a resume into another project loads that
    /// project's skills and config, and a warning no session has reported yet is
    /// news whichever session it comes with.
    announced: Mutex<BTreeSet<String>>,
}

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
}

/// A session created with `WorktreeChoice::Auto`, whose place `worktree.auto`
/// decides when its first prompt is about to be sent.
#[derive(Clone, Debug)]
struct Deferred {
    /// The directory the session works in, which a worktree would branch from.
    source: PathBuf,
    /// The worktree settings the session was built with.
    worktrees: Worktrees,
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
/// Ordered by the log's own activity before the limit is applied, which is the
/// order `resume(Latest)` chooses in: a limit of one names the newest session
/// listed, not the one the cache happens to sort first. Every session is listed,
/// children included, so that newest may be a child; `resume(Latest)` takes the
/// newest a person started and a child is resumed by its id (while the session
/// that started it is still stored), which is why the listing is where a child is
/// found. A session that could not be read is named in the warnings rather than
/// dropped, because the frontends show those and the manager writes to no terminal
/// of its own.
fn listing(store: &SessionStore, listed: servo_agent_core::Listed, limit: usize) -> Listing {
    let mut entries = store.ordered_by_activity(listed.entries);
    entries.truncate(limit);
    let warnings = listed
        .skipped
        .iter()
        .map(sessions::skipped_message)
        .collect();
    Listing { entries, warnings }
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
    warnings: Vec<String>,
    /// Where the session may move before its first prompt, for `Auto`.
    deferred: Option<Deferred>,
}

impl Sessions {
    /// The manager, with the model catalogue read from this directory's config.
    ///
    /// A config that will not load leaves the catalogue empty rather than failing
    /// here: the failure belongs to whoever asks for a session, and reporting it
    /// as "no models" from a listing nobody asked to run would hide the reason.
    /// The manager for a test surface that has already chosen how to treat untrusted config.
    #[cfg(test)]
    pub(crate) fn with_policy(policy: ProjectConfigPolicy) -> Self {
        Self::with_startup(None, policy, None, None)
    }

    /// The manager for a surface that must ask `question` before opening.
    pub(crate) fn with_startup(
        cwd: Option<PathBuf>,
        policy: ProjectConfigPolicy,
        question: Option<trust::Question>,
        frontend: Option<String>,
    ) -> Self {
        let catalogue = app::prepare_with_policy(None, None, cwd.as_deref(), policy)
            .map(|prepared| vec![prepared.config.model_selector()])
            .unwrap_or_default();
        Self {
            open: Mutex::new(BTreeMap::new()),
            catalogue: Mutex::new(catalogue),
            telemetry: TelemetryCell::new(),
            logging: LoggingCell::new(),
            policy: Mutex::new(policy),
            startup: Mutex::new(question),
            cwd,
            frontend,
            announced: Mutex::new(BTreeSet::new()),
        }
    }

    fn policy(&self) -> ProjectConfigPolicy {
        *self
            .policy
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Build the session `open` and `settled` describe, then drive it in a task.
    async fn build(
        &self,
        settled: Settled,
        prepared: app::Prepared,
        open: Arc<OpenSession>,
        workspace: String,
        resuming: bool,
    ) -> Result<Opened> {
        let Settled {
            store,
            left_behind,
            rewrite,
            unsettled,
            descendants,
            warnings,
            deferred,
        } = settled;
        let plugin_warnings = prepared.plugins.warnings().to_vec();
        let built = assemble::build(Request {
            store,
            open,
            prepared,
            workspace: workspace.clone(),
            resuming,
            left_behind,
            rewrite,
            unsettled,
            descendants,
            // A surface renders what it subscribes to; the log is written either
            // way, so nothing is forwarded anywhere else.
            params: serde_json::Map::new(),
            effort: None,
            forward: Arc::new(DiscardEvents),
            // Only the terminal surface is built over this manager, and it
            // draws the question.
            asks: true,
            owner_questions: true,
            approve: None,
            telemetry: self.telemetry.clone(),
            logging: self.logging.clone(),
            policy: self.policy(),
        })
        .await
        .map_err(failed)?;
        self.drive(built, warnings, plugin_warnings, workspace, deferred)
    }

    /// The process-wide warnings that have not been reported yet, each once.
    fn unannounced(&self, warnings: Vec<String>) -> Vec<String> {
        let said = self
            .announced
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let mut fresh: Vec<String> = Vec::new();
        for warning in warnings {
            if !said.contains(&warning) && !fresh.contains(&warning) {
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
        mut warnings: Vec<String>,
        mut process_wide: Vec<String>,
        workspace: String,
        deferred: Option<Deferred>,
    ) -> Result<Opened> {
        let Built {
            session,
            fanout,
            children,
            hosted,
            installed,
            warnings: reported,
            shadowed,
            // The surface outlives the fetch, so the task is left to finish alone.
            refresh: _,
        } = built;
        process_wide.extend(reported);
        process_wide.extend(shadowed);
        let fresh = self.unannounced(process_wide);
        warnings.extend(fresh.iter().cloned());
        let Started { session, closer } =
            servo_agent_core::start(session, hosted, children, fanout);
        self.registry()?.insert(
            session.id(),
            Registered {
                session: Arc::downgrade(&session),
                closer,
                workspace,
                installed,
                deferred,
            },
        );
        // Only a session that opened has said them: an open that failed leaves them
        // for the next.
        self.announced
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .extend(fresh);
        Ok(Opened { session, warnings })
    }

    /// The sessions this manager is driving, or the reason it stopped.
    fn registry(&self) -> Result<MutexGuard<'_, BTreeMap<SessionId, Registered>>> {
        self.open
            .lock()
            .map_err(|_| Error::Other("the session registry was poisoned".to_owned()))
    }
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

/// Settle the commands a killed servo left running, for a resume that may never
/// get as far as opening the session it names.
///
/// [`Sessions::resume`] runs the same pass, and it is there the verdicts are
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
pub(crate) fn settle_leftovers(target: &ResumeTarget) -> Option<String> {
    let cwd = std::env::current_dir().ok()?;
    let here = workspace(&cwd).ok()?;
    let request = match target {
        ResumeTarget::Latest => Resume::Latest,
        ResumeTarget::Id(id) => Resume::Id(id.clone()),
    };
    // The opening settles what is in the directory's `run/` and hands the lock
    // back; it is dropped here, and the resume that follows takes it again. The
    // index it reads the workspace from is the one the store keeps beside the log,
    // so this is a read of the meta and not a second pass over the history.
    let opening = assemble::opening(Some(&request), Some(&here)).ok()?;
    let opened = opening.locked?.into_session().ok()?;
    Some(opened.meta().cwd)
}

fn workspace(path: &Path) -> Result<String> {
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

impl Sessions {
    fn toggle_plugin(
        &self,
        session: Option<&Arc<dyn SessionHandle>>,
        name: &str,
        enabled: bool,
    ) -> Result<servo_agent_sdk::PluginToggle> {
        self.toggle(session, name, enabled).map_err(failed)
    }

    /// [`Sessions::toggle_plugin`], keeping the hint apart for a caller that
    /// reports it on its own.
    fn toggle(
        &self,
        session: Option<&Arc<dyn SessionHandle>>,
        name: &str,
        enabled: bool,
    ) -> std::result::Result<servo_agent_sdk::PluginToggle, Fail> {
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
            .or_else(|| self.cwd.clone());
        let policy = self.policy();
        let frontend = self.frontend.clone();
        let sources = app::sources_at(cwd.as_deref(), policy)?;
        let setup = servo_agent_core::load_prompt_config(&sources).map_err(app::fail_from)?;
        let set = plugins::load_unvalidated(&setup, &sources).map_err(app::fail_plugin)?;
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
        let runtime = PluginRuntimeView {
            active_frontend: frontend,
            provider_api,
            executor,
            context_policy: Some(context_policy),
        };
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

    /// The sources a config command reads and writes: the user file this process
    /// resolved, whatever workspace the surface is in.
    fn config_sources(&self) -> std::result::Result<servo_agent_core::Sources, Fail> {
        Ok(servo_agent_core::Sources::from_process()?)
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
        let sources = self.config_sources().map_err(failed)?;
        write(&sources, &|id, enabled| self.toggle(session, id, enabled)).map_err(failed)
    }
}

#[async_trait]
impl SessionManager for Sessions {
    async fn create(&self, opts: CreateOpts) -> Result<Opened> {
        // A frontend's session is the top of its tree: nothing spawned above it
        // to inherit a model from, and no stored log to resume.
        let CreateOpts {
            cwd: asked,
            model,
            worktree,
        } = opts;
        // A new worktree branches from the directory asked for, or else from the
        // one this surface started in.
        let asked = match &worktree {
            WorktreeChoice::New(_) => asked.or_else(|| self.cwd.clone()),
            _ => asked,
        };
        let here = named(asked.as_deref())?;
        let Opening {
            store,
            cwd,
            left_behind,
            rewrite,
            unsettled,
            ..
        } = assemble::opening(None, here.as_deref())?;
        let policy = self.policy();
        let prepared = assemble::prepare_with_policy(model.as_deref(), here.as_deref(), policy)
            .map_err(failed)?;
        // git runs on the blocking pool, off the thread driving the sessions.
        let (prepared, deferred) = tokio::task::spawn_blocking(move || {
            arranged(prepared, worktree, |path| {
                assemble::prepare_with_policy(model.as_deref(), Some(path), policy)
            })
        })
        .await
        .map_err(|error| {
            Error::Other(format!(
                "the session's worktree could not be settled: {error}"
            ))
        })?
        .map_err(refusal)?;
        let workspace = assemble::workspace(None, &prepared, &cwd);
        let open = store
            .create(NewSession {
                cwd: workspace.clone(),
                model: prepared.config.model.id.clone(),
                provider: prepared.config.model.provider.clone(),
                api: prepared.config.endpoint.api.clone(),
                servo_version: SERVO_VERSION.to_owned(),
            })
            .map_err(|error| failed(sessions::fail(error)))?;
        let settled = Settled {
            store,
            left_behind,
            rewrite,
            unsettled,
            descendants: Vec::new(),
            warnings: Vec::new(),
            deferred,
        };
        self.build(settled, prepared, Arc::new(open), workspace, false)
            .await
    }

    async fn resume(&self, opts: ResumeOpts) -> Result<Opened> {
        let ResumeOpts { target, cwd, model } = opts;
        let request = match target {
            ResumeTarget::Latest => Resume::Latest,
            ResumeTarget::Id(id) => Resume::Id(id),
        };
        let here = workspace(&cwd)?;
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
        } = assemble::opening_without_blocking(Some(request), Some(here)).await?;
        let Some(locked) = locked else {
            return Err(Error::Invalid(NO_SESSION.to_owned()));
        };
        // The index is read and the log repaired on the same lock, which is where
        // an unreadable log or an unidentified directory fails the resume.
        let (stored, torn) = assemble::scan(locked)?;
        let mut warnings = skipped;
        // A command the reconciliation could not settle may still be writing to
        // the workspace, so the frontend is told before it draws anything.
        warnings.extend(recovery);
        // A torn record is dropped rather than guessed at, but the frontend is
        // told: a conversation that quietly lost its last command is worse. The
        // message is kept bare, because every frontend adds its own `warning:`.
        warnings.extend(torn);
        // The stored provider is what the session resumes on, and a provider that
        // has since been removed or lost its key would fail here: the override is
        // read into the spec so the replacement is chosen before setup.
        let spec = assemble::spec(model.as_deref(), Some(&stored));
        let stored_cwd = stored.meta().cwd;
        let prepared =
            assemble::prepare_with_policy(spec.as_deref(), Some(&stored_cwd), self.policy())
                .map_err(failed)?;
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
        };
        self.build(settled, prepared, Arc::new(stored), workspace, true)
            .await
    }

    async fn list(&self, filter: ListFilter) -> Result<Listing> {
        let (store, _) = sessions::store().map_err(failed)?;
        let cwd = named(filter.cwd.as_deref())?;
        let listed = store
            .list(cwd.as_deref())
            .map_err(|error| failed(sessions::fail(error)))?;
        Ok(listing(&store, listed, filter.limit.unwrap_or(LIST_LIMIT)))
    }

    async fn fork(&self, opts: ForkOpts) -> Result<Forked> {
        let (store, _) = sessions::store().map_err(failed)?;
        // A fork copies files, which may be large, so it runs where a blocking
        // copy cannot stall the surface that asked for it.
        tokio::task::spawn_blocking(move || {
            let source = store.resolve(&opts.source)?;
            store.fork(&source, opts.turn)
        })
        .await
        .map_err(|error| Error::Other(format!("the fork did not finish: {error}")))?
        .map_err(|error| failed(sessions::fail(error)))
    }

    fn presentation(&self, cwd: &Path) -> Presentation {
        Presentation {
            commands: app::commands_at_policy(Some(cwd), self.policy()),
            transcript: app::transcript_at_policy(Some(cwd), self.policy()),
            submit_while_running: app::submit_at_policy(Some(cwd), self.policy()),
        }
    }

    fn models(&self) -> Vec<String> {
        self.catalogue
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    fn plugins(&self) -> Result<Vec<servo_agent_sdk::PluginListing>> {
        let set = app::load_plugins_to_list(self.cwd.as_deref(), self.policy()).map_err(failed)?;
        Ok(servo_agent_core::admin::listing(&set, plugins::REQUIRED))
    }

    fn set_plugin_enabled(
        &self,
        name: &str,
        enabled: bool,
    ) -> Result<servo_agent_sdk::PluginToggle> {
        self.toggle_plugin(None, name, enabled)
    }

    fn set_plugin_enabled_for_session(
        &self,
        session: &Arc<dyn SessionHandle>,
        name: &str,
        enabled: bool,
    ) -> Result<servo_agent_sdk::PluginToggle> {
        self.toggle_plugin(Some(session), name, enabled)
    }

    fn edit_plugin_setting(
        &self,
        edit: &servo_agent_sdk::SettingEdit,
    ) -> Result<servo_agent_sdk::SettingEditReport> {
        let sources = app::sources_at(self.cwd.as_deref(), self.policy()).map_err(failed)?;
        servo_agent_core::edit_plugin_setting(&sources, edit)
            .map_err(|error| failed(app::fail_from(error)))
    }

    fn themes(&self) -> Result<servo_agent_sdk::ThemeList> {
        let sources = self.config_sources().map_err(failed)?;
        Ok(servo_agent_core::list_themes(&sources))
    }

    fn theme(&self, name: &str) -> Result<servo_agent_sdk::palette::Theme> {
        let sources = self.config_sources().map_err(failed)?;
        servo_agent_core::load_theme(&sources, name).map_err(|error| failed(error.into()))
    }

    fn config_list(&self) -> Result<Vec<servo_agent_sdk::ConfigEntry>> {
        let sources = self.config_sources().map_err(failed)?;
        config::entries(&sources).map_err(failed)
    }

    fn config_get(&self, key: &str) -> Result<Option<serde_json::Value>> {
        let sources = self.config_sources().map_err(failed)?;
        config::get(&sources, key).map_err(failed)
    }

    fn config_set(&self, key: &str, value: &str) -> Result<servo_agent_sdk::ConfigChange> {
        self.write_config(None, |sources, toggle| {
            config::set(sources, key, value, toggle)
        })
    }

    fn config_unset(&self, key: &str) -> Result<servo_agent_sdk::ConfigChange> {
        self.write_config(None, |sources, toggle| config::unset(sources, key, toggle))
    }

    fn config_set_for_session(
        &self,
        session: &Arc<dyn SessionHandle>,
        key: &str,
        value: &str,
    ) -> Result<servo_agent_sdk::ConfigChange> {
        self.write_config(Some(session), |sources, toggle| {
            config::set(sources, key, value, toggle)
        })
    }

    fn config_unset_for_session(
        &self,
        session: &Arc<dyn SessionHandle>,
        key: &str,
    ) -> Result<servo_agent_sdk::ConfigChange> {
        self.write_config(Some(session), |sources, toggle| {
            config::unset(sources, key, toggle)
        })
    }

    fn slash_commands(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<dyn SlashCommand>>> {
        let installed = self
            .registry()
            .ok()?
            .get(&session.id())
            .filter(|registered| registered.holds(session))
            .map(|registered| Arc::clone(&registered.installed))?;
        let installed = installed
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        Some(installed.slash_commands.clone())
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

    fn startup_question(&self) -> Option<StartupQuestion> {
        self.startup
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .as_ref()
            .map(trust::Question::question)
    }

    async fn answer_startup(&self, accept: bool) -> Result<StartupAnswer> {
        let Some(question) = self
            .startup
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take()
        else {
            return Ok(StartupAnswer::proceed());
        };
        let decision = question.answer(accept).map_err(failed)?;
        let (policy, warning) = match decision {
            trust::TuiDecision::Quit => return Ok(StartupAnswer::stop()),
            trust::TuiDecision::Continue { policy, warning } => (policy, warning),
        };
        let plugins = app::load_plugins_at_policy(self.cwd.as_deref(), policy).map_err(failed)?;
        if let Ok(prepared) = app::prepare_with_policy(None, None, self.cwd.as_deref(), policy) {
            *self
                .catalogue
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()) =
                vec![prepared.config.model_selector()];
        }
        *self
            .policy
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = policy;
        Ok(StartupAnswer {
            proceed: true,
            warnings: warning.into_iter().collect(),
            commands: Some(plugins::commands(&plugins)),
            prompt_adornments: Some(plugins::adornments(&plugins)),
            statuses: Some(plugins::statuses(&plugins)),
            command_level: Some(app::commands_at_policy(self.cwd.as_deref(), policy)),
            transcript: Some(app::transcript_at_policy(self.cwd.as_deref(), policy)),
            submit_while_running: Some(app::submit_at_policy(self.cwd.as_deref(), policy)),
        })
    }

    async fn close(&self, session: Arc<dyn SessionHandle>, reason: EndReason) -> Result<()> {
        let id = session.id();
        // Removed only for the instance this handle names. The lock is released
        // before the close is awaited: teardown reads the store, and holding the
        // registry across it would stop every other session being opened.
        let mine = {
            let mut open = self.registry()?;
            match open.get(&id) {
                Some(registered) if registered.holds(&session) => open.remove(&id),
                _ => None,
            }
        };
        match mine {
            Some(registered) => registered.closer.close(reason).await,
            None => Err(Error::Invalid(format!(
                "session {id} is not one this manager opened"
            ))),
        }
    }

    async fn before_first_send(&self, session: &Arc<dyn SessionHandle>) -> Result<Placed> {
        let Some(deferred) = self.take_deferred(session)? else {
            return Ok(Placed::Kept { note: None });
        };
        let mut payload = HookPayload::new(HookPoint::WorktreeCreate);
        payload.source = Some("auto".to_owned());
        payload.cwd = Some(deferred.source.display().to_string());
        payload.root = deferred
            .worktrees
            .resolved_root()
            .map(|root| root.display().to_string());
        if let Some(reason) = hook_refusal(session.fire_hook(payload).await) {
            self.restore_deferred(session, deferred)?;
            return Err(Error::Invalid(format!(
                "Automatic worktree placement was blocked: {reason}"
            )));
        }
        let placing = deferred.clone();
        let placement =
            tokio::task::spawn_blocking(move || placing.worktrees.place(&placing.source))
                .await
                .map_err(|error| {
                    Error::Other(format!(
                        "the session's worktree could not be settled: {error}"
                    ))
                })?;
        let made = match placement {
            Ok(Placement::Kept(note)) => return Ok(Placed::Kept { note }),
            Ok(Placement::Made(made)) => made,
            Err(fail) => {
                // git failing decided nothing about where the session belongs,
                // so the next send asks again.
                self.restore_deferred(session, deferred)?;
                return Err(refusal(fail));
            }
        };
        let mut opts = CreateOpts::none()
            .with_cwd(&made.created.path)
            .without_worktree();
        let model = session.model();
        if !model.is_empty() {
            opts = opts.with_model(model);
        }
        let mut opened = match self.create(opts).await {
            Ok(opened) => opened,
            Err(error) => {
                // The worktree exists but no session was built in it: discard it
                // so a retry does not find it still there and draw a second one
                // beside it, and let the next send try placement again fresh.
                let source = deferred.source.clone();
                let created = made.created.clone();
                let worktrees = deferred.worktrees.clone();
                let _ =
                    tokio::task::spawn_blocking(move || worktrees.discard(&source, &created)).await;
                self.restore_deferred(session, deferred)?;
                return Err(error);
            }
        };
        if let Some(effort) = carried_effort(&session.reasoning(), &opened.session.reasoning())
            && let Err(error) = opened.session.set_reasoning(Some(&effort)).await
        {
            opened.warnings.push(format!(
                "the reasoning effort `{effort}` was not carried into the worktree: {error}"
            ));
        }
        Ok(Placed::Moved {
            opened,
            note: made.lines().join("\n"),
        })
    }

    async fn holder(&self, id: &SessionId) -> Result<Option<u32>> {
        let (store, _) = sessions::store().map_err(failed)?;
        store
            .holder(id)
            .map_err(|error| failed(sessions::fail(error)))
    }

    async fn remove_worktree(&self, path: &Path) -> Result<WorktreeRemoved> {
        // Read from the worktree being removed, not from the surface's own
        // starting directory: a session a `/resume` switched to may be a
        // different project's, with its own `worktree.root`, and the worktree
        // itself already carries that project's trust and config by
        // inheritance (ADR-0028).
        let worktrees = self.worktrees(path).map_err(failed)?;
        let (store, _) = sessions::store().map_err(failed)?;
        let live = self.live()?;
        let path = path.to_path_buf();
        // git runs on the blocking pool, off the thread driving the sessions.
        tokio::task::spawn_blocking(move || {
            worktrees.remove(&path, |path| holder_of(&store, &live, path))
        })
        .await
        .map_err(|error| Error::Other(format!("the worktree removal did not finish: {error}")))?
        .map_err(refusal)
    }
}

impl Sessions {
    /// The worktree settings of `dir`'s project, read without resolving a
    /// provider key: removing a checkout needs no model.
    fn worktrees(&self, dir: &Path) -> std::result::Result<Worktrees, Fail> {
        let sources = app::sources_at(Some(dir), self.policy())?;
        let setup = servo_agent_core::load_prompt_config(&sources).map_err(app::fail_from)?;
        let set = plugins::load_unvalidated(&setup, &sources)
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
/// one this manager has open, or a stored one whose lock a process holds.
fn holder_of(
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
    for meta in &listed.entries {
        if !Path::new(&meta.cwd).starts_with(path) {
            continue;
        }
        if let Some(pid) = store.holder(&meta.id).map_err(sessions::fail)? {
            return Ok(Some((meta.id.clone(), pid)));
        }
    }
    Ok(None)
}

/// What a new session is built from, given where it was asked to work: the
/// prepared source, with a deferral for `Auto` that the first send settles, or a
/// session `prepare_in` prepared again in the worktree `New` made.
fn arranged(
    prepared: app::Prepared,
    choice: WorktreeChoice,
    prepare_in: impl FnOnce(&str) -> std::result::Result<app::Prepared, Fail>,
) -> std::result::Result<(app::Prepared, Option<Deferred>), Fail> {
    match choice {
        WorktreeChoice::Off => Ok((prepared, None)),
        WorktreeChoice::Auto => {
            let deferred = Deferred {
                source: prepared.cwd.clone(),
                worktrees: Worktrees::of(&prepared)?,
            };
            Ok((prepared, Some(deferred)))
        }
        WorktreeChoice::New(name) => {
            let worktrees = Worktrees::of(&prepared)?;
            let made = worktrees.create(&prepared.cwd, name.as_deref())?;
            match prepare_in(made.workspace()?) {
                Ok(next) => Ok((next, None)),
                Err(error) => {
                    worktrees.discard(&prepared.cwd, &made.created);
                    Err(error)
                }
            }
        }
    }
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
fn failed(fail: Fail) -> Error {
    Error::Other(fail.message().to_owned())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn tempdir() -> PathBuf {
        let path = std::env::temp_dir().join(format!(
            "servo-manager-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        std::fs::create_dir_all(&path).expect("a temporary directory");
        path
    }

    /// A handle that names a session, and nothing else: the identity a close is
    /// decided on is the allocation, so the rest of the trait is not reached.
    struct Named(SessionId);

    use servo_agent_sdk::{ChildSpec, EventStream, ModelInfo, Spawned, TurnOutcome};
    use servo_agent_sdk::{SessionSnapshot, TurnId};

    #[async_trait]
    impl SessionHandle for Named {
        fn id(&self) -> SessionId {
            self.0.clone()
        }

        fn depth(&self) -> u8 {
            0
        }

        async fn spawn(&self, _spec: ChildSpec) -> Result<Spawned> {
            Err(Error::Invalid(
                "a named session starts no children".to_owned(),
            ))
        }

        async fn ask(&self, _task: &str) -> Result<String> {
            Err(Error::Invalid("a named session answers nothing".to_owned()))
        }

        async fn send(&self, _input: &str) -> Result<TurnId> {
            Err(Error::Invalid("a named session takes no turns".to_owned()))
        }

        async fn subscribe(&self, _since: Option<u64>) -> Result<EventStream> {
            Err(Error::Invalid("a named session has no events".to_owned()))
        }

        async fn snapshot(&self) -> Result<SessionSnapshot> {
            Err(Error::Invalid("a named session has no log".to_owned()))
        }

        async fn interrupt(&self) -> Result<()> {
            Err(Error::Invalid("a named session runs nothing".to_owned()))
        }

        async fn wait_idle(&self) -> Result<TurnOutcome> {
            Err(Error::Invalid("a named session ends no turn".to_owned()))
        }

        async fn set_model(&self, _spec: &str) -> Result<ModelInfo> {
            Err(Error::Invalid("a named session has no model".to_owned()))
        }
    }

    /// A resume reuses the id of the session it continues, so the handle a
    /// caller kept from the session that ended reports the same name as the one
    /// that replaced it. Closing by name would end a session nobody opened.
    #[test]
    fn a_handle_from_an_ended_session_does_not_close_its_replacement() {
        let id = SessionId::from("01JR0000000000000000000TEST".to_owned());
        let before: Arc<dyn SessionHandle> = Arc::new(Named(id.clone()));
        let after: Arc<dyn SessionHandle> = Arc::new(Named(id));
        let opened = Arc::downgrade(&after);
        assert!(
            holds(&opened, &after),
            "the handle the entry was opened for is the one it closes"
        );
        assert!(
            !holds(&opened, &before),
            "a handle from the session that ended names the one that replaced it only by id"
        );
    }

    /// The store records the directory it was handed, so a listing filtered by a
    /// relative path would match nothing it ever wrote.
    #[test]
    fn a_relative_directory_is_recorded_absolute() {
        let recorded = workspace(Path::new(".")).expect("a usable directory");
        assert!(
            Path::new(&recorded).is_absolute(),
            "the recorded directory is absolute: {recorded}"
        );
        assert_eq!(
            Path::new(&recorded)
                .canonicalize()
                .expect("a usable directory"),
            std::env::current_dir()
                .expect("a working directory")
                .canonicalize()
                .expect("a usable directory"),
            "it names the directory it was asked about"
        );
    }

    /// One session that cannot be read is one diagnostic the frontend can show,
    /// not a session that quietly left the history while the listing succeeded.
    #[test]
    fn a_listing_names_the_session_it_could_not_read() {
        let store = SessionStore::new(tempdir());
        let id = SessionId::from("01JR000000000000000000SKIP".to_owned());
        let listed = servo_agent_core::Listed {
            entries: Vec::new(),
            skipped: vec![servo_agent_core::Skipped {
                id: id.clone(),
                error: servo_agent_core::StoreError::NotInitialized(id.clone()),
            }],
        };
        let listing = listing(&store, listed, LIST_LIMIT);
        assert!(
            listing.entries.is_empty(),
            "a skipped session is not an entry"
        );
        assert_eq!(listing.warnings.len(), 1, "one line per skipped session");
        assert!(
            listing.warnings[0].contains(id.as_str()),
            "the diagnostic names it: {}",
            listing.warnings[0]
        );
    }

    fn meta(id: &str, updated_at: &str) -> servo_agent_sdk::SessionMeta {
        servo_agent_sdk::SessionMeta {
            id: SessionId::from(id.to_owned()),
            cwd: "/work".to_owned(),
            title: None,
            created_at: "2026-12-09T10:00:00.000Z".to_owned(),
            updated_at: updated_at.to_owned(),
            model: "gpt-5".to_owned(),
            provider: "openai".to_owned(),
            api: "chat_completions".to_owned(),
            parent_id: None,
            depth: 0,
            forked_from: None,
            status: servo_agent_sdk::SessionStatus::Idle,
            servo_version: "0.1.0".to_owned(),
        }
    }

    /// A directory that is not a store, for the calls that only need somewhere
    /// for `last_activity` to fail to read.
    fn empty_store() -> SessionStore {
        SessionStore::new(tempfile::tempdir().expect("temp dir").keep())
    }

    /// The order a resume with no id sorts in, and the limit applied after it: a
    /// limit of one names the newest session listed.
    #[test]
    fn a_listing_is_newest_first_and_stops_at_the_limit() {
        let store = empty_store();
        let listed = servo_agent_core::Listed {
            entries: vec![
                meta("01JR0000000000000000000MILD", "2026-12-09T11:00:00.000Z"),
                meta("01JR000000000000000000NEWEST", "2026-12-09T13:00:00.000Z"),
                meta("01JR0000000000000000000OLD", "2026-12-09T10:00:00.000Z"),
            ],
            skipped: Vec::new(),
        };

        let limited = listing(&store, listed, 2);
        let named: Vec<&str> = limited
            .entries
            .iter()
            .map(|meta| meta.id.as_str())
            .collect();
        assert_eq!(
            named,
            vec![
                "01JR000000000000000000NEWEST",
                "01JR0000000000000000000MILD"
            ],
            "the limit keeps the newest, not the first the cache happened to sort"
        );

        let everything = listing(
            &store,
            servo_agent_core::Listed {
                entries: vec![
                    meta("01JR0000000000000000000OLD", "2026-12-09T10:00:00.000Z"),
                    meta("01JR000000000000000000NEWEST", "2026-12-09T13:00:00.000Z"),
                ],
                skipped: Vec::new(),
            },
            LIST_LIMIT,
        );
        assert_eq!(
            everything.entries.len(),
            2,
            "a limit above the number stored keeps them all"
        );
    }

    /// A resume of the latest passes over a child, so a listing is the only place
    /// one is found without its id: it has to show it, and show it newest first
    /// like any other session, even under a limit of one.
    #[test]
    fn a_listing_shows_a_child_that_a_resume_of_the_latest_passes_over() {
        let store = empty_store();
        let mut child = meta("01JR0000000000000000000CHILD", "2026-12-09T13:00:00.000Z");
        child.parent_id = Some(SessionId::from("01JR000000000000000000PARENT".to_owned()));
        child.depth = 1;
        let listed = servo_agent_core::Listed {
            entries: vec![
                meta("01JR000000000000000000PARENT", "2026-12-09T11:00:00.000Z"),
                child,
            ],
            skipped: Vec::new(),
        };

        let limited = listing(&store, listed, 1);
        let named: Vec<&str> = limited
            .entries
            .iter()
            .map(|meta| meta.id.as_str())
            .collect();
        assert_eq!(named, vec!["01JR0000000000000000000CHILD"]);
    }

    /// `canonicalize` succeeds for a regular file, and a session recorded under
    /// one is a session no turn can ever run in.
    #[test]
    fn a_file_is_not_a_directory_this_process_can_use() {
        let file = tempdir().join("a-file");
        std::fs::write(&file, "not a directory").expect("a file");

        let error = named(Some(&file)).expect_err("a file is not a workspace");
        assert!(
            matches!(&error, Error::Invalid(message) if message.contains("is not a directory this process can use")),
            "{error:?}"
        );
    }

    /// A frontend that panicked while it held the registry leaves the lock
    /// poisoned; the manager says so rather than handing a broken lock out.
    #[test]
    fn a_registry_a_panic_left_behind_is_reported_rather_than_used() {
        let sessions = Sessions {
            open: Mutex::new(BTreeMap::new()),
            catalogue: Mutex::new(Vec::new()),
            telemetry: crate::telemetry::TelemetryCell::new(),
            logging: crate::logging::LoggingCell::new(),
            policy: Mutex::new(ProjectConfigPolicy::RequireTrust),
            startup: Mutex::new(None),
            cwd: None,
            frontend: None,
            announced: Mutex::new(BTreeSet::new()),
        };
        let panicked = std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    let _held = sessions.open.lock().expect("the registry");
                    panic!("a frontend panicked with the registry held");
                })
                .join()
        });
        assert!(panicked.is_err(), "the thread panicked as scripted");

        let error = sessions.registry().err().expect("the registry is poisoned");
        assert!(
            matches!(&error, Error::Other(message) if message.contains("poisoned")),
            "{error:?}"
        );
    }

    /// The session a manager builds is the one its registry holds, and a handle
    /// it did open ends rather than being refused by name.
    #[tokio::test]
    async fn a_session_the_manager_builds_is_closed_by_the_handle_it_opened() {
        use crate::assemble::tests::{new_session, prepared};

        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path().join("store"));
        let open = Arc::new(store.create(new_session("/work")).expect("a session"));
        let id = open.meta().id.clone();
        let sessions = Sessions {
            open: Mutex::new(BTreeMap::new()),
            catalogue: Mutex::new(Vec::new()),
            telemetry: crate::telemetry::TelemetryCell::new(),
            logging: crate::logging::LoggingCell::new(),
            policy: Mutex::new(ProjectConfigPolicy::RequireTrust),
            startup: Mutex::new(None),
            cwd: None,
            frontend: None,
            announced: Mutex::new(BTreeSet::new()),
        };
        let settled = Settled {
            store,
            left_behind: Vec::new(),
            rewrite: true,
            unsettled: false,
            descendants: Vec::new(),
            warnings: vec!["a plugin had something to say".to_owned()],
            deferred: None,
        };

        let opened = sessions
            .build(
                settled,
                prepared(dir.path()),
                open,
                dir.path().to_string_lossy().into_owned(),
                false,
            )
            .await
            .expect("a session");

        assert_eq!(opened.session.id(), id);
        assert!(
            opened
                .warnings
                .iter()
                .any(|warning| warning.contains("a plugin had something to say")),
            "what was already owed is still reported: {:?}",
            opened.warnings
        );

        sessions
            .close(opened.session.clone(), EndReason::Completed)
            .await
            .expect("the session this manager opened");

        let stranger: Arc<dyn SessionHandle> = Arc::new(Named(id.clone()));
        let error = sessions
            .close(stranger, EndReason::Completed)
            .await
            .expect_err("a session this manager did not open");
        assert!(
            matches!(&error, Error::Invalid(message) if message.contains("is not one this manager opened")),
            "{error:?}"
        );
    }

    /// What the config and the plugins have to say is about the process, so a warning
    /// is said once and the next session does not repeat it, but one the earlier
    /// sessions did not have is news: a resume into another project loads other
    /// skills and config. What a session settled is its own, and every session says it.
    #[tokio::test]
    async fn a_process_wide_warning_is_said_once_and_a_new_one_when_it_appears() {
        use crate::assemble::tests::{LEVELS, new_session, prepared_with};

        let dir = tempfile::tempdir().expect("temp dir");
        let store = SessionStore::new(dir.path().join("store"));
        let ignored = LEVELS.replace(
            r#""api_key_env": "PATH","#,
            r#""api_key_env": "PATH", "extra_body": {"reasoning_effort": "high"},"#,
        );
        // The same config again, and then one that is over the prompt's budget too.
        let over_budget = ignored.replace(
            r#""model": {"#,
            r#""budgets": {"system_prompt_warn_limit": 1}, "model": {"#,
        );
        let sessions = Sessions::with_policy(ProjectConfigPolicy::RequireTrust);
        let mut opened = Vec::new();
        for (config, owed) in [
            (&ignored, "left one behind"),
            (&ignored, "left another behind"),
            (&over_budget, "left a third behind"),
        ] {
            let open = Arc::new(store.create(new_session("/work")).expect("a session"));
            let settled = Settled {
                store: store.clone(),
                left_behind: Vec::new(),
                rewrite: true,
                unsettled: false,
                descendants: Vec::new(),
                warnings: vec![owed.to_owned()],
                deferred: None,
            };
            opened.push(
                sessions
                    .build(
                        settled,
                        prepared_with(dir.path(), config),
                        open,
                        dir.path().to_string_lossy().into_owned(),
                        false,
                    )
                    .await
                    .expect("a session"),
            );
        }

        let ignored = |warning: &String| warning.contains("reasoning_effort is ignored");
        let budget = |warning: &String| warning.contains("over budgets.system_prompt_warn_limit");
        assert!(
            opened[0].warnings.iter().any(ignored),
            "the first session says what the config says: {:?}",
            opened[0].warnings
        );
        assert!(
            !opened[1].warnings.iter().any(ignored),
            "the second does not say it again: {:?}",
            opened[1].warnings
        );
        assert!(
            opened[2].warnings.iter().any(budget),
            "a warning no session has reported is reported: {:?}",
            opened[2].warnings
        );
        assert!(
            !opened[2].warnings.iter().any(ignored),
            "and the one that was said is still not repeated: {:?}",
            opened[2].warnings
        );
        for (session, owed) in opened.iter().zip([
            "left one behind",
            "left another behind",
            "left a third behind",
        ]) {
            assert!(
                session.warnings.iter().any(|warning| warning == owed),
                "what a session settled is its own to say: {:?}",
                session.warnings
            );
        }
    }

    /// A listing is the store's answer for one directory, not a manager inventing
    /// a session of its own.
    #[tokio::test]
    async fn a_listing_is_the_sessions_stored_for_the_directory_asked_about() {
        // No assertion on `models()` here: the catalogue is read from whatever
        // config this directory has, and a machine without one legitimately has
        // none, so a count would assert the developer's setup rather than the
        // listing this test is about.
        let sessions = Sessions::with_policy(ProjectConfigPolicy::RequireTrust);
        let listed = sessions
            .list(ListFilter {
                cwd: Some(tempdir()),
                limit: None,
            })
            .await
            .expect("a directory no session was ever started in");
        assert!(listed.entries.is_empty(), "{:?}", listed.entries);
    }

    /// A fork goes through the same store a listing reads, and its refusal is
    /// the store's, carried with the hint a person acts on.
    #[tokio::test]
    async fn a_fork_of_a_session_that_is_not_stored_is_refused() {
        let sessions = Sessions::with_policy(ProjectConfigPolicy::RequireTrust);
        let error = sessions
            .fork(ForkOpts::new("01NOSUCHSESSIONFORKZZZZZZZ").at(1))
            .await
            .expect_err("nothing is stored under that id");
        assert!(
            matches!(&error, Error::Other(message)
                if message.contains("no session 01NOSUCHSESSIONFORKZZZZZZZ")
                    && message.contains("servo session ls")),
            "{error:?}"
        );
    }

    /// A resume that names no session it can find has no workspace to hand a
    /// surface, and saying nothing is the whole of its answer: the resume that
    /// follows reports the failure itself, with more to say about it.
    #[test]
    fn a_resume_that_names_no_session_has_no_workspace_to_settle() {
        let settled = settle_leftovers(&ResumeTarget::Id("nosuchsess".to_owned()));
        assert_eq!(settled, None, "nothing was stored under that name");
    }

    /// Folding an unreadable path into `None` would silently drop the filter and
    /// list every workspace instead of the one asked for.
    #[test]
    fn a_directory_that_is_not_there_is_refused_rather_than_dropped() {
        let missing = tempdir().join("gone");
        assert!(
            matches!(named(Some(&missing)), Err(Error::Invalid(_))),
            "a directory that is not there cannot be listed"
        );
        assert!(named(None).expect("no directory filters nothing").is_none());
    }

    /// An id that is not a plain name is refused rather than joined onto the
    /// store's root, and the refusal reaches the caller as an error.
    #[tokio::test]
    async fn the_holder_of_an_id_that_names_no_session_is_an_error() {
        let error = manager()
            .holder(&SessionId::from("../escape".to_owned()))
            .await
            .expect_err("not a session id");
        assert!(!error.to_string().is_empty());
    }

    /// A stored session working in `cwd`, open in this process until the
    /// returned guards are dropped.
    fn stored_in(
        store: &SessionStore,
        cwd: &str,
    ) -> (
        SessionId,
        Arc<OpenSession>,
        Arc<dyn servo_agent_core::EventSink>,
    ) {
        let open = Arc::new(
            store
                .create(crate::assemble::tests::new_session(cwd))
                .expect("a session"),
        );
        let events = open.sink(Arc::new(DiscardEvents));
        // The first committed event writes the index a listing reads.
        events
            .write(servo_agent_sdk::Event::committed(
                1,
                "2026-12-18T10:00:00.000Z",
                servo_agent_sdk::EventPayload::UserMessage {
                    msg_id: servo_agent_sdk::MsgId::from("msg_1"),
                    content: vec![servo_agent_sdk::ContentPart::Text {
                        text: "hello".to_owned(),
                    }],
                    steered: false,
                },
            ))
            .expect("publish the index");
        (open.meta().id.clone(), open, events)
    }

    /// A session another process could be running is found by its lock, and
    /// named with the process that holds it.
    #[test]
    fn a_stored_session_open_in_the_worktree_holds_it() {
        let temp = tempfile::tempdir().expect("temp");
        let store = SessionStore::new(temp.path().join("store"));
        let (id, _open, _events) = stored_in(&store, "/trees/proj/fix/src");

        assert_eq!(
            holder_of(&store, &[], Path::new("/trees/proj/fix")).expect("probed"),
            Some((id, std::process::id()))
        );
    }

    /// A session that has closed holds nothing, and a sibling whose name only
    /// starts the same is another directory.
    #[test]
    fn a_closed_session_or_one_in_a_sibling_holds_nothing() {
        let temp = tempfile::tempdir().expect("temp");
        let store = SessionStore::new(temp.path().join("store"));
        let (_, open, events) = stored_in(&store, "/trees/proj/fix");
        drop((open, events));
        let (_sibling, _open, _events) = stored_in(&store, "/trees/proj/fix2");

        assert_eq!(
            holder_of(&store, &[], Path::new("/trees/proj/fix")).expect("probed"),
            None
        );
    }

    /// A session this manager opened that has not sent a prompt is in no
    /// listing yet, and it still holds the worktree it works in.
    #[test]
    fn a_session_this_manager_has_open_holds_it_before_it_is_stored() {
        let temp = tempfile::tempdir().expect("temp");
        let store = SessionStore::new(temp.path().join("store"));
        let id = SessionId::from("01JLIVE".to_owned());

        assert_eq!(
            holder_of(
                &store,
                &[(id.clone(), PathBuf::from("/trees/proj/fix"))],
                Path::new("/trees/proj/fix"),
            )
            .expect("probed"),
            Some((id, std::process::id()))
        );
    }

    /// A test session's preparation, working in `cwd`, with its config and home
    /// under `config`.
    fn prepared_in(config: &Path, cwd: &Path) -> app::Prepared {
        let mut prepared = crate::assemble::tests::prepared(config);
        prepared.cwd = cwd.to_path_buf();
        prepared
    }

    /// `Auto` builds where it was asked and remembers that place for the first
    /// send; `Off` remembers nothing; neither prepares the session again.
    #[test]
    fn auto_is_deferred_to_the_first_send_and_off_is_not() {
        let temp = tempfile::tempdir().expect("temp");
        let dir = temp.path().canonicalize().expect("canonical");
        let (prepared, deferred) = arranged(prepared_in(&dir, &dir), WorktreeChoice::Auto, |_| {
            panic!("nothing is prepared again")
        })
        .expect("arranged");
        assert_eq!(prepared.cwd, dir);
        assert_eq!(deferred.expect("deferred").source, dir);

        let (prepared, deferred) = arranged(prepared_in(&dir, &dir), WorktreeChoice::Off, |_| {
            panic!("nothing is prepared again")
        })
        .expect("arranged");
        assert_eq!(prepared.cwd, dir);
        assert!(deferred.is_none());
    }

    /// `New` makes the worktree now and the session is prepared in it, with
    /// nothing left to decide on its first send.
    #[test]
    fn new_makes_the_worktree_now_and_prepares_the_session_there() {
        let temp = tempfile::tempdir().expect("temp");
        let dir = temp.path().canonicalize().expect("canonical");
        let repo = dir.join("proj");
        crate::worktree::testing::repository(&repo, false);
        let config = dir.join("config");
        std::fs::create_dir_all(&config).expect("config dir");

        let (prepared, deferred) = arranged(
            prepared_in(&config, &repo),
            WorktreeChoice::New(Some("fix".to_owned())),
            |path| Ok(prepared_in(&config, Path::new(path))),
        )
        .expect("arranged");
        assert_eq!(prepared.cwd, config.join("home/worktrees/proj/fix"));
        assert!(deferred.is_none());
    }

    /// A worktree that cannot be made is the create's failure, with git's reason.
    #[test]
    fn new_outside_a_checkout_is_refused() {
        let temp = tempfile::tempdir().expect("temp");
        let dir = temp.path().canonicalize().expect("canonical");
        let fail = arranged(prepared_in(&dir, &dir), WorktreeChoice::New(None), |_| {
            panic!("nothing is prepared again")
        })
        .expect_err("not a checkout");
        assert!(
            fail.to_string().contains("is not in a git checkout"),
            "{fail}"
        );
    }

    /// A worktree `arranged` makes for `New` is discarded, not left orphaned,
    /// when preparing the session there fails afterward.
    #[test]
    fn new_discards_the_worktree_when_preparing_the_session_there_fails() {
        let temp = tempfile::tempdir().expect("temp");
        let dir = temp.path().canonicalize().expect("canonical");
        let repo = dir.join("proj");
        crate::worktree::testing::repository(&repo, false);
        let config = dir.join("config");
        std::fs::create_dir_all(&config).expect("config dir");

        let fail = arranged(
            prepared_in(&config, &repo),
            WorktreeChoice::New(Some("fix".to_owned())),
            |_| Err(Fail::new("rejected config", "fix it")),
        )
        .expect_err("prepare_in failed");
        assert!(fail.to_string().contains("rejected config"), "{fail}");
        let made = dir.join("config/home/worktrees/proj/fix");
        assert!(
            !made.exists(),
            "the worktree was discarded, not left behind"
        );
        assert!(
            crate::worktree::testing::git_in(&repo, &["branch", "--list", "servo/fix"]).is_empty(),
            "its branch went with it"
        );
    }

    fn reasoning(effort: Option<&str>) -> ReasoningInfo {
        ReasoningInfo {
            effort: effort.map(str::to_owned),
            supported: vec!["low".to_owned(), "high".to_owned()],
        }
    }

    /// An effort the person chose before the first prompt goes with the session
    /// into its worktree.
    #[test]
    fn a_reasoning_override_is_carried_into_the_replacement() {
        assert_eq!(
            carried_effort(&reasoning(Some("high")), &reasoning(Some("low"))).as_deref(),
            Some("high")
        );
        assert_eq!(
            carried_effort(&reasoning(Some("high")), &reasoning(None)).as_deref(),
            Some("high"),
            "a model with no default still takes the chosen effort"
        );
    }

    /// The model's own default is already the replacement's, and a session
    /// with no effort at all has nothing to carry.
    #[test]
    fn the_models_default_is_not_carried_as_an_override() {
        assert_eq!(
            carried_effort(&reasoning(Some("low")), &reasoning(Some("low"))),
            None
        );
        assert_eq!(carried_effort(&reasoning(None), &reasoning(None)), None);
    }

    /// A manager with nothing open, on no directory of its own.
    fn manager() -> Sessions {
        Sessions {
            open: Mutex::new(BTreeMap::new()),
            catalogue: Mutex::new(Vec::new()),
            telemetry: crate::telemetry::TelemetryCell::new(),
            logging: crate::logging::LoggingCell::new(),
            policy: Mutex::new(ProjectConfigPolicy::RequireTrust),
            startup: Mutex::new(None),
            cwd: None,
            frontend: None,
            announced: Mutex::new(BTreeSet::new()),
        }
    }

    /// A session `sessions` opened in `dir`, with its first prompt deferred as
    /// given; the store lives under `dir` too.
    async fn open_in(sessions: &Sessions, dir: &Path, deferred: Option<Deferred>) -> Opened {
        use crate::assemble::tests::prepared;
        open_with(sessions, dir, deferred, prepared(dir)).await
    }

    /// A session `sessions` opened in `dir` from a prepared composition.
    async fn open_with(
        sessions: &Sessions,
        dir: &Path,
        deferred: Option<Deferred>,
        prepared: crate::app::Prepared,
    ) -> Opened {
        use crate::assemble::tests::new_session;

        let workspace = dir.to_string_lossy().into_owned();
        let store = SessionStore::new(dir.join("store"));
        let open = Arc::new(store.create(new_session(&workspace)).expect("a session"));
        let settled = Settled {
            store,
            left_behind: Vec::new(),
            rewrite: true,
            unsettled: false,
            descendants: Vec::new(),
            warnings: Vec::new(),
            deferred,
        };
        sessions
            .build(settled, prepared, open, workspace, false)
            .await
            .expect("a session")
    }

    /// The record `Sessions::create` keeps for a session created with
    /// `WorktreeChoice::Auto` in `source`, with worktrees under `root`.
    fn deferred(source: &Path, root: &Path, auto: bool) -> Deferred {
        let entry = serde_json::json!({ "auto": auto, "root": root.to_string_lossy() });
        let settings = servo_agent_core::PluginSettings::from([(
            "worktree".to_owned(),
            entry.as_object().cloned().expect("an object"),
        )]);
        Deferred {
            source: source.to_path_buf(),
            // Servo's home sits beside the root, so a root a test blocks with a
            // file leaves the trust store readable.
            worktrees: Worktrees::read(
                &settings,
                true,
                &BTreeMap::new(),
                root.parent().map(|parent| parent.join("home")),
            )
            .expect("settings"),
        }
    }

    fn kept(placed: Result<servo_agent_sdk::Placed>) -> Option<String> {
        match placed.expect("placed") {
            servo_agent_sdk::Placed::Kept { note } => note,
            servo_agent_sdk::Placed::Moved { note, .. } => panic!("moved: {note}"),
        }
    }

    /// Only the first send can move a session: the answer and its note come
    /// once, and the sends after it go where the session already is.
    #[tokio::test]
    async fn a_deferred_session_is_placed_on_its_first_send_only() {
        let temp = tempfile::tempdir().expect("temp");
        let dir = temp.path().canonicalize().expect("canonical");
        let sessions = manager();
        let opened = open_in(
            &sessions,
            &dir,
            Some(deferred(&dir, &dir.join("trees"), true)),
        )
        .await;

        let note = kept(sessions.before_first_send(&opened.session).await).expect("a note");
        assert!(note.contains("not in a git checkout"), "{note}");
        assert_eq!(
            kept(sessions.before_first_send(&opened.session).await),
            None
        );

        sessions
            .close(opened.session, EndReason::Completed)
            .await
            .expect("closed");
    }

    /// With `worktree.auto` off, a deferred session in a repository stays put
    /// and nothing is said or made.
    #[tokio::test]
    async fn a_deferred_session_with_auto_off_stays_without_a_word() {
        let temp = tempfile::tempdir().expect("temp");
        let dir = temp.path().canonicalize().expect("canonical");
        crate::worktree::testing::repository(&dir.join("proj"), false);
        let sessions = manager();
        let opened = open_in(
            &sessions,
            &dir.join("proj"),
            Some(deferred(&dir.join("proj"), &dir.join("trees"), false)),
        )
        .await;

        assert_eq!(
            kept(sessions.before_first_send(&opened.session).await),
            None
        );
        assert!(!dir.join("trees").exists(), "nothing was made");
        sessions
            .close(opened.session, EndReason::Completed)
            .await
            .expect("closed");
    }

    /// A session built without a deferral (`Off`, `New`, or a resume), and a
    /// handle this manager never opened, stay where they are.
    #[tokio::test]
    async fn a_session_with_nothing_deferred_stays_where_it_is() {
        let temp = tempfile::tempdir().expect("temp");
        let dir = temp.path().canonicalize().expect("canonical");
        let sessions = manager();
        let opened = open_in(&sessions, &dir, None).await;
        assert_eq!(
            kept(sessions.before_first_send(&opened.session).await),
            None
        );
        sessions
            .close(opened.session, EndReason::Completed)
            .await
            .expect("closed");

        // A handle under the same id is not the session that was deferred, and
        // asking about it leaves that session's first send its own answer.
        let deferred_session = open_in(
            &sessions,
            &dir,
            Some(deferred(&dir, &dir.join("trees"), true)),
        )
        .await;
        let stranger: Arc<dyn SessionHandle> = Arc::new(Named(deferred_session.session.id()));
        assert_eq!(kept(sessions.before_first_send(&stranger).await), None);
        assert!(
            kept(sessions.before_first_send(&deferred_session.session).await).is_some(),
            "the deferred session still gets its note"
        );
        sessions
            .close(deferred_session.session, EndReason::Completed)
            .await
            .expect("closed");
    }

    /// A hook that blocks automatic placement stops the first send with its
    /// reason, makes no worktree, and leaves the deferral for the next send.
    #[tokio::test]
    async fn an_auto_placement_blocked_by_a_hook_keeps_its_deferral_and_names_the_reason() {
        let temp = tempfile::tempdir().expect("temp");
        let dir = temp.path().canonicalize().expect("canonical");
        let repo = dir.join("proj");
        crate::worktree::testing::repository(&repo, false);
        let root = dir.join("trees");
        let marker = dir.join("invoked");
        let config = serde_json::json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {
                "openai": {
                    "base_url": "https://api.example.test/v1",
                    "api_key_env": "PATH"
                }
            },
            "hooks": {
                "handlers": [{
                    "event": "worktree_create",
                    "type": "command",
                    "command": "/bin/sh",
                    "args": [
                        "-c",
                        "touch \"$1\"; echo 'no auto tree' >&2; exit 2",
                        "sh",
                        marker.to_string_lossy()
                    ],
                    "matcher": "^auto$",
                    "timeout_s": 5
                }]
            }
        })
        .to_string();
        let sessions = manager();
        let prepared = crate::assemble::tests::prepared_with(&repo, &config);
        let opened = open_with(
            &sessions,
            &repo,
            Some(deferred(&repo, &root, true)),
            prepared,
        )
        .await;

        for attempt in 0..2 {
            let error = sessions
                .before_first_send(&opened.session)
                .await
                .expect_err("the hook blocked placement");
            assert!(marker.exists(), "attempt {attempt}: the handler ran");
            assert!(
                matches!(&error, Error::Invalid(message) if message.contains("no auto tree")),
                "attempt {attempt}: {error:?}"
            );
            assert!(
                !root.exists(),
                "attempt {attempt}: nothing was made while blocked"
            );
        }
        sessions
            .close(opened.session, EndReason::Completed)
            .await
            .expect("closed");
    }

    /// git failing is not a decision about where the session belongs, so the
    /// next send asks again rather than quietly running in the main checkout.
    #[tokio::test]
    async fn a_placement_git_could_not_make_is_tried_again_on_the_next_send() {
        let temp = tempfile::tempdir().expect("temp");
        let dir = temp.path().canonicalize().expect("canonical");
        let repo = dir.join("proj");
        crate::worktree::testing::repository(&repo, false);
        let blocked = dir.join("trees");
        std::fs::write(&blocked, "a file where the root should be").expect("block the root");
        let sessions = manager();
        let opened = open_in(&sessions, &repo, Some(deferred(&repo, &blocked, true))).await;

        for attempt in 0..2 {
            let error = sessions
                .before_first_send(&opened.session)
                .await
                .expect_err("git could not create the worktree");
            assert!(
                matches!(&error, Error::Invalid(message) if message.contains("could not create")),
                "attempt {attempt}: {error:?}"
            );
        }
        sessions
            .close(opened.session, EndReason::Completed)
            .await
            .expect("closed");
    }
}
