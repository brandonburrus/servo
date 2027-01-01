//! Opening and listing sessions on behalf of a frontend.
//!
//! A frontend does not build sessions: it asks a [`Sessions`] for one and is
//! handed a handle it can drive. Everything a session needs — the config layered
//! for its directory, its commands, its provider, its store directory — is the
//! manager's to assemble, so a second frontend does not have to reimplement the
//! composition root to show a conversation. [`SessionControl`] carries the
//! lifecycle hooks a manager may add, and [`SessionSurfaces`] the surface data a
//! frontend may read back.

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::admin::{
    ConfigChange, ConfigEntry, ConfigSetting, PluginListing, PluginToggle, SettingEdit,
    SettingEditReport, ThemeList,
};
use crate::attachment::Attachment;
use crate::attention::Notifications;
use crate::auto_merge::AutoMerge;
use crate::changes::{ChangedFile, FileDiff};
use crate::dictation::Dictation;
use crate::events::EventSink;
use crate::frontend::{
    CommandLevel, EditingMode, KeyNames, Logo, PromptAdornment, PromptLights, SlashCommandEntry,
    SubmitWhileRunning, ThinkingVerbosity, TranscriptVerbosity,
};
use crate::jobs::SessionJobs;
use crate::library::Skipped;
use crate::protocol::{
    ApprovalPolicy, ForkedFrom, ReasoningEffort, SessionId, SessionMeta, SpendLimits, TurnReason,
};
use crate::rows::Rows;
use crate::session::SessionHandle;
use crate::status::StatusContribution;
use crate::theme::Theme;
use crate::warning::Warning;
use crate::{EndReason, Error, Result};
use async_trait::async_trait;

/// A session that was opened, and anything worth saying about how.
#[derive(Clone)]
#[non_exhaustive]
pub struct Opened {
    /// The handle that drives it.
    pub session: Arc<dyn SessionHandle>,
    /// Problems that did not stop the session from starting.
    ///
    /// A frontend shows these; nothing here is written to the terminal by the
    /// manager itself, because the surface that asked is the one that knows where
    /// a warning can be seen without wrecking its layout.
    pub warnings: Vec<Warning>,
    /// Where the session works, when that is not the directory it was asked for: the
    /// worktree made for it. Nothing is wrong, so a frontend shows these plainly.
    pub notes: Vec<String>,
    /// The agent that was asked for, when `session` is not its own but the one it runs
    /// in: an agent at work is open there and nowhere else. A frontend shows it there.
    pub agent: Option<SessionId>,
}

impl Opened {
    /// An opened session with nothing to warn about.
    #[must_use]
    pub fn new(session: Arc<dyn SessionHandle>) -> Self {
        Self {
            session,
            warnings: Vec::new(),
            notes: Vec::new(),
            agent: None,
        }
    }

    with_fields!(
        with_warnings => warnings: Vec<Warning>,
        with_notes => notes: Vec<String>,
        with_agent => agent: Option<SessionId>,
    );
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
#[non_exhaustive]
pub struct Listing {
    /// The sessions that could be read, newest activity first.
    pub entries: Vec<SessionMeta>,
    /// Problems that did not stop the listing.
    ///
    /// Stored sessions that cannot be read are told of here, rather than by a failed
    /// listing or by sessions that silently disappear from the frontend's history. One
    /// warning can stand for many sessions, and [`Listing::unread`] has each. Shown the
    /// same way as [`Opened::warnings`].
    pub warnings: Vec<Warning>,
    /// The stored sessions that could not be read, each with why.
    pub unread: Vec<Skipped>,
    /// The sessions of runs that are deleted when they end, which
    /// [`CreateOpts::unsaved`] asks for, whatever the filter's limit is.
    ///
    /// They are kept apart because a frontend does not list them and nothing can
    /// resume them. They still work in their directories, so a caller that asks
    /// whether a directory is in use has to count them.
    pub unsaved: Vec<SessionMeta>,
}

impl Listing {
    with_fields!(
        with_entries => entries: Vec<SessionMeta>,
        with_warnings => warnings: Vec<Warning>,
        with_unread => unread: Vec<Skipped>,
        with_unsaved => unsaved: Vec<SessionMeta>,
    );
}

/// Whether a new session works in a git worktree of its own.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum WorktreeChoice {
    /// Follow the `worktree.auto` setting: a session in a main checkout may be
    /// moved into a new worktree before its first prompt, through
    /// [`SessionControl::before_first_send`].
    #[default]
    Auto,
    /// Work in the directory itself, whatever the setting says.
    Off,
    /// Create a worktree branched from the directory's HEAD now and work there,
    /// under the given name or a random one.
    New(Option<String>),
}

/// How a session is opened: who answers its questions, how its first turn is
/// tuned, and where its events go beyond the log.
///
/// The defaults describe an interactive frontend: a person answers approvals and
/// owner questions, and the log is the only event sink. A headless caller sets
/// [`headless`](OpenOptions::headless) and passes the turn's parameters here
/// rather than after the session exists.
#[derive(Clone)]
#[non_exhaustive]
pub struct OpenOptions {
    /// Whether the session asks a person to approve tool calls.
    pub asks: bool,
    /// Whether a command may ask the owner a question.
    pub owner_questions: bool,
    /// The approval policy for runs with nobody to ask.
    pub approval: Option<ApprovalPolicy>,
    /// Provider request parameters for the first turn.
    pub params: serde_json::Map<String, serde_json::Value>,
    /// The reasoning effort for the first turn, when one is set.
    pub effort: Option<ReasoningEffort>,
    /// Files attached to the first turn.
    pub attachments: Vec<Attachment>,
    /// Another sink for the session's events, beyond the store's log.
    pub forward: Option<Arc<dyn EventSink>>,
    /// The JSON Schema the session's own answers have to fit. The sessions below it
    /// answer it in words, so it is never asked of them.
    pub output_schema: Option<serde_json::Map<String, serde_json::Value>>,
    /// What the session and everything below it may spend while it is open. What it had
    /// used before does not count.
    pub limits: SpendLimits,
}

