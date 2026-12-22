//! Opening and listing sessions on behalf of a frontend.
//!
//! A frontend does not build sessions: it asks a [`SessionManager`] for one and is
//! handed a handle it can drive. Everything a session needs — the config layered
//! for its directory, its commands, its provider, its store directory — is the
//! manager's to assemble, so a second frontend does not have to reimplement the
//! composition root to show a conversation.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::admin::{
    ConfigChange, ConfigEntry, PluginListing, PluginToggle, SettingEdit, SettingEditReport,
    ThemeEntry, ThemeList,
};
use crate::frontend::{
    CommandLevel, PromptAdornment, SlashCommand, SubmitWhileRunning, TranscriptVerbosity,
};
use crate::palette::Theme;
use crate::protocol::{ForkedFrom, SessionId, SessionMeta, TurnReason};
use crate::session::SessionHandle;
use crate::status::StatusContribution;
use crate::{EndReason, Error, Result};
use async_trait::async_trait;

/// A session that was opened, and anything worth saying about how.
#[derive(Clone)]
pub struct Opened {
    /// The handle that drives it.
    pub session: Arc<dyn SessionHandle>,
    /// Problems that did not stop the session from starting.
    ///
    /// A frontend shows these; nothing here is written to the terminal by the
    /// manager itself, because the surface that asked is the one that knows where
    /// a warning can be seen without wrecking its layout.
    pub warnings: Vec<String>,
}

impl fmt::Debug for Opened {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Opened")
            .field("session", &self.session)
            .field("warnings", &self.warnings)
            .finish()
    }
}

/// What a listing found, and anything that had to be left out of it.
#[derive(Clone, Debug, Default)]
pub struct Listing {
    /// The sessions that could be read, newest activity first.
    pub entries: Vec<SessionMeta>,
    /// Problems that did not stop the listing.
    ///
    /// A stored session that cannot be read is one line here, naming it, rather
    /// than a failed listing or a session that silently disappeared from the
    /// frontend's history. Shown the same way as [`Opened::warnings`].
    pub warnings: Vec<String>,
}

/// Whether a new session works in a git worktree of its own.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum WorktreeChoice {
    /// Follow the `worktree.auto` setting: a session in a main checkout may be
    /// moved into a new worktree before its first prompt, through
    /// [`SessionManager::before_first_send`].
    #[default]
    Auto,
    /// Work in the directory itself, whatever the setting says.
    Off,
    /// Create a worktree branched from the directory's HEAD now and work there,
    /// under the given name or a random one.
    New(Option<String>),
}

/// What a caller wants a new session to be.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CreateOpts {
    /// The directory the session works in; `None` is the manager's own.
    pub cwd: Option<PathBuf>,
    /// The model to start on, in the `provider/model` form config uses. `None`
    /// starts on the configured default.
    pub model: Option<String>,
    /// Whether the session gets a worktree of its own.
    pub worktree: WorktreeChoice,
}

impl CreateOpts {
    /// A session wherever the manager starts one, on the configured default model.
    #[must_use]
    pub fn none() -> Self {
        Self::default()
    }

    /// The same options, working in `cwd`.
    #[must_use]
    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    /// The same options, starting on `model` as `provider/model`.
    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    /// The same options, in a new worktree created now, named `name` or at random.
    #[must_use]
    pub fn with_worktree(mut self, name: Option<String>) -> Self {
        self.worktree = WorktreeChoice::New(name);
        self
    }

    /// The same options, working in the directory itself.
    #[must_use]
    pub fn without_worktree(mut self) -> Self {
        self.worktree = WorktreeChoice::Off;
        self
    }
}

/// Where a session belongs before its first prompt is sent.
#[derive(Debug)]
pub enum Placed {
    /// The session stays where it is. The note, when there is one, says why a
    /// worktree was not made, for the frontend to show.
    Kept {
        /// Why the session runs in place, when that is worth saying.
        note: Option<String>,
    },
    /// The session was rebuilt in a new worktree. The frontend switches to the
    /// replacement and sends the prompt there; the session it asked about
    /// committed nothing and is discarded when it is closed.
    Moved {
        /// The replacement session.
        opened: Opened,
        /// Where the replacement works, for the frontend to show.
        note: String,
    },
}

