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

use crate::admin::{PluginListing, PluginToggle, SettingEdit, SettingEditReport};
use crate::frontend::{CommandLevel, SlashCommand, TranscriptVerbosity};
use crate::protocol::SessionMeta;
use crate::session::SessionHandle;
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

/// What a caller wants a new session to be.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CreateOpts {
    /// The directory the session works in; `None` is the manager's own.
    pub cwd: Option<PathBuf>,
    /// The model to start on, in the `provider/model` form config uses. `None`
    /// starts on the configured default.
    pub model: Option<String>,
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
}

/// Which stored session to bring back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ResumeTarget {
    /// The newest session in the directory asked about.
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
    /// The command level the surface should show, when it changed.
    pub command_level: Option<CommandLevel>,
    /// The transcript verbosity the surface should show, when it changed.
    pub transcript: Option<TranscriptVerbosity>,
}

impl fmt::Debug for StartupAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StartupAnswer")
            .field("proceed", &self.proceed)
            .field("warnings", &self.warnings)
            .field("commands", &self.commands.as_ref().map(Vec::len))
            .field("command_level", &self.command_level)
            .field("transcript", &self.transcript)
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
            command_level: None,
            transcript: None,
        }
    }

    /// Stop without opening a session.
    #[must_use]
    pub fn stop() -> Self {
        Self {
            proceed: false,
            warnings: Vec::new(),
            commands: None,
            command_level: None,
            transcript: None,
        }
    }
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
    /// `Latest` is the newest session started in `cwd`. An `Id` prefix that names
    /// more than one session is refused rather than resolved to the first of them:
    /// a frontend that was given an ambiguous argument is told so.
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

    /// End a session and stop driving it.
    ///
    /// The handle stays valid for reading, but it sends nothing more. A frontend
    /// calls this for the session it is replacing, after the replacement is open.
    async fn close(&self, session: Arc<dyn SessionHandle>, reason: EndReason) -> Result<()>;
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

    /// A manager that implements only what the trait requires, so every provided
    /// method answers as a surface's default.
    struct Bare;

    #[async_trait]
    impl SessionManager for Bare {
        async fn create(&self, _opts: CreateOpts) -> Result<Opened> {
            Err(Error::Invalid("a bare manager opens nothing".to_owned()))
        }

        async fn resume(&self, _opts: ResumeOpts) -> Result<Opened> {
            Err(Error::Invalid("a bare manager opens nothing".to_owned()))
        }

        async fn list(&self, _filter: ListFilter) -> Result<Listing> {
            Err(Error::Invalid("a bare manager lists nothing".to_owned()))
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