impl fmt::Debug for OpenOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("OpenOptions")
            .field("asks", &self.asks)
            .field("owner_questions", &self.owner_questions)
            .field("approval", &self.approval)
            .field("params", &self.params)
            .field("effort", &self.effort)
            .field("attachments", &self.attachments)
            .field("forward", &self.forward.is_some())
            .field("output_schema", &self.output_schema)
            .field("limits", &self.limits)
            .finish()
    }
}

impl Default for OpenOptions {
    fn default() -> Self {
        Self::interactive()
    }
}

impl OpenOptions {
    /// Options for a surface where a person answers approvals and questions.
    #[must_use]
    pub fn interactive() -> Self {
        Self {
            asks: true,
            owner_questions: true,
            approval: None,
            params: serde_json::Map::new(),
            effort: None,
            attachments: Vec::new(),
            forward: None,
            output_schema: None,
            limits: SpendLimits::default(),
        }
    }

    /// Options for a run with nobody to ask.
    #[must_use]
    pub fn headless() -> Self {
        Self {
            asks: false,
            owner_questions: false,
            ..Self::default()
        }
    }

    /// The same options, with provider request parameters for the first turn.
    #[must_use]
    pub fn with_params(mut self, params: serde_json::Map<String, serde_json::Value>) -> Self {
        self.params = params;
        self
    }

    /// The same options, asking for `effort` on the first turn.
    #[must_use]
    pub fn with_effort(mut self, effort: ReasoningEffort) -> Self {
        self.effort = Some(effort);
        self
    }

    /// The same options, with the approval policy for runs with nobody to ask.
    #[must_use]
    pub fn with_approval(mut self, policy: ApprovalPolicy) -> Self {
        self.approval = Some(policy);
        self
    }

    /// The same options, attaching `attachments` to the first turn.
    #[must_use]
    pub fn with_attachments(mut self, attachments: Vec<Attachment>) -> Self {
        self.attachments = attachments;
        self
    }

    /// The same options, forwarding every event to `forward`.
    #[must_use]
    pub fn with_forward(mut self, forward: Arc<dyn EventSink>) -> Self {
        self.forward = Some(forward);
        self
    }

    /// The same options, holding the session's answers to `schema`.
    #[must_use]
    pub fn with_output_schema(
        mut self,
        schema: serde_json::Map<String, serde_json::Value>,
    ) -> Self {
        self.output_schema = Some(schema);
        self
    }

    with_fields!(
        with_asks => asks: bool,
        with_owner_questions => owner_questions: bool,
        with_limits => limits: SpendLimits,
    );
}

/// What a caller wants a new session to be.
#[derive(Clone, Debug, Default)]
#[non_exhaustive]
pub struct CreateOpts {
    /// The directory the session works in; `None` is the manager's own.
    pub cwd: Option<PathBuf>,
    /// The model to start on, in the `provider/model` form config uses. `None`
    /// starts on the configured default.
    pub model: Option<String>,
    /// Whether the session gets a worktree of its own.
    pub worktree: WorktreeChoice,
    /// Whether the session and those below it stay out of every list, cannot be
    /// resumed, and are deleted once they have ended.
    ///
    /// The host deletes them, not [`SessionHandle::close`]: `servo run` as it exits,
    /// and otherwise the next Servo a person starts.
    pub unsaved: bool,
    /// What a plugin opens it for, in a word that the plugin chose. It has the
    /// [commands for that](crate::Command::purpose), which no other session has.
    pub purpose: Option<String>,
    /// Whether it may not write to its project, where the sandbox can hold it to that.
    pub read_only: bool,
    /// The [one command](crate::NewSession::only_command) that its model can run.
    pub only_command: Option<String>,
    /// The session whose `/handoff` wrote its first message.
    pub handed_off_from: Option<SessionId>,
    /// How the session is opened.
    pub open: OpenOptions,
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

    /// The same options, for a session that is not kept.
    #[must_use]
    pub fn unsaved(mut self) -> Self {
        self.unsaved = true;
        self
    }

    /// The same options, for a session that is opened for `purpose`.
    #[must_use]
    pub fn with_purpose(mut self, purpose: Option<String>) -> Self {
        self.purpose = purpose;
        self
    }

    /// The same options, for a session that only reads where that can be enforced.
    #[must_use]
    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// The same options, for a session whose model can run `command` and nothing else.
    #[must_use]
    pub fn with_only_command(mut self, command: Option<String>) -> Self {
        self.only_command = command;
        self
    }

    /// The same options, for a session whose first message `from` wrote.
    #[must_use]
    pub fn with_handed_off_from(mut self, from: Option<SessionId>) -> Self {
        self.handed_off_from = from;
        self
    }

    /// The same options, opened with `open`.
    #[must_use]
    pub fn with_open(mut self, open: OpenOptions) -> Self {
        self.open = open;
        self
    }
}

/// What came of trying to reach a machine again that the connection was lost to.
#[derive(Debug)]
#[non_exhaustive]
pub enum Reconnected {
    /// The session is open again, with everything it did meanwhile. It is a new one with
    /// another ID when nobody had written in it, since nothing keeps such a session.
    Opened(Opened),
    /// The machine did not answer. It can later.
    NotYet,
    /// What connects to it has to ask the person something, such as a passphrase.
    Asks,
}

/// Where a session belongs before its first prompt is sent.
#[derive(Debug)]
#[non_exhaustive]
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
#[non_exhaustive]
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