/// What removing a worktree did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorktreeRemoved {
    /// The worktree that was removed.
    pub path: PathBuf,
    /// The branch it had checked out, when it was on one.
    pub branch: Option<String>,
    /// Whether that branch was deleted too.
    pub branch_deleted: bool,
    /// Why the branch was kept, when it was.
    pub kept_because: Option<String>,
}

/// Which stored session to bring back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResumeTarget {
    /// The newest session a person started in the directory asked about. A child
    /// session a plugin started is never chosen; it is resumed by its id, while the
    /// session that started it is still stored.
    Latest,
    /// A session by id, or by a prefix of one long enough to name it alone.
    Id(String),
}

impl ResumeTarget {
    /// The target a `/resume <id>` line names, or `Latest` when it names nothing.
    #[must_use]
    pub fn from_arg(arg: Option<&str>) -> Self {
        match arg.map(str::trim).filter(|arg| !arg.is_empty()) {
            Some(id) => Self::Id(id.to_owned()),
            None => Self::Latest,
        }
    }
}

/// What a frontend asks a resume for.
///
/// The target and the directory are the same pair [`SessionManager::resume`] has
/// always taken; the model is there because a resume opens the provider the
/// session was stored with, and a provider that has since been removed or lost
/// its key fails the resume before a frontend could switch it. Naming the model
/// here is what lets the replacement be the one the session is opened on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResumeOpts {
    /// Which stored session to bring back.
    pub target: ResumeTarget,
    /// The directory the target is resolved in.
    pub cwd: PathBuf,
    /// The model to open it on, instead of the one it was stored with.
    pub model: Option<String>,
}

impl ResumeOpts {
    /// The session `target` names, resolved in `cwd`.
    #[must_use]
    pub fn new(target: ResumeTarget, cwd: impl Into<PathBuf>) -> Self {
        Self {
            target,
            cwd: cwd.into(),
            model: None,
        }
    }

    /// The same resume, opening the session on `model` as `provider/model`.
    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }
}

/// Which stored sessions to list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ListFilter {
    /// Only sessions started in this directory.
    pub cwd: Option<PathBuf>,
    /// How many to return, newest first. `None` is the manager's own limit.
    pub limit: Option<usize>,
}

impl ListFilter {
    /// Every session, up to the manager's limit.
    #[must_use]
    pub fn all() -> Self {
        Self::default()
    }

    /// The sessions started in `cwd`.
    #[must_use]
    pub fn in_dir(cwd: impl Into<PathBuf>) -> Self {
        Self {
            cwd: Some(cwd.into()),
            limit: None,
        }
    }

    /// At most `limit` of them.
    #[must_use]
    pub fn with_limit(mut self, limit: usize) -> Self {
        self.limit = Some(limit);
        self
    }
}

/// How a frontend should present a workspace's session.
///
/// A resumed session runs where it was stored, so its surface reads the
/// presentation settings of that workspace rather than those of the directory the
/// resume was typed in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Presentation {
    /// How much of a command the surface shows by default.
    pub commands: CommandLevel,
    /// How much working the transcript folds into a summary.
    pub transcript: TranscriptVerbosity,
    /// What a line sent while a turn runs does by default.
    pub submit_while_running: SubmitWhileRunning,
}

/// A question the manager needs a frontend to ask before it can open a session.
///
/// The frontend owns how it asks: the manager supplies the words and the
/// choices, and receives the choice back through
/// [`SessionManager::answer_startup`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StartupQuestion {
    /// What is being decided, usually naming the project.
    pub detail: String,
    /// The question the choices answer.
    pub question: String,
    /// The choices, in order; the first is what the surface picks to start with.
    pub choices: Vec<String>,
}