impl WorktreeRemoved {
    /// A removed worktree that had no branch.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            branch: None,
            branch_deleted: false,
            kept_because: None,
        }
    }

    with_fields!(
        with_branch => branch: Option<String>,
        with_branch_deleted => branch_deleted: bool,
        with_kept_because => kept_because: Option<String>,
    );
}

/// Which stored session to bring back.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ResumeTarget {
    /// The newest session a person started in the checkout the directory asked about
    /// is in, or in that directory outside a repository. A child session a plugin
    /// started is never chosen; it is resumed by its id, while the session that
    /// started it is still stored.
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
/// The target and the directory are the same pair [`Sessions::resume`] has
/// always taken; the model is there because a resume opens the provider the
/// session was stored with, and a provider that has since been removed or lost
/// its key fails the resume before a frontend could switch it. Naming the model
/// here is what lets the replacement be the one the session is opened on.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct ResumeOpts {
    /// Which stored session to bring back.
    pub target: ResumeTarget,
    /// The directory the target is resolved in.
    pub cwd: PathBuf,
    /// The model to open it on, instead of the one it was stored with.
    pub model: Option<String>,
    /// How the session is opened.
    pub open: OpenOptions,
}

impl ResumeOpts {
    /// The session `target` names, resolved in `cwd`.
    #[must_use]
    pub fn new(target: ResumeTarget, cwd: impl Into<PathBuf>) -> Self {
        Self {
            target,
            cwd: cwd.into(),
            model: None,
            open: OpenOptions::default(),
        }
    }

    /// The same resume, opening the session on `model` as `provider/model`.
    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = Some(model.into());
        self
    }

    /// The same resume, opened with `open`.
    #[must_use]
    pub fn with_open(mut self, open: OpenOptions) -> Self {
        self.open = open;
        self
    }
}

/// Which stored sessions to list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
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
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Presentation {
    /// How much of a command the surface shows by default.
    pub commands: CommandLevel,
    /// How much working the transcript folds into a summary.
    pub transcript: TranscriptVerbosity,
    /// What a line sent while a turn runs does by default.
    pub submit_while_running: SubmitWhileRunning,
    /// How keys edit the line in the prompt field.
    pub editing_mode: EditingMode,
    /// Whether changed lines are filled with a color where they are shown.
    #[serde(default = "on")]
    pub diff_tint: bool,
    /// What the person is told while they look elsewhere, and how. A host from before it
    /// had this says nothing of it.
    #[serde(default)]
    pub notifications: Notifications,
    /// How much of a thought the surface shows while the model has it.
    #[serde(default)]
    pub thinking: ThinkingVerbosity,
    /// The most columns the conversation takes, or `None` for all there are.
    #[serde(default = "widest")]
    pub max_width: Option<u16>,
    /// Whether an empty conversation shows a tip.
    #[serde(default = "on")]
    pub tips: bool,
    /// Whether new text fades in, and what is only news fades out.
    #[serde(default = "on")]
    pub motion: bool,
    /// Whether the terminal's tab says how the session stands.
    #[serde(default = "on")]
    pub tab_status: bool,
    /// Whether misspelled words of a message are marked.
    #[serde(default = "on")]
    pub spelling: bool,
    /// The lights around the prompt.
    #[serde(default)]
    pub prompt_lights: PromptLights,
    /// What an empty conversation has behind it.
    #[serde(default)]
    pub logo: Logo,
    /// The most options a completion list shows at once, or 0 for no list.
    #[serde(default = "most_completions")]
    pub max_completions: u8,
    /// How the keys that the surface teaches are named.
    #[serde(default)]
    pub key_names: KeyNames,
    /// What the title line and the status line show. It never leaves the process: it can
    /// name programs to run, and a surface runs only those of the config it read itself.
    #[serde(skip)]
    pub rows: Rows,
}

/// The most columns the conversation takes until config says otherwise.
fn widest() -> Option<u16> {
    Some(120)
}

/// The options a completion list shows until config says otherwise.
fn most_completions() -> u8 {
    8
}

/// What a flag is until config says otherwise, and what a peer that does not know it does.
fn on() -> bool {
    true
}

impl Default for Presentation {
    fn default() -> Self {
        Self {
            commands: CommandLevel::default(),
            transcript: TranscriptVerbosity::default(),
            submit_while_running: SubmitWhileRunning::default(),
            editing_mode: EditingMode::default(),
            diff_tint: on(),
            notifications: Notifications::default(),
            thinking: ThinkingVerbosity::default(),
            max_width: widest(),
            tips: on(),
            motion: on(),
            tab_status: on(),
            spelling: on(),
            prompt_lights: PromptLights::default(),
            max_completions: most_completions(),
            key_names: KeyNames::default(),
            logo: Logo::default(),
            rows: Rows::default(),
        }
    }
}

impl Presentation {
    with_fields!(
        with_commands => commands: CommandLevel,
        with_transcript => transcript: TranscriptVerbosity,
        with_submit_while_running => submit_while_running: SubmitWhileRunning,
        with_editing_mode => editing_mode: EditingMode,
        with_diff_tint => diff_tint: bool,
        with_notifications => notifications: Notifications,
        with_thinking => thinking: ThinkingVerbosity,
        with_max_width => max_width: Option<u16>,
        with_tips => tips: bool,
        with_motion => motion: bool,
        with_tab_status => tab_status: bool,
        with_spelling => spelling: bool,
        with_prompt_lights => prompt_lights: PromptLights,
        with_max_completions => max_completions: u8,
        with_key_names => key_names: KeyNames,
        with_logo => logo: Logo,
        with_rows => rows: Rows,
    );
}

/// What [`SessionControl::startup`] came to.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum StartupStep {
    /// The person has to be asked this first. Give what they chose to
    /// [`SessionControl::answer_startup`], and open no session before it has answered.
    Ask(StartupQuestion),
    /// There is nothing to ask: go on as this says.
    Ready(Box<StartupAnswer>),
}

impl StartupStep {
    /// Nothing to ask, and `answer` to go on with.
    #[must_use]
    pub fn ready(answer: StartupAnswer) -> Self {
        Self::Ready(Box::new(answer))
    }
}

/// A question the manager needs a frontend to ask before it can open a session.
///
/// The frontend owns how it asks: the manager supplies the words and the
/// choices, and receives the choice back through
/// [`SessionControl::answer_startup`].
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct StartupQuestion {
    /// What is being decided, usually naming the project.
    pub detail: String,
    /// The question the choices answer.
    pub question: String,
    /// The choices, in order. The first accepts, and taking any other declines.
    ///
    /// Open with none marked: the question can come up while the person is typing, and
    /// a marked choice would take the `Enter` meant for their line.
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

/// What the manager says once it knows the project: after the startup question is
/// answered, or at once when there was none to ask.
#[derive(Clone)]
#[non_exhaustive]
pub struct StartupAnswer {
    /// Whether a session may be opened.
    pub proceed: bool,
    /// Problems that did not stop the session from opening.
    pub warnings: Vec<Warning>,
    /// The slash commands the surface should run with, when they changed.
    pub commands: Option<Vec<Arc<SlashCommandEntry>>>,
    /// The prompt adornments the surface should draw with, when they changed.
    pub prompt_adornments: Option<Vec<Arc<dyn PromptAdornment>>>,
    /// The live statuses the surface should poll, when they changed.
    pub statuses: Option<Vec<Arc<dyn StatusContribution>>>,
    /// The sources of spoken text the surface should listen through, when they changed.
    pub dictations: Option<Vec<Arc<dyn Dictation>>>,
    /// How the surface should present a workspace's session, when it changed.
    pub presentation: Option<Presentation>,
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
            .field("dictations", &self.dictations.as_ref().map(Vec::len))
            .field("presentation", &self.presentation)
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
            dictations: None,
            presentation: None,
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
            dictations: None,
            presentation: None,
        }
    }

    with_fields!(
        with_warnings => warnings: Vec<Warning>,
        with_commands => commands: Option<Vec<Arc<SlashCommandEntry>>>,
        with_prompt_adornments => prompt_adornments: Option<Vec<Arc<dyn PromptAdornment>>>,
        with_statuses => statuses: Option<Vec<Arc<dyn StatusContribution>>>,
        with_dictations => dictations: Option<Vec<Arc<dyn Dictation>>>,
        with_presentation => presentation: Option<Presentation>,
    );
}

/// Which files a fork starts with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ForkFiles {
    /// As they were at the end of the turn it is forked at.
    Turn,
    /// As they are now.
    Now,
}

impl ForkFiles {
    /// Read what a command line calls it.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        [Self::Turn, Self::Now]
            .into_iter()
            .find(|files| files.as_str() == name)
    }

    /// What a command line calls it.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Turn => "turn",
            Self::Now => "now",
        }
    }
}

/// What a person chooses between when a session went on after the turn it is forked at.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ForkStart {
    /// The turn the fork ends on, counted from 1.
    pub turn: u32,
    /// The files that are not as that turn left them. With none, and `unknown` absent, there
    /// is nothing to choose.
    pub changed: Vec<ChangedFile>,
    /// Why the files as that turn left them are not known, as the end of a sentence. The
    /// fork can then only start with the files as they are now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unknown: Option<String>,
}

impl ForkStart {
    /// A fork at `turn` with nothing to choose.
    #[must_use]
    pub fn new(turn: u32) -> Self {
        Self {
            turn,
            ..Self::default()
        }
    }

    /// Whether [`ForkOpts::files`] has to say which files the fork gets.
    #[must_use]
    pub fn is_choice(&self) -> bool {
        self.unknown.is_some() || !self.changed.is_empty()
    }

    with_fields!(
        with_changed => changed: Vec<ChangedFile>,
        with_unknown => unknown: Option<String>,
    );
}

/// Which session to fork, and where.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ForkOpts {
    /// The session to copy: an id, or a prefix long enough to name it alone.
    pub source: String,
    /// The turn the fork ends on, counted from 1. `None` is the latest turn that
    /// finished.
    pub turn: Option<u32>,
    /// Work in the source's folder, and make no worktree for the fork.
    pub here: bool,
    /// The files its worktree starts with. `None` is those of now, and is refused where
    /// [`Sessions::fork_start`] says that there is a choice.
    pub files: Option<ForkFiles>,
}

impl ForkOpts {
    /// A fork of `source` at its latest finished turn.
    #[must_use]
    pub fn new(source: impl Into<String>) -> Self {
        Self {
            source: source.into(),
            turn: None,
            here: false,
            files: None,
        }
    }

    /// The same fork, ending on `turn` instead.
    #[must_use]
    pub fn at(mut self, turn: u32) -> Self {
        self.turn = Some(turn);
        self
    }

    with_fields!(
        with_here => here: bool,
        with_files => files: Option<ForkFiles>,
    );
}

/// A session copied from another one at a finished turn.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Forked {
    /// The new session, which resumes like any other.
    pub id: SessionId,
    /// The session and turn it was copied from.
    pub from: ForkedFrom,
    /// How the turn it ends on finished.
    pub reason: TurnReason,
    /// What the person should know about its folder, such as why it has none of its own.
    pub notes: Vec<String>,
}

impl Forked {
    /// The session `id` copied from `from`.
    #[must_use]
    pub fn new(id: SessionId, from: ForkedFrom, reason: TurnReason) -> Self {
        Self {
            id,
            from,
            reason,
            notes: Vec::new(),
        }
    }

    with_fields!(with_notes => notes: Vec<String>);
}