impl StartupQuestion {
    /// A question with its detail and choices.
    #[must_use]
    pub fn new(
        detail: impl Into<String>,
        question: impl Into<String>,
        choices: Vec<String>,
    ) -> Self {
        Self {
            detail: detail.into(),
            question: question.into(),
            choices,
        }
    }
}

/// What the manager says after the startup question is answered.
#[derive(Clone)]
pub struct StartupAnswer {
    /// Whether a session may be opened.
    pub proceed: bool,
    /// Problems that did not stop the session from opening.
    pub warnings: Vec<String>,
    /// The slash commands the surface should run with, when they changed.
    pub commands: Option<Vec<Arc<dyn SlashCommand>>>,
    /// The prompt adornments the surface should draw with, when they changed.
    pub prompt_adornments: Option<Vec<Arc<dyn PromptAdornment>>>,
    /// The live statuses the surface should poll, when they changed.
    pub statuses: Option<Vec<Arc<dyn StatusContribution>>>,
    /// The command level the surface should show, when it changed.
    pub command_level: Option<CommandLevel>,
    /// The transcript verbosity the surface should show, when it changed.
    pub transcript: Option<TranscriptVerbosity>,
    /// What a line sent while a turn runs should do, when it changed.
    pub submit_while_running: Option<SubmitWhileRunning>,
}

impl fmt::Debug for StartupAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StartupAnswer")
            .field("proceed", &self.proceed)
            .field("warnings", &self.warnings)
            .field("commands", &self.commands.as_ref().map(Vec::len))
            .field(
                "prompt_adornments",
                &self.prompt_adornments.as_ref().map(Vec::len),
            )
            .field("statuses", &self.statuses.as_ref().map(Vec::len))
            .field("command_level", &self.command_level)
            .field("transcript", &self.transcript)
            .field("submit_while_running", &self.submit_while_running)
            .finish()
    }
}

impl StartupAnswer {
    /// Proceed with no changes.
    #[must_use]
    pub fn proceed() -> Self {
        Self {
            proceed: true,
            warnings: Vec::new(),
            commands: None,
            prompt_adornments: None,
            statuses: None,
            command_level: None,
            transcript: None,
            submit_while_running: None,
        }
    }

    /// Stop without opening a session.
    #[must_use]
    pub fn stop() -> Self {
        Self {
            proceed: false,
            warnings: Vec::new(),
            commands: None,
            prompt_adornments: None,
            statuses: None,
            command_level: None,
            transcript: None,
            submit_while_running: None,
        }
    }
}

/// Which session to fork, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForkOpts {
    /// The session to copy: an id, or a prefix long enough to name it alone.
    pub source: String,
    /// The turn the fork ends on, counted from 1. `None` is the latest turn that
    /// finished.
    pub turn: Option<u32>,
}

impl ForkOpts {
    /// A fork of `source` at its latest finished turn.
    #[must_use]
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            turn: None,
        }
    }

    /// The same fork, ending on `turn` instead.
    #[must_use]
    pub fn at(mut self, turn: u32) -> Self {
        self.turn = Some(turn);
        self
    }
}

/// A session copied from another one at a finished turn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Forked {
    /// The new session, which resumes like any other.
    pub id: SessionId,
    /// The session and turn it was copied from.
    pub from: ForkedFrom,
    /// How the turn it ends on finished.
    pub reason: TurnReason,
}