/// What is new in a fork that has a worktree of its own, for a person to look at before it
/// is taken.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ForkChanges {
    /// The fork.
    pub session: SessionId,
    /// The branch it works on.
    pub branch: String,
    /// The checkout it was forked from, which the changes go into.
    pub to: String,
    /// What differs from what the fork started with, or from what was taken last. Empty when
    /// nothing is new.
    pub files: Vec<ChangedFile>,
    /// What changed and is never taken: submodules, and files that configure Servo.
    pub left_out: Vec<String>,
    /// The files that do not fit what is in `to` now. With any, nothing can be taken.
    pub misfits: Vec<String>,
    /// What still runs in either session and may be writing files, as a sentence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub busy: Option<String>,
    /// What a take is told that the person saw. Only whoever made it knows what it means.
    pub seen: String,
}

impl ForkChanges {
    /// The changes of the fork `session` on `branch`, which go into `to`.
    #[must_use]
    pub fn new(
        session: SessionId,
        branch: impl Into<String>,
        to: impl Into<String>,
        seen: impl Into<String>,
    ) -> Self {
        Self {
            session,
            branch: branch.into(),
            to: to.into(),
            files: Vec::new(),
            left_out: Vec::new(),
            misfits: Vec::new(),
            busy: None,
            seen: seen.into(),
        }
    }

    with_fields!(
        with_files => files: Vec<ChangedFile>,
        with_left_out => left_out: Vec<String>,
        with_misfits => misfits: Vec<String>,
        with_busy => busy: Option<String>,
    );
}

/// The files that were taken from a fork, or put back.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Taken {
    /// The branch of the fork.
    pub branch: String,
    /// The checkout they are in, or were.
    pub to: String,
    pub files: Vec<String>,
    /// What else the person should know, such as what was left out.
    pub notes: Vec<String>,
}

impl Taken {
    /// `files` between the fork on `branch` and the checkout at `to`.
    #[must_use]
    pub fn new(branch: impl Into<String>, to: impl Into<String>, files: Vec<String>) -> Self {
        Self {
            branch: branch.into(),
            to: to.into(),
            files,
            notes: Vec::new(),
        }
    }

    with_fields!(with_notes => notes: Vec<String>);
}

/// The answer of a manager whose forks have no files of their own.
fn no_worktrees<T>() -> Result<T> {
    Err(crate::Error::Invalid(
        "this host does not bring back the changes of a fork".to_owned(),
    ))
}

/// What a frontend opens sessions through.
///
/// One per process, shared by every frontend the frontend asks for: two sessions
/// open at once are two sessions, not two harnesses.
#[async_trait]
pub trait Sessions: Send + Sync + 'static {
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
    /// A session whose log cannot be read is named in [`Listing::unread`] and
    /// left out of the entries, because one unreadable session is not a reason to
    /// withhold the others or to fail the listing.
    async fn list(&self, filter: ListFilter) -> Result<Listing>;
    /// Copy a stored session up to a finished turn into a new one, with a git worktree of
    /// its own unless [`ForkOpts::here`] is set or none can be made. Where it works is in
    /// [`ForkedFrom::workspace`].
    ///
    /// The new session is stored, not opened: a frontend that wants to show it
    /// resumes it by the id it gets back. The source is read without its lock and
    /// never written, so a session that is running, this process's included, can
    /// be forked. A source another session started, a turn its log does not hold,
    /// and a turn that has not finished are refused.
    async fn fork(&self, opts: ForkOpts) -> Result<Forked>;
    /// What a person has to choose before [`fork`](Self::fork) is asked for `opts`: which
    /// files the fork gets, when the session went on after the turn and they changed.
    ///
    /// Nothing is made. What `opts` settles already is not asked again. The default has
    /// nothing to choose.
    async fn fork_start(&self, opts: &ForkOpts) -> Result<ForkStart> {
        Ok(ForkStart::new(opts.turn.unwrap_or_default()))
    }
    /// What is new in the fork `session` since it was made, or since its changes were last
    /// taken. Nothing is written, and either session can be running.
    ///
    /// # Errors
    ///
    /// `session` is not a fork with a worktree of its own, or what is new in it cannot be
    /// told: a folder is gone, or the two were merged.
    async fn fork_changes(&self, session: &SessionId) -> Result<ForkChanges> {
        let _ = session;
        no_worktrees()
    }
    /// How `changes.files[file]` differs, as it was when `changes` were read.
    ///
    /// # Errors
    ///
    /// There is no such file, or its lines cannot be read any more.
    async fn fork_file(&self, changes: &ForkChanges, file: usize) -> Result<FileDiff> {
        let _ = (changes, file);
        no_worktrees()
    }
    /// Bring what is new in the fork `session` into the files it was forked from,
    /// uncommitted. All of it or none.
    ///
    /// `seen` is [`ForkChanges::seen`] of what the person was shown.
    ///
    /// # Errors
    ///
    /// The fork's files changed since, one does not fit, or either session runs a turn. Then
    /// no file is changed.
    async fn fork_take(&self, session: &SessionId, seen: &str) -> Result<Taken> {
        let _ = (session, seen);
        no_worktrees()
    }
    /// Reverse the last [`fork_take`](Self::fork_take) from `session` that still stands. Its
    /// changes can be taken again. With none from `session` itself, it is
    /// the last one that came into its files, from any of its forks.
    ///
    /// # Errors
    ///
    /// None stands, a file changed since, or either session runs a turn. Then no file is
    /// changed.
    async fn fork_untake(&self, session: &SessionId) -> Result<Taken> {
        let _ = session;
        no_worktrees()
    }
    /// End a session and stop driving it.
    ///
    /// The handle stays valid for reading, but it sends nothing more. A frontend
    /// calls this for the session it is replacing, after the replacement is open, or
    /// [`leave`](Self::leave) for one that goes on without it.
    /// Closing a handle that was already closed does nothing, so a command may
    /// close the session it leaves before the surface that shows it does.
    async fn close(&self, session: Arc<dyn SessionHandle>, reason: EndReason) -> Result<()>;
    /// Take the surface away from a session nobody asked to end: its terminal closed, or
    /// it failed.
    ///
    /// A session that can go on without its surface does. One that cannot is closed with
    /// `reason`, which is the default.
    async fn leave(&self, session: Arc<dyn SessionHandle>, reason: EndReason) -> Result<()> {
        self.close(session, reason).await
    }
}

/// What keeps a session from running a turn, until it is dropped.
pub type TurnHold = Box<dyn std::any::Any + Send + Sync>;

/// The optional lifecycle hooks a manager may add to a session.
///
/// A frontend asks for these only when its host provides them; the lifecycle
/// itself is on [`Sessions`].
#[async_trait]
pub trait SessionControl: Send + Sync + 'static {
    /// Settle everything about the project a session needs, and say whether the person
    /// has to be asked something first.
    ///
    /// A frontend is started from the person's own config alone, so that it can be on
    /// screen before the project has been looked at. It calls this once it is up, once,
    /// and before it opens a session or asks anything else of the host. The answer
    /// carries what the project changes: how to present a session, and the commands,
    /// adornments and statuses to use in place of the installed ones.
    ///
    /// It can take seconds in a large project. Keep drawing and reading keys beside it. A
    /// call that is dropped gives up its answer. When the frontend returns with one still
    /// running, the host does not wait for the project to be settled, but it does finish
    /// cleaning up after earlier runs, which is where a call starts.
    ///
    /// Return the error of a failed one from [`Frontend::run`](crate::Frontend::run):
    /// the host then says what is wrong, and how to fix it, where the terminal is the
    /// person's again. A second call is refused whatever became of the first, so it can
    /// neither ask nor grant anything twice.
    ///
    /// A frontend that never calls it can open sessions. The config of an untrusted
    /// project is left out of them, as it is while a question waits for its answer, and
    /// until then the host answers for the directory the process was started in, even
    /// when the session to bring back is stored elsewhere.
    async fn startup(&self) -> Result<StartupStep> {
        Ok(StartupStep::ready(StartupAnswer::proceed()))
    }
    /// Record the answer to the question [`SessionControl::startup`] asked and reload
    /// whatever the decision changes.
    async fn answer_startup(&self, _accept: bool) -> Result<StartupAnswer> {
        Ok(StartupAnswer::proceed())
    }
    /// What has to be asked before a session that works in `dir` is opened, which can be
    /// another project than the one the frontend was started in.
    ///
    /// Ask it before every session that the person chose from a list, however often that is.
    /// A question is answered with [`SessionControl::answer_startup`], and only the last one
    /// that was asked can be. When the answer says not to go on, open nothing and stay where
    /// you are: it is about that session and not about the frontend. The answer brings no
    /// commands or presentation, because those come with the session.
    ///
    /// The default has nothing to ask.
    async fn startup_in(&self, dir: &Path) -> Result<StartupStep> {
        let _ = dir;
        Ok(StartupStep::ready(StartupAnswer::proceed()))
    }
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
    /// Whether the sessions are on another machine, and the connection to it was lost. They
    /// go on there.
    fn is_cut_off(&self) -> bool {
        false
    }
    /// Reach that machine again, and open the session `id` from there.
    ///
    /// With `may_ask` the terminal has been given up, so that what connects can ask the
    /// person something in it. Without that nothing may be read from it or written to it.
    /// An error means that trying again is no use.
    async fn reconnect(&self, id: &SessionId, may_ask: bool) -> Result<Reconnected> {
        let _ = (id, may_ask);
        Ok(Reconnected::NotYet)
    }
    /// Keep the session `id` from running a turn while the answer is held, in whichever
    /// process it is, or `None` while it runs one. A turn that starts meanwhile waits.
    ///
    /// The one hold that changes a session's files from outside: take it for every session
    /// that works in them. The default holds nothing.
    async fn hold_turns(&self, id: &SessionId) -> Result<Option<TurnHold>> {
        let _ = id;
        Ok(Some(Box::new(())))
    }
    /// The process that holds a stored session open, if any.
    ///
    /// The answer is a probe of the session's lock that never waits, so it is
    /// true of the moment it was asked and no longer. A holder that has not yet
    /// written its process id is reported as `0`. A session that was deleted is held
    /// by nobody. The default knows of no holder.
    async fn holder(&self, id: &SessionId) -> Result<Option<u32>> {
        let _ = id;
        Ok(None)
    }
    /// What the sessions that no surface shows have to tell their owner: that one needs
    /// them, stopped with an error, or has finished, each as a line to put on screen.
    ///
    /// Only what has happened since it was last asked, so the first answer is empty. A
    /// frontend asks every few seconds, beside its loop, and shows each line once. The
    /// answer of a call that is dropped may be lost. The default is of a manager whose
    /// sessions all end with their surface, which has nothing to tell.
    async fn news(&self) -> Vec<String> {
        Vec::new()
    }
    /// How many of the sessions that no surface shows wait for their owner now, for a
    /// permission or an answer.
    ///
    /// Unlike [`news`](Self::news) it says how things stand and not what happened. A
    /// frontend asks as often. The default is of a manager that knows of none.
    async fn waiting(&self) -> usize {
        0
    }
    /// For which sessions `id` waits, and which wait for it, as `wake` has them do. A
    /// frontend asks as often as for [`news`](Self::news).
    async fn waits(&self, _id: &SessionId) -> SessionWaits {
        SessionWaits::default()
    }
}

/// What [`SessionControl::waits`] finds, each session by its title.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct SessionWaits {
    /// Those that are waited for, with whether they need the owner now.
    pub on: Vec<(String, bool)>,
    /// Those that wait for this one.
    pub by: Vec<String>,
}