/// What a frontend opens sessions through.
///
/// One per process, shared by every frontend the frontend asks for: two sessions
/// open at once are two sessions, not two harnesses.
#[async_trait]
pub trait SessionManager: Send + Sync + 'static {
    /// Start a new session and return the handle that drives it.
    async fn create(&self, opts: CreateOpts) -> Result<Opened>;

    /// Bring back a stored session, in the options' `cwd` unless the target names
    /// one.
    ///
    /// `Latest` is the newest session a person started in `cwd`, never a child
    /// session a plugin started. An `Id` prefix that names more than one session
    /// is refused rather than resolved to the first of them: a frontend that was
    /// given an ambiguous argument is told so.
    ///
    /// A session another process holds is refused with
    /// [`Error::Locked`](crate::Error::Locked) naming the process: only one process
    /// may write a session's log, and the owner is told which one that is.
    ///
    /// [`ResumeOpts::model`] is applied before the stored provider is set up, so a
    /// session whose provider was removed or lost its key opens on the model the
    /// frontend named instead of failing.
    async fn resume(&self, opts: ResumeOpts) -> Result<Opened>;

    /// The stored sessions that match, newest first.
    ///
    /// A session whose log cannot be read is named in [`Listing::warnings`] and
    /// left out of the entries, because one unreadable session is not a reason to
    /// withhold the others or to fail the listing.
    async fn list(&self, filter: ListFilter) -> Result<Listing>;

    /// The model names a session can be switched to, as `provider/model`.
    fn models(&self) -> Vec<String>;

    /// Copy a stored session up to a finished turn into a new one.
    ///
    /// The new session is stored, not opened: a frontend that wants to show it
    /// resumes it by the id it gets back. The source is read without its lock and
    /// never written, so a session that is running, this process's included, can
    /// be forked. A source another session started, a turn its log does not hold,
    /// and a turn that has not finished are refused.
    ///
    /// The default refuses, for a manager that has no store to fork in.
    async fn fork(&self, opts: ForkOpts) -> Result<Forked> {
        let _ = opts;
        Err(Error::Invalid(
            "this manager cannot fork sessions".to_owned(),
        ))
    }

    /// The presentation settings of the workspace at `cwd`.
    ///
    /// A frontend calls this when it switches to a session in another workspace so
    /// the destination's config, not the previous session's, decides how much the
    /// surface shows. The default is a fresh surface's settings.
    fn presentation(&self, cwd: &Path) -> Presentation {
        let _ = cwd;
        Presentation::default()
    }

    /// The slash commands of the plugins an open session loaded.
    ///
    /// A frontend that switches sessions routes to these, because the plugin
    /// settings the destination was built with need not be the previous one's.
    /// `None` leaves the frontend's commands as they are, which is what a
    /// manager that cannot say does.
    fn slash_commands(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<dyn SlashCommand>>> {
        let _ = session;
        None
    }

    /// The prompt adornments of the plugins an open session loaded.
    ///
    /// A frontend that switches sessions draws these, because the plugin
    /// settings the destination was built with need not be the previous one's.
    /// `None` leaves the frontend's adornments as they are.
    fn prompt_adornments(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<dyn PromptAdornment>>> {
        let _ = session;
        None
    }

    /// The live statuses of the plugins an open session loaded.
    ///
    /// A frontend that switches sessions polls these, because the destination's
    /// plugins need not be the previous one's. `None` leaves them as they are.
    fn statuses(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Option<Vec<Arc<dyn StatusContribution>>> {
        let _ = session;
        None
    }

    /// The question the frontend must ask before opening a session, if any.
    fn startup_question(&self) -> Option<StartupQuestion> {
        None
    }

    /// Record the answer to [`SessionManager::startup_question`] and reload
    /// whatever the decision changes.
    async fn answer_startup(&self, _accept: bool) -> Result<StartupAnswer> {
        Ok(StartupAnswer::proceed())
    }

    /// Every plugin this build links, with its state and contributions.
    ///
    /// A frontend lists plugins through its manager rather than loading config
    /// itself, so the CLI, the terminal surface, and any other surface read the
    /// same rows and ask the same questions before a change is written.
    fn plugins(&self) -> Result<Vec<PluginListing>> {
        Err(Error::Invalid(
            "this manager cannot list plugins".to_owned(),
        ))
    }

    /// Enable or disable one installed plugin for the user config and report the
    /// rebuilt contributions.
    ///
    /// A refusal for the active frontend, a required plugin, or a provider,
    /// executor, or context policy the running session uses leaves the file
    /// untouched.
    fn set_plugin_enabled(&self, name: &str, enabled: bool) -> Result<PluginToggle> {
        let _ = (name, enabled);
        Err(Error::Invalid(
            "this manager cannot change plugins".to_owned(),
        ))
    }

    /// Enable or disable one plugin for a specific session, using that
    /// session's selected provider, executor, and context policy for runtime
    /// refusals.
    fn set_plugin_enabled_for_session(
        &self,
        session: &Arc<dyn SessionHandle>,
        name: &str,
        enabled: bool,
    ) -> Result<PluginToggle> {
        let _ = session;
        self.set_plugin_enabled(name, enabled)
    }

    /// Change one plugin's settings in the user's config, or in the trusted project's.
    ///
    /// The file is edited in place with its comments and formatting kept. A project
    /// edit is refused for a project that is not trusted, and for a file the
    /// session's configuration does not read. The change reaches a session on its
    /// next reload.
    fn edit_plugin_setting(&self, edit: &SettingEdit) -> Result<SettingEditReport> {
        let _ = edit;
        Err(Error::Invalid(
            "this manager cannot change plugin settings".to_owned(),
        ))
    }

    /// Every leaf the user config file holds, sorted by key.
    ///
    /// The user file only: project files, the environment, and `-c` are not
    /// shown, because this is what a `set` or `unset` would change.
    fn config_list(&self) -> Result<Vec<ConfigEntry>> {
        Err(Error::Invalid("this manager cannot read config".to_owned()))
    }

    /// The value the user config file holds at `key`, or `None` when it sets
    /// nothing there. A key this build does not read is refused.
    fn config_get(&self, key: &str) -> Result<Option<serde_json::Value>> {
        let _ = key;
        Err(Error::Invalid("this manager cannot read config".to_owned()))
    }

    /// Set `key` in the user config to `value`: JSON when it parses as JSON,
    /// otherwise the text itself as a string. The candidate file is validated
    /// before it is written, and a refusal leaves the file untouched.
    fn config_set(&self, key: &str, value: &str) -> Result<ConfigChange> {
        let _ = (key, value);
        Err(Error::Invalid(
            "this manager cannot change config".to_owned(),
        ))
    }

    /// Remove `key` from the user config, validated like
    /// [`SessionManager::config_set`].
    fn config_unset(&self, key: &str) -> Result<ConfigChange> {
        let _ = key;
        Err(Error::Invalid(
            "this manager cannot change config".to_owned(),
        ))
    }

    /// [`SessionManager::config_set`] for a running session, so that turning a
    /// plugin off through `<id>.disabled` is refused for what this session is
    /// using, as [`SessionManager::set_plugin_enabled_for_session`] refuses it.
    /// Any other key is the plain write.
    fn config_set_for_session(
        &self,
        session: &Arc<dyn SessionHandle>,
        key: &str,
        value: &str,
    ) -> Result<ConfigChange> {
        let _ = session;
        self.config_set(key, value)
    }

    /// [`SessionManager::config_unset`] for a running session; see
    /// [`SessionManager::config_set_for_session`].
    fn config_unset_for_session(
        &self,
        session: &Arc<dyn SessionHandle>,
        key: &str,
    ) -> Result<ConfigChange> {
        let _ = session;
        self.config_unset(key)
    }

    /// The themes a person can select: the built-ins, and the files in the user
    /// themes directory.
    ///
    /// The default knows only the built-ins, for a manager with no themes
    /// directory to read.
    fn themes(&self) -> Result<ThemeList> {
        Ok(ThemeList {
            entries: Theme::BUILTIN
                .iter()
                .map(|name| ThemeEntry {
                    name: (*name).to_owned(),
                    path: None,
                    error: None,
                })
                .collect(),
            overridden_by: None,
        })
    }

    /// The theme called `name`, read from its file when it is a user theme.
    ///
    /// A name that no built-in or file carries is refused rather than replaced by
    /// a default, and so is a file that does not load. The default knows only the
    /// built-ins.
    fn theme(&self, name: &str) -> Result<Theme> {
        Theme::builtin(name).ok_or_else(|| Error::Invalid(format!("no theme is named `{name}`")))
    }

    /// End a session and stop driving it.
    ///
    /// The handle stays valid for reading, but it sends nothing more. A frontend
    /// calls this for the session it is replacing, after the replacement is open.
    async fn close(&self, session: Arc<dyn SessionHandle>, reason: EndReason) -> Result<()>;

    /// Where a session this manager created belongs, asked before its first
    /// prompt is sent.
    ///
    /// A session created with [`WorktreeChoice::Auto`] may be rebuilt in a new
    /// worktree here rather than when it was created, so a session opened and
    /// closed without a prompt leaves no checkout behind. Only the first call for
    /// a session can move it. The default keeps every session where it is.
    async fn before_first_send(&self, session: &Arc<dyn SessionHandle>) -> Result<Placed> {
        let _ = session;
        Ok(Placed::Kept { note: None })
    }

    /// The process that holds a stored session open, if any.
    ///
    /// The answer is a probe of the session's lock that never waits, so it is
    /// true of the moment it was asked and no longer. A holder that has not yet
    /// written its process id is reported as `0`. The default knows of no holder.
    async fn holder(&self, id: &SessionId) -> Result<Option<u32>> {
        let _ = id;
        Ok(None)
    }

    /// Remove a worktree this manager created, without forcing it.
    ///
    /// A worktree a live session holds, one with uncommitted changes, and one
    /// another tool created are refused. The branch it had checked out is
    /// deleted only when git agrees it is merged.
    async fn remove_worktree(&self, path: &Path) -> Result<WorktreeRemoved> {
        let _ = path;
        Err(Error::Invalid(
            "this manager cannot remove worktrees".to_owned(),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::admin::SettingChange;
    use crate::plugin::ConfigScope;

    #[test]
    fn a_resume_target_reads_the_argument_it_was_given() {
        assert_eq!(ResumeTarget::from_arg(None), ResumeTarget::Latest);
        assert_eq!(ResumeTarget::from_arg(Some("  ")), ResumeTarget::Latest);
        assert_eq!(
            ResumeTarget::from_arg(Some(" 5a1b")),
            ResumeTarget::Id("5a1b".to_owned())
        );
    }

    /// A manager with nothing of its own: every method a frontend must have, and
    /// none of the defaulted ones.
    struct Bare;

    #[async_trait]
    impl SessionManager for Bare {
        async fn create(&self, _opts: CreateOpts) -> Result<Opened> {
            Err(Error::Invalid("bare".to_owned()))
        }

        async fn resume(&self, _opts: ResumeOpts) -> Result<Opened> {
            Err(Error::Invalid("bare".to_owned()))
        }

        async fn list(&self, _filter: ListFilter) -> Result<Listing> {
            Err(Error::Invalid("bare".to_owned()))
        }

        fn models(&self) -> Vec<String> {
            Vec::new()
        }

        async fn close(&self, _session: Arc<dyn SessionHandle>, _reason: EndReason) -> Result<()> {
            Ok(())
        }
    }

    fn edit(scope: ConfigScope, change: SettingChange) -> SettingEdit {
        SettingEdit {
            plugin: "mcp".to_owned(),
            path: vec!["servers".to_owned(), "github".to_owned()],
            change,
            scope,
            file: None,
        }
    }

    /// A manager that does not override the edit has no way to write a file, so it
    /// refuses rather than reporting a change it did not make.
    #[test]
    fn a_manager_that_does_not_edit_settings_refuses_every_edit() {
        let manager = Bare;
        for scope in [ConfigScope::User, ConfigScope::Project] {
            for change in [
                SettingChange::Set(serde_json::json!({ "command": "gh-mcp" })),
                SettingChange::Remove,
            ] {
                let error = manager
                    .edit_plugin_setting(&edit(scope, change))
                    .expect_err("the default writes nothing");
                assert!(
                    matches!(&error, Error::Invalid(message)
                        if message == "this manager cannot change plugin settings"),
                    "{scope:?}: {error}"
                );
            }
        }
    }

    /// A manager with no themes directory still offers every built-in, in order,
    /// and resolves each by name; it never invents a theme for an unknown one.
    #[test]
    fn a_manager_with_no_themes_directory_offers_only_the_built_ins() {
        let manager = Bare;
        let list = manager.themes().expect("the built-ins are always there");
        let names: Vec<&str> = list
            .entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, Theme::BUILTIN);
        assert!(
            list.entries
                .iter()
                .all(|entry| entry.path.is_none() && entry.error.is_none())
        );
        assert_eq!(list.overridden_by, None);
        for name in Theme::BUILTIN {
            assert_eq!(manager.theme(name).expect(name).name(), name);
        }
        let error = manager.theme("solarized").expect_err("nothing is made up");
        assert!(
            matches!(&error, Error::Invalid(message) if message.contains("`solarized`")),
            "{error}"
        );
    }

    #[test]
    fn a_manager_without_config_access_refuses_every_config_operation() {
        let manager = Bare;
        let refused = |result: Result<()>, word: &str| match result {
            Err(Error::Invalid(message)) => assert!(message.contains(word), "{message}"),
            other => panic!("expected a refusal, got {other:?}"),
        };
        refused(manager.config_list().map(drop), "cannot read config");
        refused(
            manager.config_get("model.default").map(drop),
            "cannot read config",
        );
        refused(
            manager.config_set("model.default", "a/b").map(drop),
            "cannot change config",
        );
        refused(
            manager.config_unset("model.default").map(drop),
            "cannot change config",
        );
    }

    #[test]
    fn a_fork_asks_for_the_latest_finished_turn_unless_told_otherwise() {
        assert_eq!(
            ForkOpts::new("01ABC"),
            ForkOpts {
                source: "01ABC".to_owned(),
                turn: None
            }
        );
        assert_eq!(ForkOpts::new("01ABC").at(3).turn, Some(3));
    }

    #[tokio::test]
    async fn a_manager_with_no_store_refuses_to_fork() {
        let error = Bare
            .fork(ForkOpts::new("01ABC"))
            .await
            .expect_err("nothing to fork in");
        assert!(
            matches!(&error, Error::Invalid(message) if message.contains("cannot fork")),
            "{error:?}"
        );
    }

    #[test]
    fn create_options_start_on_the_automatic_worktree_choice() {
        assert_eq!(CreateOpts::none().worktree, WorktreeChoice::Auto);
        assert_eq!(
            CreateOpts::none()
                .with_worktree(Some("fix".to_owned()))
                .worktree,
            WorktreeChoice::New(Some("fix".to_owned()))
        );
        assert_eq!(
            CreateOpts::none().with_worktree(None).worktree,
            WorktreeChoice::New(None)
        );
        let options = CreateOpts::none()
            .with_cwd("/repo")
            .with_model("p/m")
            .without_worktree();
        assert_eq!(options.worktree, WorktreeChoice::Off);
        assert_eq!(options.cwd, Some(PathBuf::from("/repo")));
        assert_eq!(options.model.as_deref(), Some("p/m"));
    }

    #[tokio::test]
    async fn a_manager_without_worktrees_knows_no_holder_and_removes_nothing() {
        let manager = Bare;
        let id = SessionId::new("01J00000000000000000000000");
        assert_eq!(manager.holder(&id).await.expect("holder"), None);
        let refused = manager
            .remove_worktree(Path::new("/w"))
            .await
            .expect_err("unsupported");
        assert!(refused.to_string().contains("cannot remove worktrees"));
    }

    #[test]
    fn a_list_filter_starts_with_everything() {
        let filter = ListFilter::all();
        assert_eq!(filter.cwd, None);
        assert_eq!(filter.limit, None);
        assert_eq!(
            ListFilter::in_dir("/repo").with_limit(5),
            ListFilter {
                cwd: Some(PathBuf::from("/repo")),
                limit: Some(5)
            }
        );
    }
}