impl SessionWaits {
    #[must_use]
    pub fn new(on: Vec<(String, bool)>, by: Vec<String>) -> Self {
        Self { on, by }
    }
}

pub trait SessionSurfaces: Send + Sync + 'static {
    /// `session` has loaded its config and its plugins again.
    ///
    /// A frontend says so before it asks what they contribute now. The default has nothing
    /// of its own to look at again. Whoever has reads its files beside the frontend's loop.
    fn reloaded(&self, session: &Arc<dyn SessionHandle>) {
        let _ = session;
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
    /// What to call each model and provider that the config of the workspace at `cwd`
    /// can name.
    ///
    /// It reads files, so a frontend asks beside its loop. The default knows no names,
    /// and then every ID is shown as it is.
    fn model_names(&self, cwd: &Path) -> crate::ModelNames {
        let _ = cwd;
        crate::ModelNames::default()
    }
    /// The branch that the folder `cwd` of a session on another [machine](crate::Machine) is
    /// on, as far as that is known. It answers at once, so a frontend can ask in its loop.
    ///
    /// For a session of this machine a frontend looks itself.
    fn branch(&self, cwd: &Path) -> Option<String> {
        let _ = cwd;
        None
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
    ) -> Option<Vec<Arc<SlashCommandEntry>>> {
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
    /// What looks after the pull requests of an open session, when one of its plugins does.
    fn auto_merge(&self, session: &Arc<dyn SessionHandle>) -> Option<Arc<dyn AutoMerge>> {
        let _ = session;
        None
    }
    /// What runs the owner's widgets for an open session, when one of its plugins does.
    fn widgets(&self, session: &Arc<dyn SessionHandle>) -> Option<Arc<dyn crate::Widgets>> {
        let _ = session;
        None
    }
    /// What knows the background jobs of an open session, when one of its plugins does.
    fn jobs(&self, session: &Arc<dyn SessionHandle>) -> Option<Arc<dyn SessionJobs>> {
        let _ = session;
        None
    }
    /// What knows the runs of an open session's workflows, when one of its plugins does.
    fn workflows(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Option<Arc<dyn crate::SessionWorkflows>> {
        let _ = session;
        None
    }
    /// The sources of spoken text of the plugins an open session loaded.
    ///
    /// `None` leaves the frontend's as they are.
    fn dictations(&self, session: &Arc<dyn SessionHandle>) -> Option<Vec<Arc<dyn Dictation>>> {
        let _ = session;
        None
    }
}

#[async_trait]
pub trait PluginAdmin: Send + Sync + 'static {
    /// Every plugin this build links, with its state and contributions.
    async fn plugins(&self) -> Result<Vec<PluginListing>>;
    /// The same list for one session: with the config of the folder it works in, and with
    /// [`PluginListing::needed`] for each plugin it cannot do without. The default knows of
    /// no session.
    async fn plugins_for_session(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Result<Vec<PluginListing>> {
        let _ = session;
        self.plugins().await
    }
    /// Enable or disable one installed plugin for the user config and report the
    /// rebuilt contributions.
    async fn set_plugin_enabled(&self, name: &str, enabled: bool) -> Result<PluginToggle>;
    /// Enable or disable one plugin for a specific session, using that
    /// session's selected provider, executor, and context policy for runtime
    /// refusals.
    async fn set_plugin_enabled_for_session(
        &self,
        session: &Arc<dyn SessionHandle>,
        name: &str,
        enabled: bool,
    ) -> Result<PluginToggle>;
    /// Change one plugin's settings in the user's config, or in the trusted project's.
    async fn edit_plugin_setting(&self, edit: &SettingEdit) -> Result<SettingEditReport>;
    /// Let the project use one entry of a plugin's settings, such as an MCP server, for as
    /// long as its definition is the one with this digest.
    ///
    /// Only a person approves one, after seeing what it is. Refused for a project that is
    /// not trusted as it is, for a command that the model ran, and by default, for a
    /// manager that keeps no approvals.
    async fn approve_entry(
        &self,
        plugin: &str,
        name: &str,
        definition: &crate::Sha256Hex,
    ) -> Result<()> {
        let _ = (plugin, name, definition);
        Err(crate::Error::Invalid(
            "this manager keeps no approvals".to_owned(),
        ))
    }
    /// The owner's Agent Plugins, on a manager that has any.
    fn packages(&self) -> Option<std::sync::Arc<dyn crate::packages::PackageAdmin>> {
        None
    }
}

#[async_trait]
pub trait ThemeAdmin: Send + Sync + 'static {
    /// The themes a person can select: the built-ins, and the files in the user
    /// themes directory.
    async fn themes(&self) -> Result<ThemeList>;
    /// The theme called `name`, read from its file when it is a user theme.
    async fn theme(&self, name: &str) -> Result<Theme>;
}

/// A rule for the commands that `pattern` names, stricter than what holds without it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct StricterRule {
    /// A key of `permissions.commands`, such as `git push`.
    pub pattern: String,
    /// Whether the commands never run. Otherwise the owner is asked each time.
    pub denies: bool,
}

impl StricterRule {
    #[must_use]
    pub fn new(pattern: impl Into<String>, denies: bool) -> Self {
        Self {
            pattern: pattern.into(),
            denies,
        }
    }

    /// The verdict that it writes.
    #[must_use]
    pub fn verdict(&self) -> crate::PermissionVerdict {
        match self.denies {
            true => crate::PermissionVerdict::Deny,
            false => crate::PermissionVerdict::Ask,
        }
    }
}

/// What a [`StricterRule`] or a [`CommandHook`](crate::CommandHook) would write into the
/// project's config.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ConfigDraft {
    pub file: PathBuf,
    /// What the file says now. `None` when it is not there.
    pub old: Option<String>,
    pub new: String,
    /// Whether it is a rule, and no other holds a command back so far.
    pub is_first: bool,
}

impl ConfigDraft {
    #[must_use]
    pub fn new(file: impl Into<PathBuf>, old: Option<String>, new: impl Into<String>) -> Self {
        Self {
            file: file.into(),
            old,
            new: new.into(),
            is_first: false,
        }
    }

    with_fields!(with_is_first => is_first: bool);
}

#[async_trait]
pub trait ConfigAdmin: ThemeAdmin + Send + Sync + 'static {
    /// Every leaf the user config file holds, sorted by key.
    async fn config_list(&self) -> Result<Vec<ConfigEntry>>;
    /// Every setting this build reads, sorted by key, with what the user config sets it to
    /// and what wins over that in the session's folder.
    ///
    /// `<plugin>.disabled` is left out unless the file sets it, because
    /// [`PluginAdmin`] turns plugins on and off. The default refuses, for a host that
    /// cannot describe its settings.
    async fn config_settings(
        &self,
        session: &Arc<dyn SessionHandle>,
    ) -> Result<Vec<ConfigSetting>> {
        let _ = session;
        Err(Error::Invalid(
            "this host cannot describe its settings".to_owned(),
        ))
    }
    /// The value the user config file holds at `key`, or `None` when it sets
    /// nothing there. A key this build does not read is refused.
    async fn config_get(&self, key: &str) -> Result<Option<serde_json::Value>>;
    /// Set `key` in the user config to `value`: JSON when it parses as JSON,
    /// otherwise the text itself as a string.
    async fn config_set(&self, key: &str, value: &str) -> Result<ConfigChange>;
    /// Remove `key` from the user config, validated like
    /// [`ConfigAdmin::config_set`].
    async fn config_unset(&self, key: &str) -> Result<ConfigChange>;
    /// [`ConfigAdmin::config_set`] for a running session, so that turning a
    /// plugin off through `<id>.disabled` is refused for what this session is
    /// using, as [`PluginAdmin::set_plugin_enabled_for_session`] refuses it.
    async fn config_set_for_session(
        &self,
        session: &Arc<dyn SessionHandle>,
        key: &str,
        value: &str,
    ) -> Result<ConfigChange>;
    /// [`ConfigAdmin::config_unset`] for a running session; see
    /// [`ConfigAdmin::config_set_for_session`].
    async fn config_unset_for_session(
        &self,
        session: &Arc<dyn SessionHandle>,
        key: &str,
    ) -> Result<ConfigChange>;
    /// What `rule` would change in the config of the project that the session is in, or
    /// `None` when a rule for the same commands is as strict. Nothing is written. The
    /// default refuses, for a host that writes no project's config.
    async fn draft_project_rule(
        &self,
        session: &Arc<dyn SessionHandle>,
        rule: &StricterRule,
    ) -> Result<Option<ConfigDraft>> {
        let _ = (session, rule);
        Err(no_project_rules())
    }
    /// Write `rule` when it changes exactly what `draft` says, and say whether it did. The
    /// project has to be trusted as it is, and stays so.
    ///
    /// Only for a person who has read the draft. Refused for a command that the model ran.
    async fn add_project_rule(
        &self,
        session: &Arc<dyn SessionHandle>,
        rule: &StricterRule,
        draft: &ConfigDraft,
    ) -> Result<bool> {
        let _ = (session, rule, draft);
        Err(no_project_rules())
    }
    /// What `hook` would change in the config of the project that the session is in, or `None`
    /// when it is there. Nothing is written. The default refuses, for a host that writes no
    /// project's config.
    async fn draft_project_hook(
        &self,
        session: &Arc<dyn SessionHandle>,
        hook: &crate::CommandHook,
    ) -> Result<Option<ConfigDraft>> {
        let _ = (session, hook);
        Err(no_project_rules())
    }
    /// Write `hook` as [`ConfigAdmin::add_project_rule`] writes a rule: when it changes exactly
    /// what `draft` says, in a project that is trusted as it is and stays so, and only for a
    /// person who has read the draft.
    async fn add_project_hook(
        &self,
        session: &Arc<dyn SessionHandle>,
        hook: &crate::CommandHook,
        draft: &ConfigDraft,
    ) -> Result<bool> {
        let _ = (session, hook, draft);
        Err(no_project_rules())
    }
    /// Change an agent definition or the `SKILL.md` of a skill, in the project that the session
    /// is in, from `old`, where `None` is no file, to `new`. Says whether it still was as `old` says. The project
    /// has to be trusted as it is, and stays so.
    ///
    /// Only for a person who has read the change. Refused for a command that the model ran, and
    /// for any other file. The default refuses, for a host that writes no project's files.
    async fn write_project_part(
        &self,
        session: &Arc<dyn SessionHandle>,
        file: &Path,
        old: Option<&str>,
        new: &str,
    ) -> Result<bool> {
        let _ = (session, file, old, new);
        Err(Error::Invalid(
            "this host writes no agent definitions and skills of a project".to_owned(),
        ))
    }
}

fn no_project_rules() -> Error {
    Error::Invalid("this host writes no project's config".to_owned())
}

#[async_trait]
pub trait WorktreeAdmin: Send + Sync + 'static {
    /// Remove a worktree this manager created.
    ///
    /// A worktree a live session holds and one another tool created are refused.
    /// Without `force`, so is one with uncommitted changes; with it they are
    /// deleted with the checkout, which only a person who was shown them may
    /// ask for. The branch it had checked out is deleted only when git agrees it
    /// is merged, whatever `force` says.
    async fn remove_worktree(&self, path: &Path, force: bool) -> Result<WorktreeRemoved>;
}

#[cfg(test)]
mod tests;
