//! The surfaces a person looks at, and the slash commands they type into one.
//!
//! A frontend owns the terminal (or whatever else shows a conversation) and drives
//! the session it was handed. A slash command runs inside that frontend, so it is
//! given [`FrontendServices`] to print, ask, and switch sessions through, and it is
//! written once for every frontend rather than once per surface.

use std::borrow::Cow;
use std::fmt;
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::attachment::Attachment;
use crate::browser::{Browser, BrowserCell, BrowserSheets, BrowserSource, Sheet};
use crate::browsing::BrowserLink;
use crate::changes::{ChangeStatus, ChangedFile, FileDiff, LineCounts};
use crate::described::ProgramLink;
use crate::diagram::Diagram;
use crate::dictation::Dictation;
use crate::given::GivenServers;
use crate::import::{ImportAdmin, ImportReport};
use crate::library::SessionLibrary;
use crate::manager::{
    ConfigAdmin, PluginAdmin, Presentation, ResumeTarget, SessionControl, SessionSurfaces,
    Sessions, WorktreeAdmin, WorktreeChoice,
};
use crate::page_actions::OpenPage;
use crate::protocol::GithubState;
use crate::protocol::{
    NoticeKind, PermissionMode, PickItem, QuestionReview, ReasoningEffort, SessionId,
};
use crate::providers::ProviderAdmin;
use crate::session::SessionHandle;
use crate::snippet::SnippetReader;
use crate::status::StatusContribution;
use crate::storage::StorageAdmin;
use crate::theme::{Role, Theme};
use crate::update::UpdateAdmin;
use crate::warning::Warning;

/// The session a slash command asks the surface to show next.
///
/// It names the session rather than carrying one, so a command asks the same way
/// whether the sessions are opened in its own process or by another.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum SwitchTo {
    /// A session that is already stored.
    Stored(StoredSession),
    /// A session that does not exist yet.
    New(NewSession),
    /// One that does not exist yet and works on a task in the background. The surface goes on
    /// showing what it shows, and says when that session needs the person.
    Aside(AsideSession),
}

/// A session that starts to work with nobody looking at it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct AsideSession {
    pub session: NewSession,
    /// Its first message.
    pub task: String,
}

impl AsideSession {
    #[must_use]
    pub fn new(session: NewSession, task: impl Into<String>) -> Self {
        Self {
            session,
            task: task.into(),
        }
    }
}

/// Which stored session a command asks for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct StoredSession {
    /// Its id, or a prefix long enough to name it alone, resolved where the
    /// surface runs.
    pub id: String,
}

impl StoredSession {
    /// The stored session `id` names.
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        Self { id: id.into() }
    }
}

/// What a command wants a session it asks for to be.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct NewSession {
    /// The directory it works in; `None` is the manager's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
    /// Whether it gets a worktree of its own.
    #[serde(default)]
    pub worktree: WorktreeChoice,
    /// What a plugin opens it for, in a word that the plugin chose. It has the
    /// [commands for that](crate::Command::purpose), which no other session has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    /// Whether it may not write to its project, where the sandbox can hold it to that.
    /// Elsewhere it is a session like any other.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    /// The one command that its model can run, such as `mcp-jira`. It has no other, no
    /// program, and nothing that plugins add to a session, and the owner is asked before each
    /// call that does more than read, whatever their permissions say. A resume keeps it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub only_command: Option<String>,
    /// The session whose `/handoff` wrote its first message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handed_off_from: Option<SessionId>,
    /// The model it starts on, as `provider/model`, and otherwise the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// The permission mode it starts in. A session that can't have it isn't opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<PermissionMode>,
    /// What is sent to it once it is shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub first: Option<FirstMessage>,
}

/// The first message of a session that a command opens.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FirstMessage {
    pub text: String,
    /// The part of it that the owner wrote. The rest is not taken for their word.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub typed: String,
}

impl FirstMessage {
    #[must_use]
    pub fn new(text: impl Into<String>, typed: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            typed: typed.into(),
        }
    }
}

impl NewSession {
    with_fields!(
        with_handed_off_from => handed_off_from: Option<SessionId>,
        with_model => model: Option<String>,
        with_effort => effort: Option<String>,
        with_mode => mode: Option<PermissionMode>,
        with_first => first: Option<FirstMessage>,
    );

    /// The same session, working in `cwd`.
    #[must_use]
    pub fn with_cwd(mut self, cwd: impl Into<PathBuf>) -> Self {
        self.cwd = Some(cwd.into());
        self
    }

    /// The same session, in a new worktree created now, named `name` or at random.
    #[must_use]
    pub fn with_worktree(mut self, name: Option<String>) -> Self {
        self.worktree = WorktreeChoice::New(name);
        self
    }

    /// The same session, opened for `purpose`.
    #[must_use]
    pub fn with_purpose(mut self, purpose: impl Into<String>) -> Self {
        self.purpose = Some(purpose.into());
        self
    }

    /// The same session, which only reads where that can be enforced.
    #[must_use]
    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// The same session, whose model can run `command` and nothing else.
    #[must_use]
    pub fn with_only_command(mut self, command: impl Into<String>) -> Self {
        self.only_command = Some(command.into());
        self
    }

    /// The same session, working in the directory itself.
    #[must_use]
    pub fn without_worktree(mut self) -> Self {
        self.worktree = WorktreeChoice::Off;
        self
    }
}

/// The session [`FrontendServices::switch_to`] opened.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Switched {
    pub id: SessionId,
    /// Where it works, when the session says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<PathBuf>,
}

impl Switched {
    /// The session `id`, with nothing said about where it works.
    #[must_use]
    pub fn new(id: SessionId) -> Self {
        Self { id, cwd: None }
    }

    #[must_use]
    pub fn with_cwd(mut self, cwd: Option<PathBuf>) -> Self {
        self.cwd = cwd;
        self
    }
}

/// What a frontend is asked to start on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct FrontendStart {
    /// The session to bring back rather than start, when the command line named one.
    pub resume: Option<ResumeTarget>,
    /// The model to start on, in the `provider/model` form config uses.
    pub model: Option<String>,
    /// The reasoning effort to start at, when the command line named one.
    pub effort: Option<ReasoningEffort>,
    /// Whether a new session gets a worktree of its own. A resume keeps the
    /// directory the session was started in.
    pub worktree: WorktreeChoice,
    /// A task to send as the session's first turn.
    pub task: Option<String>,
    /// A line to submit as if the person had typed it, once the session is open: a
    /// surface with commands of its own runs one that names a command.
    pub prompt: Option<String>,
    /// How the surface presents a session, as the person set it. A project can set some
    /// of it too, which comes with the answer to
    /// [`SessionControl::startup`](crate::SessionControl::startup).
    pub presentation: Presentation,
    /// The colours a surface draws in. User-only, so it is the same in every
    /// workspace and is read once, when the process starts.
    pub theme: Theme,
    /// Files to put in the prompt field, for the person to send with a message.
    pub attachments: Vec<Attachment>,
    /// A line about this start that stays on screen for as long as the surface is open.
    pub notice: Option<String>,
    /// What happened since the last start, as pieces of one line that goes away with the
    /// first line that is sent.
    pub news: Vec<BrowserCell>,
    /// Whether to let the person choose among the sessions of
    /// [`FrontendHost::library`] rather than open one. Until they have, there is no session,
    /// and leaving opens none. A host sets it only when it has a library, and with nothing
    /// that is about one session.
    pub sessions: bool,
    /// Whether to set up a provider when there is none, and to end after that without a
    /// session.
    pub setup: bool,
    /// What to bring from other tools, to end after that without a session.
    pub import: Option<ImportFrom>,
    /// The machine that the sessions work on, when it is not this one.
    pub machine: Option<Machine>,
}

/// Which tools a setup is brought from.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ImportFrom {
    /// Every one there is.
    All,
    /// The one that this word of [`IMPORT_TOOLS`](crate::IMPORT_TOOLS) names.
    Tool(String),
}

impl ImportFrom {
    /// The word of the one tool, when it is one.
    #[must_use]
    pub fn only(&self) -> Option<&str> {
        match self {
            Self::All => None,
            Self::Tool(tool) => Some(tool),
        }
    }
}

/// Another machine, whose sessions a frontend shows. No path that such a session names is one
/// of this machine, so the frontend reads none of them here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Machine {
    /// What the person calls it, as they typed it.
    pub name: String,
    /// The home folder there, which `~` stands for.
    pub home: Option<PathBuf>,
    /// What may never be attached to a message of the files of this machine, which no session
    /// there can say.
    pub read_denied: Vec<PathBuf>,
}

impl Machine {
    /// The machine that the person calls `name`.
    #[must_use]
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_home => home: Option<PathBuf>,
        with_read_denied => read_denied: Vec<PathBuf>,
    );

    /// The command that opens the session `id` of this machine again.
    #[must_use]
    pub fn comes_back(&self, id: &SessionId) -> String {
        format!("servo --on {} -r {id}", self.name)
    }
}

impl FrontendStart {
    with_fields!(
        with_resume => resume: Option<ResumeTarget>,
        with_model => model: Option<String>,
        with_effort => effort: Option<ReasoningEffort>,
        with_worktree => worktree: WorktreeChoice,
        with_task => task: Option<String>,
        with_prompt => prompt: Option<String>,
        with_presentation => presentation: Presentation,
        with_theme => theme: Theme,
        with_attachments => attachments: Vec<Attachment>,
        with_notice => notice: Option<String>,
        with_news => news: Vec<BrowserCell>,
        with_sessions => sessions: bool,
        with_setup => setup: bool,
        with_import => import: Option<ImportFrom>,
        with_machine => machine: Option<Machine>,
    );
}

/// What a line sent while a turn is running does: join that turn, or wait for the
/// next one.
///
/// The surface's one setting for it. `Steer` is the default because a person who
/// types over a running turn is usually correcting it, and the words are worth
/// more to the model before the turn is over than after.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SubmitWhileRunning {
    /// Deliver it to the running turn ([`SessionHandle::steer`]).
    #[default]
    Steer,
    /// Hold it for the next turn ([`SessionHandle::send`]).
    Queue,
}

impl SubmitWhileRunning {
    /// Every mode.
    pub const ALL: [Self; 2] = [Self::Steer, Self::Queue];

    /// The mode a config value names, or `None` when it names no mode.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.as_str() == name)
    }

    /// The name config and an error message spell this mode with.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Steer => "steer",
            Self::Queue => "queue",
        }
    }

    /// The other mode, which is what the alternate submit key does.
    #[must_use]
    pub fn inverse(self) -> Self {
        match self {
            Self::Steer => Self::Queue,
            Self::Queue => Self::Steer,
        }
    }
}

impl fmt::Display for SubmitWhileRunning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How keys edit the line in the prompt field.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum EditingMode {
    /// A plain character is always text.
    #[default]
    Default,
    /// Vim-style modes: a plain character is text in INSERT and a command in NORMAL.
    Vim,
}

impl EditingMode {
    /// Every mode.
    pub const ALL: [Self; 2] = [Self::Default, Self::Vim];

    /// The mode a config value names, or `None` when it names no mode.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.as_str() == name)
    }

    /// The name config and an error message spell this mode with.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Vim => "vim",
        }
    }
}

impl fmt::Display for EditingMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How the terminal names the keys it teaches.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum KeyNames {
    /// The way the keyboards of the platform have it: symbols on a Mac, else words.
    #[default]
    Auto,
    /// Modifiers as Apple's symbols, such as `⌃O`. A key held with Shift stays in words.
    Symbols,
    /// Modifiers in words, such as `Ctrl+Shift+Up`.
    Words,
}

impl KeyNames {
    /// Every way.
    pub const ALL: [Self; 3] = [Self::Auto, Self::Symbols, Self::Words];

    /// The way a config value names, or `None` when it names none.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|names| names.as_str() == name)
    }

    /// The name config and an error message spell it with.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Symbols => "symbols",
            Self::Words => "words",
        }
    }
}

/// The lights that go around the border of the terminal's prompt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum PromptLights {
    /// A plain border.
    None,
    /// Two lights of one color, with a trail of the same while a turn runs.
    #[default]
    Monotone,
    /// The same lights, with a trail in the colors of the rainbow.
    Rainbow,
}

impl PromptLights {
    /// Every kind.
    pub const ALL: [Self; 3] = [Self::None, Self::Monotone, Self::Rainbow];

    /// The kind a config value names, or `None` when it names none.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.as_str() == name)
    }

    /// The name config and an error message spell it with.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Monotone => "monotone",
            Self::Rainbow => "rainbow",
        }
    }
}

/// What an empty conversation has behind it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Logo {
    /// The mark, swaying and turning.
    #[default]
    Moving,
    /// The mark in one pose.
    Still,
    /// Nothing.
    Off,
}

impl Logo {
    /// Every way.
    pub const ALL: [Self; 3] = [Self::Moving, Self::Still, Self::Off];

    /// The way a config value names, or `None` when it names none.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|logo| logo.as_str() == name)
    }

    /// The name config and an error message spell it with.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Moving => "moving",
            Self::Still => "still",
            Self::Off => "off",
        }
    }
}

/// How much of a session's working the terminal surface shows.
///
/// `Full` draws every block on its own. `Condensed` folds contiguous pure
/// thinking and running commands into one summary row, leaving the newest
/// action on screen until the next one arrives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum TranscriptVerbosity {
    /// Every block is drawn on its own, as it always has been.
    Full,
    /// Contiguous thinking and command work folds into a summary row.
    #[default]
    Condensed,
}

impl TranscriptVerbosity {
    /// Every level, from the most complete to the most compact.
    pub const ALL: [Self; 2] = [Self::Full, Self::Condensed];

    /// The level a config value names, or `None` when it names no level.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|level| level.as_str() == name)
    }

    /// The name config and an error message spell this level with.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Condensed => "condensed",
        }
    }
}

impl fmt::Display for TranscriptVerbosity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How much of a thought the terminal surface shows while the model has it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ThinkingVerbosity {
    /// The start of its newest line, on one row.
    #[default]
    Line,
    /// All of it as it arrives, in a block of limited height.
    Block,
}

impl ThinkingVerbosity {
    /// Every level, from the most compact to the most complete.
    pub const ALL: [Self; 2] = [Self::Line, Self::Block];

    /// The level a config value names, or `None` when it names no level.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|level| level.as_str() == name)
    }

    /// The name config and an error message spell this level with.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Line => "line",
            Self::Block => "block",
        }
    }
}

impl fmt::Display for ThinkingVerbosity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// How much of a command a surface shows by default.
///
/// A command is evidence in two parts — what the agent said it was doing and what
/// it actually ran — and a third a reader opts into: what came back. The level is
/// one setting for every surface, so the terminal and the streamed log agree about
/// how much of the transcript is the record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CommandLevel {
    /// What the agent said it was doing, and nothing under it.
    Description,
    /// The description and the command that was run.
    #[default]
    Command,
    /// Both, and the output beneath them.
    Output,
}

impl CommandLevel {
    /// Every level, from the calmest to the most complete.
    pub const ALL: [Self; 3] = [Self::Description, Self::Command, Self::Output];

    /// The level a config value or a flag names, or `None` when it names no level.
    #[must_use]
    pub fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|level| level.as_str() == name)
    }

    /// The name config, the flags, and an error message spell this level with.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Description => "description",
            Self::Command => "command",
            Self::Output => "output",
        }
    }
}

impl fmt::Display for CommandLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Where a prompt adornment sits around the input field.
///
/// The two rows adjacent to the prompt are the slots: above it and below it,
/// each with a left edge and a right edge. A frontend draws every adornment for
/// its slot, separated by at least one cell. Within a slot, lower
/// [`order`](PromptAdornment::order) draws to the left of higher orders, and a
/// right-edge group is aligned against its edge. A frontend may shed right-edge
/// adornments on a narrow terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum PromptAdornmentSlot {
    /// Above the prompt, against the left edge, after any activity readout.
    AboveLeft,
    /// Above the prompt, against the right edge, before the total clock.
    AboveRight,
    /// Below the prompt, against the left edge.
    BelowLeft,
    /// Below the prompt, against the right edge.
    BelowRight,
}

impl PromptAdornmentSlot {
    /// Every slot.
    pub const ALL: [Self; 4] = [
        Self::AboveLeft,
        Self::AboveRight,
        Self::BelowLeft,
        Self::BelowRight,
    ];

    /// The name a listing or error spells this slot with.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AboveLeft => "above-left",
            Self::AboveRight => "above-right",
            Self::BelowLeft => "below-left",
            Self::BelowRight => "below-right",
        }
    }
}

impl fmt::Display for PromptAdornmentSlot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One styled span of a prompt adornment.
///
/// Text is a single line of printable characters. A surface may flatten control
/// characters to spaces so an adornment cannot draw outside the row it was given.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PromptAdornmentSpan {
    /// What the span says.
    pub text: String,
    /// The semantic palette role it is drawn in.
    pub role: Role,
    /// The `https` address it leads to, for a surface that can open one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// Whether it begins one of several things that the adornment lists. A surface that
    /// lacks the room for all of them can leave out the last ones and say how many.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub item: bool,
    /// Whether it is the sign of something that goes on. A surface that has one draws its
    /// own turning sign in place of the text.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub turning: bool,
}

impl PromptAdornmentSpan {
    /// A span saying `text` in `role`.
    #[must_use]
    pub fn new(text: impl Into<String>, role: Role) -> Self {
        Self {
            text: text.into(),
            role,
            link: None,
            item: false,
            turning: false,
        }
    }

    with_fields!(
        with_link => link: Option<String>,
        with_item => item: bool,
        with_turning => turning: bool,
    );
}

/// The live state a prompt adornment renders from.
///
/// It is read once per frame and handed to every adornment that asks to be
/// drawn. An adornment's rendering must be a pure function of this state: the
/// same environment renders the same spans, and nothing changes just because a
/// surface drew a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PromptAdornmentEnv<'a> {
    /// The workspace the session runs in.
    pub cwd: &'a str,
    /// The model the session is on.
    pub model: &'a str,
    /// The reasoning effort in effect, when one is set.
    pub effort: Option<&'a str>,
    /// Whether the session is doing work right now.
    pub busy: bool,
    /// How long the current turn has been running, when one is running.
    pub turn_ms: Option<u64>,
    /// How many background jobs are still running for this session.
    pub background_jobs: usize,
    /// How many agents below this session are queued or working.
    pub agents: usize,
    /// The workflow that is running for this session, when one is.
    pub workflow: Option<&'a crate::protocol::RunningWorkflow>,
    /// The surface's animation tick, advancing while a surface redraws.
    pub tick: u64,
}

impl<'a> PromptAdornmentEnv<'a> {
    /// An idle frame with no effort level, no background jobs, and no agents.
    #[must_use]
    pub fn new(cwd: &'a str, model: &'a str) -> Self {
        Self {
            cwd,
            model,
            effort: None,
            busy: false,
            turn_ms: None,
            background_jobs: 0,
            agents: 0,
            workflow: None,
            tick: 0,
        }
    }

    with_fields!(
        with_effort => effort: Option<&'a str>,
        with_busy => busy: bool,
        with_turn_ms => turn_ms: Option<u64>,
        with_background_jobs => background_jobs: usize,
        with_agents => agents: usize,
        with_workflow => workflow: Option<&'a crate::protocol::RunningWorkflow>,
        with_tick => tick: u64,
    );
}

/// One item a plugin draws around the prompt input, such as a background-job
/// indicator or a worktree badge.
///
/// An adornment declares one [`PromptAdornmentSlot`] and renders zero or more
/// spans there. Within a slot, lower [`order`](PromptAdornment::order) draws
/// first, to the left of higher orders; ties keep plugin registration order.
/// A surface may shed the turn clock and then whole right-edge adornments on a
/// narrow terminal, so the core state of the prompt never depends on one fitting.
pub trait PromptAdornment: Send + Sync {
    /// The adornment's name inside its plugin, e.g. `background-jobs`.
    fn id(&self) -> &str;

    /// The slot the adornment asks to occupy.
    fn slot(&self) -> PromptAdornmentSlot;

    /// Lower draws first, to the left of higher orders within its slot.
    /// Defaults to `0`.
    fn order(&self) -> i32 {
        0
    }

    /// A surface shows `session`, which it says every now and then for as long as it does.
    ///
    /// For an adornment that has to look something up, which it does apart from this: a
    /// surface waits for the answer. Does nothing by default.
    fn shown(&self, session: &dyn crate::SessionOps) {
        let _ = session;
    }

    /// The spans to draw, or `None` to draw nothing in this state.
    ///
    /// One call is one visual piece: the spans are drawn together with no gap
    /// between them, while separate adornments are separated by at least one
    /// cell. Returning `Some(vec![])` is treated the same as `None`.
    fn render(&self, env: &PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>>;

    /// What waits for the owner in the session that is shown. A surface says so under the
    /// prompt, with a key that opens it. Nothing by default.
    fn waits(&self) -> Option<Waiting> {
        None
    }
}

/// Something that waits for the owner until they open it, as a [`PromptAdornment`] says.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Waiting {
    /// What waits, such as `A plan waits for your answer`.
    pub says: String,
    /// What the key that opens it does, in a word.
    pub verb: String,
    /// The line that opens it, such as `/plan`.
    pub opens: String,
}

impl Waiting {
    #[must_use]
    pub fn new(says: impl Into<String>, verb: impl Into<String>, opens: impl Into<String>) -> Self {
        Self {
            says: says.into(),
            verb: verb.into(),
            opens: opens.into(),
        }
    }
}

/// The session lifecycle and optional capabilities a host hands a frontend.
#[derive(Clone)]
pub struct FrontendHost {
    sessions: Arc<dyn Sessions>,
    control: Option<Arc<dyn SessionControl>>,
    surfaces: Option<Arc<dyn SessionSurfaces>>,
    config: Option<Arc<dyn ConfigAdmin>>,
    plugins: Option<Arc<dyn PluginAdmin>>,
    worktrees: Option<Arc<dyn WorktreeAdmin>>,
    library: Option<Arc<dyn SessionLibrary>>,
    storage: Option<Arc<dyn StorageAdmin>>,
    providers: Option<Arc<dyn ProviderAdmin>>,
    imports: Option<Arc<dyn ImportAdmin>>,
    given_servers: Option<GivenServers>,
    browser: Option<BrowserLink>,
    program: Option<ProgramLink>,
    updates: Option<Arc<dyn UpdateAdmin>>,
}

impl fmt::Debug for FrontendHost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrontendHost")
            .field("control", &self.control.is_some())
            .field("surfaces", &self.surfaces.is_some())
            .field("config", &self.config.is_some())
            .field("plugins", &self.plugins.is_some())
            .field("worktrees", &self.worktrees.is_some())
            .field("library", &self.library.is_some())
            .field("storage", &self.storage.is_some())
            .field("providers", &self.providers.is_some())
            .field("imports", &self.imports.is_some())
            .field("given_servers", &self.given_servers.is_some())
            .field("browser", &self.browser.is_some())
            .field("program", &self.program.is_some())
            .field("updates", &self.updates.is_some())
            .finish_non_exhaustive()
    }
}

impl FrontendHost {
    /// A host with session lifecycle and no optional capabilities.
    #[must_use]
    pub fn new(sessions: Arc<dyn Sessions>) -> Self {
        Self {
            sessions,
            control: None,
            surfaces: None,
            config: None,
            plugins: None,
            worktrees: None,
            library: None,
            storage: None,
            providers: None,
            imports: None,
            given_servers: None,
            browser: None,
            program: None,
            updates: None,
        }
    }

    /// Add the lifecycle hooks startup and worktree placement need.
    #[must_use]
    pub fn with_control(mut self, control: Arc<dyn SessionControl>) -> Self {
        self.control = Some(control);
        self
    }

    /// Add the surface data a frontend reads back about a workspace or session.
    #[must_use]
    pub fn with_surfaces(mut self, surfaces: Arc<dyn SessionSurfaces>) -> Self {
        self.surfaces = Some(surfaces);
        self
    }

    /// Add config and theme administration.
    #[must_use]
    pub fn with_config(mut self, config: Arc<dyn ConfigAdmin>) -> Self {
        self.config = Some(config);
        self
    }

    /// Add the MCP servers that clients give the sessions, which their plugins are built with.
    #[must_use]
    pub fn with_given_servers(mut self, given: GivenServers) -> Self {
        self.given_servers = Some(given);
        self
    }

    /// Add the browser that a client can offer the sessions.
    #[must_use]
    pub fn with_browser(mut self, browser: BrowserLink) -> Self {
        self.browser = Some(browser);
        self
    }

    /// The browser that a client can offer the sessions, when the host takes one.
    #[must_use]
    pub fn browser(&self) -> Option<&BrowserLink> {
        self.browser.as_ref()
    }

    /// Add the way to the program whose agent the sessions are.
    #[must_use]
    pub fn with_program(mut self, program: ProgramLink) -> Self {
        self.program = Some(program);
        self
    }

    /// The way to the program whose agent the sessions are, when they are one.
    #[must_use]
    pub fn program(&self) -> Option<&ProgramLink> {
        self.program.as_ref()
    }

    /// Add what sets providers up.
    #[must_use]
    pub fn with_providers(mut self, providers: Arc<dyn ProviderAdmin>) -> Self {
        self.providers = Some(providers);
        self
    }

    /// What sets providers up, when the host can.
    #[must_use]
    pub fn providers(&self) -> Option<Arc<dyn ProviderAdmin>> {
        self.providers.clone()
    }

    /// Add what finds the setups of other tools.
    #[must_use]
    pub fn with_imports(mut self, imports: Arc<dyn ImportAdmin>) -> Self {
        self.imports = Some(imports);
        self
    }

    /// What finds the setups of other tools, when the host can.
    #[must_use]
    pub fn imports(&self) -> Option<Arc<dyn ImportAdmin>> {
        self.imports.clone()
    }

    /// The servers that clients give the sessions, when the host takes any.
    #[must_use]
    pub fn given_servers(&self) -> Option<&GivenServers> {
        self.given_servers.as_ref()
    }

    /// Add plugin administration.
    #[must_use]
    pub fn with_plugins(mut self, plugins: Arc<dyn PluginAdmin>) -> Self {
        self.plugins = Some(plugins);
        self
    }

    /// Add worktree administration.
    #[must_use]
    pub fn with_worktrees(mut self, worktrees: Arc<dyn WorktreeAdmin>) -> Self {
        self.worktrees = Some(worktrees);
        self
    }

    /// Add the list of every session there is, whichever process has it.
    #[must_use]
    pub fn with_library(mut self, library: Arc<dyn SessionLibrary>) -> Self {
        self.library = Some(library);
        self
    }

    /// Add what shows and trims the space that stored sessions take.
    #[must_use]
    pub fn with_storage(mut self, storage: Arc<dyn StorageAdmin>) -> Self {
        self.storage = Some(storage);
        self
    }

    /// Add what replaces the program with a newer one.
    #[must_use]
    pub fn with_updates(mut self, updates: Arc<dyn UpdateAdmin>) -> Self {
        self.updates = Some(updates);
        self
    }

    /// The session lifecycle.
    #[must_use]
    pub fn sessions(&self) -> Arc<dyn Sessions> {
        Arc::clone(&self.sessions)
    }

    /// The optional lifecycle hooks, when this host has them.
    #[must_use]
    pub fn control(&self) -> Option<Arc<dyn SessionControl>> {
        self.control.clone()
    }

    /// The optional surface data, when this host has it.
    #[must_use]
    pub fn surfaces(&self) -> Option<Arc<dyn SessionSurfaces>> {
        self.surfaces.clone()
    }

    /// Config and theme administration, when this host has it.
    #[must_use]
    pub fn config(&self) -> Option<Arc<dyn ConfigAdmin>> {
        self.config.clone()
    }

    /// Plugin administration, when this host has it.
    #[must_use]
    pub fn plugins(&self) -> Option<Arc<dyn PluginAdmin>> {
        self.plugins.clone()
    }

    /// Worktree administration, when this host has it.
    #[must_use]
    pub fn worktrees(&self) -> Option<Arc<dyn WorktreeAdmin>> {
        self.worktrees.clone()
    }

    /// Every session there is, when this host opens each in a process of its own.
    #[must_use]
    pub fn library(&self) -> Option<Arc<dyn SessionLibrary>> {
        self.library.clone()
    }

    /// What shows and trims the space that stored sessions take, when this host has it.
    #[must_use]
    pub fn storage(&self) -> Option<Arc<dyn StorageAdmin>> {
        self.storage.clone()
    }

    /// What replaces the program with a newer one, when this host has it.
    #[must_use]
    pub fn updates(&self) -> Option<Arc<dyn UpdateAdmin>> {
        self.updates.clone()
    }
}

/// A surface that shows a session and takes input for it.
#[async_trait]
pub trait Frontend: Send + Sync + 'static {
    /// The id the build's plugin list, config, and `servo plugin ls` know it by.
    fn id(&self) -> &str;

    /// Take the slash commands the build registered.
    ///
    /// Called once, before [`run`](Frontend::run), with every command the enabled
    /// plugins contributed under the person's own config, so a surface has a menu while
    /// it waits for [`SessionControl::startup`](crate::SessionControl::startup), whose
    /// answer replaces them. Registration stays the one place a command is
    /// declared, so uniqueness and `/help` read the same list whichever surface is
    /// showing it. A surface that never runs `/name` lines can ignore this, which
    /// is why it has a body here.
    fn install(&self, commands: Vec<Arc<SlashCommandEntry>>) {
        let _ = commands;
    }

    /// Take the prompt adornments the build registered.
    ///
    /// Called once, before [`run`](Frontend::run), alongside
    /// [`install`](Frontend::install). A surface with no prompt can ignore this.
    fn install_prompt_adornments(&self, adornments: Vec<Arc<dyn PromptAdornment>>) {
        let _ = adornments;
    }

    /// Take what knows a kind of text in a block of code, as the build registered it.
    ///
    /// Called once, before [`run`](Frontend::run), alongside [`install`](Self::install). It
    /// goes by the text alone, so it is the same for every session. A surface that draws no
    /// code can ignore this.
    fn install_snippet_readers(&self, readers: Vec<Arc<dyn SnippetReader>>) {
        let _ = readers;
    }

    /// Take the live statuses the build registered.
    ///
    /// Called once, before [`run`](Frontend::run), alongside [`install`](Self::install).
    /// The surface polls each status while drawing and shows the first non-empty one,
    /// ordered by plugin priority then registration order. A surface with no status
    /// row can ignore this.
    fn install_statuses(&self, statuses: Vec<Arc<dyn StatusContribution>>) {
        let _ = statuses;
    }

    /// Take the sources of spoken text the build registered, at most one.
    ///
    /// Called once, before [`run`](Frontend::run), alongside [`install`](Self::install).
    /// A surface with no prompt field to write in can ignore this.
    fn install_dictations(&self, dictations: Vec<Arc<dyn Dictation>>) {
        let _ = dictations;
    }

    /// Run until the surface closes, and report the exit status.
    ///
    /// A frontend owns the process for the length of this call: it sets up its
    /// terminal, drives the session, and puts everything back before returning,
    /// including on a panic.
    async fn run(&self, host: FrontendHost, start: FrontendStart) -> Result<u8>;
}

/// Something to read or look through that a slash command asks the frontend to
/// show until the person closes it.
///
/// [`print`](FrontendServices::print) adds to the conversation and
/// [`pick`](FrontendServices::pick) offers a few rows to choose from. A page is for
/// what is neither: text too long for the conversation, or a table of more rows than
/// a choice has room for, looked at and left. Nothing on it is logged and nothing on
/// it reaches the model.
///
/// A frontend builds none of its own; a command builds one with [`Page::text`],
/// [`Page::parts`], [`Page::table`], [`Page::browser`], or [`Page::diagram`]. The struct is
/// `#[non_exhaustive]` so that a field added later does not stop a frontend from compiling.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Page {
    /// What the page is, drawn on its top edge.
    pub title: String,
    /// What it holds.
    pub content: PageContent,
}

impl Page {
    /// A page of text, drawn exactly as given.
    #[must_use]
    pub fn text(title: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            content: PageContent::Text(text.into()),
        }
    }

    /// A page of text in parts, drawn one under the other.
    #[must_use]
    pub fn parts(title: impl Into<String>, parts: Vec<PagePart>) -> Self {
        Self {
            title: title.into(),
            content: PageContent::Parts(parts),
        }
    }

    /// A page to look through `browser` in, whose rows `source` answers for.
    #[must_use]
    pub fn browser(title: impl Into<String>, browser: Browser, source: impl BrowserSource) -> Self {
        Self {
            title: title.into(),
            content: PageContent::Browser {
                browser,
                sheets: BrowserSheets::new(source),
            },
        }
    }

    /// A page that draws `diagram`.
    #[must_use]
    pub fn diagram(title: impl Into<String>, diagram: Diagram) -> Self {
        Self {
            title: title.into(),
            content: PageContent::Diagram(diagram),
        }
    }

    /// A page to read and write notes on.
    #[must_use]
    pub fn review(title: impl Into<String>, review: QuestionReview) -> Self {
        Self {
            title: title.into(),
            content: PageContent::Review(Box::new(review)),
        }
    }

    /// A page that is only there to [ask](crate::OpenPage::ask) on, over what is on screen.
    #[must_use]
    pub fn to_ask_on(title: impl Into<String>) -> Self {
        let bare = Browser::new(Vec::new(), Vec::new(), Vec::new()).with_bare(true);
        Self::browser(title, bare, Nothing)
    }

    /// The same with nothing of the screen behind it, for a question that has the whole page.
    #[must_use]
    pub fn empty(title: impl Into<String>) -> Self {
        let views = vec![crate::BrowserView::new("", Vec::new())];
        let empty = Browser::new(views, Vec::new(), Vec::new());
        Self::browser(title, empty, Nothing)
    }

    /// A page of rows under `columns`, one line each.
    #[must_use]
    pub fn table(
        title: impl Into<String>,
        columns: impl IntoIterator<Item = impl Into<String>>,
        rows: Vec<PageRow>,
    ) -> Self {
        Self {
            title: title.into(),
            content: PageContent::Table {
                columns: columns.into_iter().map(Into::into).collect(),
                rows,
            },
        }
    }
}

/// What a page shows that has no rows.
struct Nothing;

impl BrowserSource for Nothing {
    fn read(&self, _: usize, _: Sheet) -> Vec<PagePart> {
        Vec::new()
    }

    fn find(&self, _: &str) -> Vec<usize> {
        Vec::new()
    }
}

/// What a [`Page`] holds.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PageContent {
    /// Text drawn exactly as given: wrapped to the width, never cut, scrolled. It is
    /// not Markdown, so what a record says is what the person reads.
    Text(String),
    /// Text in parts, wrapped and scrolled as one, each beginning on a line of its
    /// own.
    Parts(Vec<PagePart>),
    /// Rows under column headings. The person moves through the rows and opens one
    /// that has a detail, which is shown as text and closed back to the table.
    Table {
        /// One heading per column.
        columns: Vec<String>,
        /// One line each, in the order given.
        rows: Vec<PageRow>,
    },
    /// Rows to look through in several views, with what is behind the chosen one beside
    /// them.
    Browser {
        browser: Browser,
        /// What is behind the rows.
        sheets: BrowserSheets,
    },
    /// Boxes with arrows between them, from left to right. The person goes from box to box,
    /// and the page scrolls in both directions.
    Diagram(Diagram),
    /// Something to read on the whole screen, in tabs, with a box for notes. What the owner
    /// sends arrives as a [`PageAct`](crate::PageAct) with its text, whose action is `send`,
    /// or `keep` for what the box had when they closed the page.
    Review(Box<QuestionReview>),
}

/// One part of a page of [`PageContent::Parts`], or of what is behind a row of a
/// [`PageContent::Browser`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "type", rename_all = "snake_case")]
#[non_exhaustive]
pub enum PagePart {
    /// What is being read, drawn exactly as given.
    Text {
        text: String,
        /// What the part is called, drawn at the right of its first line and again
        /// at the top while it is scrolled through.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        marker: Option<String>,
        /// The language that it is code in, such as `python`, for a surface that colors code.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
    },
    /// A file, with a number before each of its lines. The person can copy it.
    Source {
        text: String,
        /// The language that it is code in, such as `python`.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
        /// The line, counted from 1, that it is opened at.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        line: Option<usize>,
    },
    /// Words about what is being read, drawn dimmed so they are not taken for it.
    Note { text: String },
    /// A key of the terminal and what it does here, drawn as a note. A surface with buttons
    /// leaves it out.
    KeyHint { text: String },
    /// Markdown, drawn as a reply is.
    Markdown { text: String },
    /// Words of several colours, some of which can lead to an address.
    Spans { spans: Vec<PromptAdornmentSpan> },
    /// A line across the page.
    Rule,
    /// What the parts after it are about.
    Heading {
        text: String,
        /// What is said beside it, dimmed.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        note: Option<String>,
        #[serde(default = "prose")]
        tone: Role,
        /// How many lines came and went in what is under it, each in its own colour.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        counts: Option<LineCounts>,
    },
    /// One thing and what it is, its name in a column of its own.
    Field {
        name: String,
        value: String,
        #[serde(default = "prose")]
        tone: Role,
    },
    /// A command line, drawn as one the agent runs.
    Command { text: String },
    /// What a command printed, dimmed so that it stands apart from what is said of it.
    Output { text: String },
    /// The end of something that goes on elsewhere, in a dim box that has `title` in its edge.
    Preview { title: String, text: String },
    /// How much of a whole something is, or when it was.
    Bar {
        name: String,
        /// The filled stretches, each where it begins and how long it is, in thousandths
        /// of the width.
        fill: Vec<(u16, u16)>,
        value: String,
        tone: Role,
    },
    /// Words that lead to another row of the browser, to another sheet of this one, or to
    /// a sheet of another row.
    Link {
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        row: Option<usize>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sheet: Option<Sheet>,
    },
    /// One of several things on a line, which the person goes through and takes. The command
    /// is told of it with a [`PageAct`](crate::PageAct) of `action` and `id`.
    Entry {
        mark: BrowserCell,
        /// What it is called, in a column of its own, such as when it was.
        name: String,
        /// What there is to say of it. This gives way when there is no room.
        text: String,
        /// What is said at the right of the line, such as what it cost.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        value: String,
        action: String,
        id: String,
        /// What taking it does, in a word or two.
        label: String,
    },
    /// One record of the log, for a surface to lay out or to show as it is stored.
    Record {
        seq: u64,
        /// Its type, such as `tool.finished`.
        kind: String,
        /// When it was written, as a clock shows it.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        clock: String,
        /// The line the log holds for it, or nothing when it holds none.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        json: Option<String>,
    },
    /// Parts under a line of their own, which the person opens and closes.
    Fold {
        name: String,
        /// The start of what is inside, for while it is closed.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        preview: String,
        /// What is said at the right of the line, such as a size.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        size: String,
        /// Whether it is new, which is said beside its size.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        new: bool,
        /// Whether it starts open.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        open: bool,
        parts: Vec<PagePart>,
    },
    /// One changed file, on a line.
    File {
        /// Where it is, from the top of the checkout.
        path: String,
        status: ChangeStatus,
        /// What became of it, in words.
        #[serde(default, skip_serializing_if = "String::is_empty")]
        note: String,
        /// Absent for a file that has no lines to count.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        counts: Option<LineCounts>,
    },
    /// How one file differs, drawn as `/diff` draws it.
    Diff {
        /// The file, whose name says which language to colour it as.
        path: String,
        diff: FileDiff,
        /// What `changes.file` takes, in a set of its own, for a surface that shows more of
        /// the unchanged lines. Absent where the session cannot compare the file again.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<Box<ChangedFile>>,
    },
}

fn prose() -> Role {
    Role::Prose
}

impl PagePart {
    /// Text with no marker.
    #[must_use]
    pub fn text(text: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            marker: None,
            language: None,
        }
    }

    /// Code in `language`, such as `python`.
    #[must_use]
    pub fn code(text: impl Into<String>, language: impl Into<String>) -> Self {
        Self::Text {
            text: text.into(),
            marker: None,
            language: Some(language.into()),
        }
    }

    #[must_use]
    pub fn note(text: impl Into<String>) -> Self {
        Self::Note { text: text.into() }
    }

    #[must_use]
    pub fn key_hint(text: impl Into<String>) -> Self {
        Self::KeyHint { text: text.into() }
    }

    #[must_use]
    pub fn markdown(text: impl Into<String>) -> Self {
        Self::Markdown { text: text.into() }
    }

    /// A heading that says nothing by its tone. A surface draws it apart from the text under
    /// it.
    #[must_use]
    pub fn heading(text: impl Into<String>) -> Self {
        Self::Heading {
            text: text.into(),
            note: None,
            tone: Role::Prose,
            counts: None,
        }
    }

    /// A heading that says `note` beside it, in `tone`.
    #[must_use]
    pub fn heading_with(text: impl Into<String>, note: impl Into<String>, tone: Role) -> Self {
        Self::Heading {
            text: text.into(),
            note: Some(note.into()),
            tone,
            counts: None,
        }
    }

    /// A heading of files that gained and lost lines.
    #[must_use]
    pub fn heading_of(text: impl Into<String>, counts: LineCounts) -> Self {
        Self::Heading {
            text: text.into(),
            note: None,
            tone: Role::Prose,
            counts: Some(counts),
        }
    }

    #[must_use]
    pub fn spans(spans: Vec<PromptAdornmentSpan>) -> Self {
        Self::Spans { spans }
    }

    #[must_use]
    pub fn field(name: impl Into<String>, value: impl Into<String>) -> Self {
        Self::Field {
            name: name.into(),
            value: value.into(),
            tone: Role::Prose,
        }
    }
}

/// What opening a [`PageRow`] shows, as text drawn exactly as given.
///
/// A detail is either text already in hand or a provider that produces it when the
/// person opens the row. A table of many rows should use [`lazy`](Self::lazy) for
/// details that are expensive to build or would hold every record at once; the
/// provider runs only when the detail is read, not when the row is built or drawn.
#[derive(Clone)]
pub struct PageDetail {
    source: Arc<DetailSource>,
}

enum DetailSource {
    Text(Arc<str>),
    Lazy(Arc<dyn Fn() -> String + Send + Sync>),
}

impl PageDetail {
    /// A detail whose text is already in hand.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            source: Arc::new(DetailSource::Text(Arc::from(text.into()))),
        }
    }

    /// A detail produced when it is read, which is when the person opens the row.
    #[must_use]
    pub fn lazy(provider: impl Fn() -> String + Send + Sync + 'static) -> Self {
        Self {
            source: Arc::new(DetailSource::Lazy(Arc::new(provider))),
        }
    }

    /// The detail's text. A lazy provider runs each time this is called, so a
    /// frontend showing the same open detail across frames should hold the result. It
    /// can block for as long as the provider needs, so a frontend calls it away from the
    /// thread that draws.
    #[must_use]
    pub fn text(&self) -> Cow<'_, str> {
        match &*self.source {
            DetailSource::Text(text) => Cow::Borrowed(text),
            DetailSource::Lazy(provider) => Cow::Owned(provider()),
        }
    }
}

impl fmt::Debug for PageDetail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &*self.source {
            DetailSource::Text(text) => f.debug_tuple("Text").field(text).finish(),
            DetailSource::Lazy(_) => f.write_str("Lazy"),
        }
    }
}

impl PartialEq for PageDetail {
    fn eq(&self, other: &Self) -> bool {
        if Arc::ptr_eq(&self.source, &other.source) {
            return true;
        }
        match (&*self.source, &*other.source) {
            (DetailSource::Text(left), DetailSource::Text(right)) => left == right,
            _ => false,
        }
    }
}

impl Eq for PageDetail {}

/// One row of a table page.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct PageRow {
    /// One cell per column, one line each. A row with fewer cells than the table has
    /// columns leaves the rest empty; extra cells are not drawn.
    pub cells: Vec<String>,
    /// What opening the row shows, as text drawn exactly as given. A row with none
    /// does nothing when it is opened.
    pub detail: Option<PageDetail>,
}

impl PageRow {
    /// A row of `cells` with nothing to open.
    #[must_use]
    pub fn new(cells: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            cells: cells.into_iter().map(Into::into).collect(),
            detail: None,
        }
    }

    /// The same row with text already in hand to open.
    #[must_use]
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(PageDetail::new(detail));
        self
    }

    /// The same row with a detail produced only when the person opens it.
    #[must_use]
    pub fn with_detail_lazy(
        mut self,
        provider: impl Fn() -> String + Send + Sync + 'static,
    ) -> Self {
        self.detail = Some(PageDetail::lazy(provider));
        self
    }
}

/// One way to finish what a person types: the arguments of a [`SlashCommand`], or the
/// name of a file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Completion {
    /// What replaces what was typed: everything after the command's name, or everything
    /// after the `@` of a file, the `#` of a number, or the `&` of a session.
    pub value: String,
    /// What the row shows, when the value is not what a person reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// What the row says about it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub detail: String,
    /// What it is, when it is not what the list is of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<CompletionKind>,
    /// How the issue or the pull request it names stands, for the color of its number.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<GithubState>,
}

/// What a [`Completion`] names among the files.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CompletionKind {
    /// An agent the session can start, by the name of its definition.
    Agent,
    /// An input that the command takes as `name=value`. The row shows the name with its `=`.
    Input,
    /// A file that is the value of an input. The row shows it with an `@`.
    File,
    /// Not a name, but that sessions of other projects match too. Its detail says how many.
    Elsewhere,
}

impl Completion {
    /// The row that shows `value` and says `detail` about it.
    #[must_use]
    pub fn new(value: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: None,
            detail: detail.into(),
            kind: None,
            state: None,
        }
    }

    with_fields!(
        with_kind => kind: Option<CompletionKind>,
        with_state => state: Option<GithubState>,
    );

    /// The same row showing `label` in place of its value.
    #[must_use]
    pub fn with_label(mut self, label: impl Into<String>) -> Self {
        self.label = Some(label.into());
        self
    }
}

/// The ways to finish what a person types, best first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Completions {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<Completion>,
    /// Whether the files or a server are still being read, so that asking again can find more.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reading: bool,
    /// Whether there is nothing here that could be named like that, so that no list opens.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub absent: bool,
    /// Why nobody can say what there is, for the list to show in place of rows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub problem: Option<String>,
}

impl Completions {
    #[must_use]
    pub fn new(rows: Vec<Completion>) -> Self {
        Self {
            rows,
            ..Self::default()
        }
    }

    with_fields!(
        with_reading => reading: bool,
        with_absent => absent: bool,
        with_problem => problem: Option<String>,
    );
}

/// What a [`SlashCommand`] does, in the words a surface shows while it runs.
///
/// It is data rather than a function, so that a surface in another process has the words
/// before the command begins. Each begins with a verb in its `-ing` form and names the thing:
///
/// ```
/// # use servo_agent_sdk::CommandActivity;
/// let jobs = CommandActivity::new("Opening background jobs")
///     .with_form("logs", "Reading the log")
///     .with_form("kill", "Stopping {}");
/// assert_eq!(jobs.of(""), "Opening background jobs");
/// assert_eq!(jobs.of("logs dev --tail 5"), "Reading the log");
/// assert_eq!(jobs.of("kill dev"), "Stopping dev");
/// ```
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CommandActivity {
    /// What it does with nothing after its name.
    pub text: String,
    /// What it does with words after its name that begin no form. `{}` stands for them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub argument: Option<String>,
    /// What each of its forms does.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub forms: Vec<FormActivity>,
}

/// What one form of a slash command does. See [`CommandActivity`].
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FormActivity {
    /// The first word of its arguments: `kill`.
    pub form: String,
    /// What it does. `{}` stands for the words after the form.
    pub text: String,
}

impl CommandActivity {
    /// What a command does: `text`, whatever is typed after its name.
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            ..Self::default()
        }
    }

    /// Say `text` when something is typed after the name. `{}` in it stands for that, up to
    /// the first option.
    #[must_use]
    pub fn with_argument(mut self, text: impl Into<String>) -> Self {
        self.argument = Some(text.into());
        self
    }

    /// Say `text` for the arguments that begin with the word `form`. `{}` in it stands for
    /// what follows, up to the first option. With nothing there it is left out.
    #[must_use]
    pub fn with_form(mut self, form: impl Into<String>, text: impl Into<String>) -> Self {
        self.forms.push(FormActivity {
            form: form.into(),
            text: text.into(),
        });
        self
    }

    /// The words for a line with `args` after the command's name.
    #[must_use]
    pub fn of(&self, args: &str) -> String {
        let line = args.trim().lines().next().unwrap_or_default();
        let mut words = line
            .split_whitespace()
            .take_while(|word| !word.starts_with('-'));
        let Some(first) = words.next() else {
            return self.text.clone();
        };
        let rest: Vec<&str> = words.collect();
        if let Some(form) = self.forms.iter().find(|form| form.form == first) {
            return match rest.is_empty() {
                true => form.text.replace(" {}", ""),
                false => form.text.replace("{}", &rest.join(" ")),
            };
        }
        match &self.argument {
            Some(text) => {
                let all: Vec<&str> = std::iter::once(first).chain(rest).collect();
                text.replace("{}", &all.join(" "))
            }
            None => self.text.clone(),
        }
    }

    /// Whether each text begins with a capital letter, is one line, has no full stop or dots
    /// at its end, and names no command, which is what a person reads best on one line.
    #[must_use]
    pub fn is_proper(&self) -> bool {
        let forms = self.forms.iter().map(|form| &form.text);
        let mut texts = std::iter::once(&self.text)
            .chain(&self.argument)
            .chain(forms);
        texts.all(|text| {
            text.starts_with(char::is_uppercase)
                && !text.ends_with(['.', '\u{2026}', ' '])
                && !text.contains(char::is_control)
                && !text.split(' ').any(|word| word.starts_with('/'))
        })
    }
}

/// A command a frontend runs when the owner types `/<name>`.
///
/// The name is the whole registration: a command that answers to `/exit` as well as
/// `/quit` declares the alias and the frontend routes both, so a command does not
/// have to dispatch its own spellings.
#[async_trait]
pub trait SlashCommand: Send + Sync + 'static {
    /// The name, without the slash. Lower case letters, digits, and hyphens, 1-32
    /// characters, starting with a letter, unique across the build.
    fn name(&self) -> &str;

    /// Other names the same command answers to.
    ///
    /// An alias is held to the spelling shape too, which reaches one character
    /// shorter than a command name does: `/q` is a spelling, `q` is not a program.
    fn aliases(&self) -> Vec<&str> {
        Vec::new()
    }

    /// One line for `/help`.
    fn summary(&self) -> &str;

    /// What the command does, for the line that says so while a person waits for it:
    /// `Opening Session Inspector`, `Switching to fix-login`.
    ///
    /// Every command has to say it, so that no surface has to fall back on the command's
    /// name. A build refuses one whose words are not [proper](CommandActivity::is_proper).
    fn activity(&self) -> CommandActivity;

    /// The arguments the command takes, as `/help` writes them: `[session-id]`,
    /// or `[provider/model]`. Empty when it takes none, which is not the same as
    /// unknown, so a command that forgets to say still lists without arguments.
    fn usage(&self) -> &str {
        ""
    }

    /// What the command does in full, for `/help <name>`: a sentence or two of
    /// Markdown, written for someone who is about to type it.
    ///
    /// The summary is the one line a listing has room for; this is the place for
    /// what does not fit, such as what the arguments do and what the command
    /// refuses. Empty when the summary is all there is to say.
    fn details(&self) -> &str {
        ""
    }

    /// The subcommands the command takes, for `/help <name>` to list and
    /// `/help <name> <subcommand>` to explain.
    ///
    /// Empty when it takes no subcommands. Each entry is a [`CommandDoc`] with
    /// its own name, usage, summary, details, aliases, and subcommands.
    fn subcommands(&self) -> Vec<CommandDoc> {
        Vec::new()
    }

    /// The names of the inputs it takes as `name=value`, for a frontend to tell them from
    /// text in the line that is being typed.
    fn inputs(&self) -> Vec<String> {
        Vec::new()
    }

    /// What this command adds to `/help` besides itself: a named list of things that a
    /// person set up and can use through it, such as the agents of their own.
    ///
    /// `None`, the default, when it adds nothing. A section with no entries still shows,
    /// with what [`HelpSection::empty`] says. A frontend that prints `/help` may leave it
    /// out.
    fn help_section(&self) -> Option<HelpSection> {
        None
    }

    /// Whether a person may cancel the command with Esc or Ctrl-C while it runs.
    ///
    /// One command runs at a time, so what the person sends waits until one that is slow
    /// (a child session, a request) is done, and so does leaving. A command that answers `true` is dropped when the person cancels, mid-`await`:
    /// it must commit nothing until it has finished, so that being dropped leaves
    /// things as they were, and it must not read keys of its own (`ask` and `pick`
    /// are for commands that wait on the person). The frontend says the command was
    /// cancelled, and that nothing changed unless the command had already printed
    /// something or opened a session. Defaults to `false`: the command runs to the end.
    ///
    /// A command that answers `true` says that its work failed with
    /// [`warn`](FrontendServices::warn), so it must not warn when it did what was asked:
    /// a frontend that holds lines sent behind the command gives them back unsent.
    fn cancellable(&self) -> bool {
        false
    }

    /// Whether the command needs a terminal or an app of Servo's: it opens a page or a list,
    /// starts an aside, changes to another session, or acts on the surface itself, as one that
    /// quits does. A surface that has none of these, such as an editor, does not offer it.
    /// Defaults to `false`: it prints, or sends a message, at least with something after it.
    fn opens(&self) -> bool {
        false
    }

    /// Whether the line that ran the command is shown in the conversation, over what the
    /// command says there. A command that says nothing, such as one that only opens a view,
    /// leaves no line.
    ///
    /// A command whose answer is kept out of the conversation returns `false`, so
    /// that nothing of it is left on screen once it is done. The line is still kept
    /// for recall, as any typed line is. Defaults to `true`.
    fn echoed(&self) -> bool {
        true
    }

    /// The ways to finish `args`, what is typed after the command's name, for a
    /// frontend that lists them. `args` is empty when nothing is typed after the name
    /// yet. A command that offers none, the default, has its arguments typed in full.
    ///
    /// Asked while the person types, so it only reads: what `services` would
    /// print, ask, or switch is not shown or done.
    async fn completions(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Vec<Completion> {
        let _ = (args, services, session);
        Vec::new()
    }

    /// Run it against the session the frontend is showing.
    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()>;
}

/// Slash commands that a plugin learns of while a session runs, such as the prompts an MCP
/// server offers.
///
/// Register one with
/// [`Registry::slash_command_source`](crate::Registry::slash_command_source).
pub trait SlashCommandSource: Send + Sync + 'static {
    /// The commands there are now, in the order a list shows them.
    ///
    /// Each name is a spelling as other commands have, a colon, and up to 128 letters,
    /// digits, and any of `_`, `-`, `.` and `/`, such as `github:review_pull_request`. A
    /// command that [yields](SlashCommandOptions::yielding) can have a plain name as well, and
    /// is left out while another command has it. One that is neither, or that is there twice,
    /// is left out.
    ///
    /// Asked several times a second, so it only hands out what it holds, and an entry that
    /// did not change is the same [`Arc`] each time: that is how a surface sees that it has
    /// nothing to do.
    fn commands(&self) -> Vec<Arc<SlashCommandEntry>>;
}

/// What a command is for, which is what `/help` groups it by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum HelpTopic {
    /// Starting, finding, naming, and leaving sessions.
    Sessions,
    /// The conversation the person is in.
    Conversation,
    /// The model, its provider, and its settings.
    Model,
    /// The files of the checkout, and git.
    Files,
    /// Agents, jobs, and whatever else goes on while the person does something else.
    Background,
    /// What Servo remembers, and what it learns from past sessions.
    Memory,
    /// What may run, and what it can reach.
    Permissions,
    /// Settings, colours, keys, plugins, and Servo itself.
    Setup,
    /// None of these, including a topic from a newer peer.
    #[serde(other)]
    Other,
}

/// A named list that a command adds to `/help`. See [`SlashCommand::help_section`].
///
/// Every text of it may come from a file, so a frontend makes it safe to show.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct HelpSection {
    /// What the entries are, capitalised and plural: `Agents`.
    pub name: String,
    /// A sentence or two on what they are and how to use one.
    pub about: String,
    /// Markdown shown when there are no entries: how to set the first one up.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub empty: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entries: Vec<HelpEntry>,
}

impl HelpSection {
    #[must_use]
    pub fn new(name: impl Into<String>, about: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            about: about.into(),
            empty: String::new(),
            entries: Vec::new(),
        }
    }

    /// What is shown in place of the entries when there are none.
    #[must_use]
    pub fn with_empty(mut self, empty: impl Into<String>) -> Self {
        self.empty = empty.into();
        self
    }

    #[must_use]
    pub fn with_entries(mut self, entries: Vec<HelpEntry>) -> Self {
        self.entries = entries;
        self
    }
}

/// One thing in a [`HelpSection`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct HelpEntry {
    pub name: String,
    /// One line on what it is for.
    pub summary: String,
    /// What is known of it, each as a label and what it says: `Model`, `openai/gpt-5`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub facts: Vec<(String, String)>,
    /// The Markdown it consists of, such as the instructions of an agent.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// What choosing it writes in the prompt, for the person to finish and send.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub insert: String,
    /// How it takes a message that `/handoff` wrote, when it is something that does work.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<TakesHandoff>,
    /// The heading that it stands under, apart from the others and below them.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
}

/// How an agent or a workflow takes a message that `/handoff` wrote.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct TakesHandoff {
    /// What tells it from the others, in a few words: `4 steps, asks for branch`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    /// The model it asks when that is not the session's, as `provider/model`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The effort it asks for when that is not the model's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// For a workflow, the inputs of which the message can fill one. With none, it takes no
    /// message.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<String>,
    /// For a program of the person's own, how it runs. It chooses its model and effort itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub runs: Option<String>,
}

impl TakesHandoff {
    #[must_use]
    pub fn new(about: impl Into<String>) -> Self {
        Self {
            about: about.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_model => model: Option<String>,
        with_effort => effort: Option<String>,
        with_inputs => inputs: Vec<String>,
        with_runs => runs: Option<String>,
    );
}

impl HelpEntry {
    #[must_use]
    pub fn new(name: impl Into<String>, summary: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            summary: summary.into(),
            facts: Vec::new(),
            text: String::new(),
            insert: String::new(),
            handoff: None,
            group: String::new(),
        }
    }

    /// Add a fact below the ones it has.
    #[must_use]
    pub fn with_fact(mut self, label: impl Into<String>, says: impl Into<String>) -> Self {
        self.facts.push((label.into(), says.into()));
        self
    }

    #[must_use]
    pub fn with_text(mut self, text: impl Into<String>) -> Self {
        self.text = text.into();
        self
    }

    /// What choosing it writes in the prompt.
    #[must_use]
    pub fn with_insert(mut self, insert: impl Into<String>) -> Self {
        self.insert = insert.into();
        self
    }

    /// How it takes a message that `/handoff` wrote.
    #[must_use]
    pub fn with_group(mut self, group: impl Into<String>) -> Self {
        self.group = group.into();
        self
    }

    #[must_use]
    pub fn with_handoff(mut self, takes: TakesHandoff) -> Self {
        self.handoff = Some(takes);
        self
    }
}

/// How a slash command is registered: whether its names are fixed, what a listing
/// calls it, what it is about, and which side it is for.
///
/// These are properties of the registration rather than of the command itself:
/// a command's code answers what it does, while the plugin that installs it
/// knows whether its names come from the build and how a surface should group
/// it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SlashCommandOptions {
    yields: bool,
    yields_last: bool,
    kind: Option<String>,
    topic: Option<HelpTopic>,
    for_surface: bool,
}

impl SlashCommandOptions {
    /// The options for an ordinary command: it owns its names and has no kind
    /// of its own.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Let another plugin's command keep a spelling this one shares.
    ///
    /// A command whose names come from the workspace rather than the build,
    /// such as one per skill file in a repository, cannot be known to be free:
    /// a file called `help` must not be able to stop every session or take
    /// `/help` away. The host drops such a command with a warning when another
    /// non-yielding command already holds one of its spellings. Two commands
    /// that both yield to nothing but each other are still a conflict.
    #[must_use]
    pub fn yielding(mut self) -> Self {
        self.yields = true;
        self
    }

    /// [Yield](Self::yielding), and to a command that yields as well: the one that a person
    /// can start in another way gives its name up.
    #[must_use]
    pub fn yielding_last(mut self) -> Self {
        self.yields = true;
        self.yields_last = true;
        self
    }

    /// A singular noun, capitalised: what kind of command this is, for a list
    /// that sets one kind apart, such as `Skill`.
    #[must_use]
    pub fn with_kind(mut self, kind: impl Into<String>) -> Self {
        self.kind = Some(kind.into());
        self
    }

    /// Say what the command is for, which is where `/help` lists it. One that says
    /// nothing is listed under a heading for the rest.
    #[must_use]
    pub fn topic(mut self, topic: HelpTopic) -> Self {
        self.topic = Some(topic);
        self
    }

    /// Say that this command acts on the surface it is typed in, such as its colours,
    /// its keys, the clipboard, or which session it shows.
    ///
    /// A command is for the session unless its registration says this: it acts on the
    /// session through its [`SessionHandle`], and works the same in any surface.
    #[must_use]
    pub fn for_surface(mut self) -> Self {
        self.for_surface = true;
        self
    }

    /// Whether this command gives way to another plugin's command.
    #[must_use]
    pub fn yields(&self) -> bool {
        self.yields
    }

    /// Whether it gives way to one that [yields](Self::yields) too.
    #[must_use]
    pub fn yields_last(&self) -> bool {
        self.yields_last
    }

    /// What kind of command this is, when it is not an ordinary one.
    #[must_use]
    pub fn kind(&self) -> Option<&str> {
        self.kind.as_deref()
    }

    /// What the command is for, when its registration says.
    #[must_use]
    pub fn help_topic(&self) -> Option<HelpTopic> {
        self.topic
    }

    /// Whether this command acts on the surface rather than on the session.
    #[must_use]
    pub fn is_for_surface(&self) -> bool {
        self.for_surface
    }
}

/// A [`SlashCommand`] and the metadata its registration attached to it.
///
/// Frontends route and list these rather than bare commands, so a command's
/// behaviour stays in the plugin and the host's registration policy stays in
/// the entry.
#[derive(Clone)]
pub struct SlashCommandEntry {
    command: Arc<dyn SlashCommand>,
    options: SlashCommandOptions,
}

impl SlashCommandEntry {
    /// Wrap `command` with `options`.
    #[must_use]
    pub fn new(command: Arc<dyn SlashCommand>, options: SlashCommandOptions) -> Self {
        Self { command, options }
    }

    /// Wrap `command` as an ordinary command.
    #[must_use]
    pub fn ordinary(command: Arc<dyn SlashCommand>) -> Self {
        Self::new(command, SlashCommandOptions::default())
    }

    /// The command itself.
    #[must_use]
    pub fn command(&self) -> Arc<dyn SlashCommand> {
        Arc::clone(&self.command)
    }

    /// What the registration said about the command.
    #[must_use]
    pub fn options(&self) -> &SlashCommandOptions {
        &self.options
    }

    /// Whether this command gives way to another plugin's command.
    #[must_use]
    pub fn yields(&self) -> bool {
        self.options.yields
    }

    /// What kind of command this is, when it is not an ordinary one.
    #[must_use]
    pub fn kind(&self) -> Option<&str> {
        self.options.kind.as_deref()
    }

    /// What the command is for, when its registration says.
    #[must_use]
    pub fn help_topic(&self) -> Option<HelpTopic> {
        self.options.topic
    }

    /// Everything a frontend's help says of the command, asked of it now.
    #[must_use]
    pub fn doc(&self) -> CommandDoc {
        let aliases = self.command.aliases();
        CommandDoc::new(self.command.name(), self.command.summary())
            .with_usage(self.command.usage())
            .with_kind(self.options.kind.clone())
            .with_topic(self.options.topic)
            .with_details(self.command.details())
            .with_aliases(aliases.into_iter().map(ToOwned::to_owned).collect())
            .with_subcommands(self.command.subcommands())
            .with_inputs(self.command.inputs())
            .with_section(self.command.help_section())
    }

    /// Whether this command acts on the surface rather than on the session.
    #[must_use]
    pub fn is_for_surface(&self) -> bool {
        self.options.is_for_surface()
    }
}

impl Deref for SlashCommandEntry {
    type Target = dyn SlashCommand;

    fn deref(&self) -> &Self::Target {
        self.command.as_ref()
    }
}

impl fmt::Debug for SlashCommandEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SlashCommandEntry")
            .field("name", &self.name())
            .field("options", &self.options)
            .finish_non_exhaustive()
    }
}

/// What a slash command can do to the surface it runs in.
///
/// The session is not here: it is passed to
/// [`SlashCommand::run`](SlashCommand::run) so a command cannot quietly act on a
/// session the frontend is no longer showing.
#[async_trait]
pub trait FrontendServices: Send + Sync {
    /// The machine that the sessions are on, when it is not the one that the surface is on. No
    /// path of such a session is one here.
    fn machine(&self) -> Option<Arc<Machine>> {
        None
    }

    /// Show a block of markdown in the conversation.
    ///
    /// It is rendered the way a reply is, and it is not logged: a slash command
    /// talks to the person, not to the model.
    fn print(&self, markdown: &str);

    /// Tell the person something to look twice at, where the command carried on.
    ///
    /// The warning carries both what happened and a specific hint for resolving
    /// it; the surface draws it the way it draws every other warning, so what a
    /// command says reads the same as what the surface said when it opened. The
    /// default prints `Warning: <message>`, for a surface with no style of its
    /// own for one.
    fn warn(&self, warning: &Warning) {
        self.print(&format!("Warning: {}", warning.message));
    }

    /// Tell the person something worth noting that needs no action, where the
    /// command carried on.
    ///
    /// The default prints the text plainly, for a surface with no styled note
    /// of its own.
    fn notice(&self, kind: NoticeKind, message: &str) {
        let _ = kind;
        self.print(message);
    }

    /// Show what the command is busy with now, for as long as it is.
    ///
    /// A [`notice`](Self::notice) of the same kind, or a [`warn`](Self::warn), takes
    /// its place and says how it went. The default shows nothing, for a surface that
    /// cannot take a line back: what it prints afterwards says enough.
    fn progress(&self, kind: NoticeKind, message: &str) {
        let _ = (kind, message);
    }

    /// Say that the command did what was asked of it, when nothing else shows that it did.
    ///
    /// [`SlashCommand::run`] answers `Ok` for a command that refused as well as for one
    /// that did its work, and a [`notice`](Self::notice) can say either. So a command
    /// whose only sign of success is a notice calls this too, once the work is done or
    /// was done already, and never when it refused. One that submitted a turn, switched
    /// sessions, or printed or showed a page without asking the person anything has shown
    /// it already.
    ///
    /// A surface may hold the lines a person sends while a command runs. Without a sign
    /// that the command did its work, it gives them back unsent. The default does
    /// nothing, for a surface that holds none.
    fn done(&self) {}

    /// Send `text` to the model as the next turn, once the command has returned.
    ///
    /// This is how a command hands the model something a person asked for, such as
    /// a skill they invoked by name: the turn is queued the way a typed line is,
    /// so the surface shows it in order and keeps track of it. It is not sent
    /// while the command is still running, and a command that returns an error
    /// sends nothing. The default refuses, for a surface that has no turn to
    /// start.
    fn submit(&self, text: String) -> Result<()> {
        let _ = text;
        Err(crate::Error::Invalid(
            "this surface cannot send a turn from a command".to_owned(),
        ))
    }

    /// [`submit`](Self::submit) `text`, and have the conversation show `line` for it, as if
    /// the person had typed that. It is for what they filled in after a command that has
    /// words of its own for the same. The default shows the line of the command.
    fn submit_as(&self, text: String, line: String) -> Result<()> {
        let _ = line;
        self.submit(text)
    }

    /// Put `text` in the field the person types in once the command has returned, for them
    /// to go on with, with the cursor at its end.
    ///
    /// It is as if they had typed it, so a name in it is read when they send it. Refused
    /// when something is in the field already, and by default, for a surface that has none.
    fn fill_prompt(&self, text: &str) -> Result<()> {
        let _ = text;
        Err(crate::Error::Invalid(
            "this surface has no prompt to fill".to_owned(),
        ))
    }

    /// Put `text` in the field as [`fill_prompt`](Self::fill_prompt) does, but as if the person
    /// had pasted it: a `!`, a `/`, or an `@` in it is only a character. For words that
    /// neither the person nor Servo wrote.
    fn paste_prompt(&self, text: &str) -> Result<()> {
        let _ = text;
        Err(crate::Error::Invalid(
            "this surface has no prompt to fill".to_owned(),
        ))
    }

    /// Show what `reply` resolves to apart from the conversation, until the person
    /// closes it.
    ///
    /// For an answer that is not part of the conversation: nothing is added to it
    /// or to the log, and nothing is left behind once it is closed. A surface that
    /// can float it returns at once and owns `reply`, so the conversation goes on
    /// drawing while the answer is out; giving it up before the answer lands drops
    /// `reply`, which is how a command's work is cancelled. The default waits for
    /// the answer and prints it with `title`, for a surface with nowhere to float
    /// one.
    ///
    /// An error `reply` ends in is shown where the answer would have been.
    async fn aside(&self, title: &str, reply: BoxFuture<'static, Result<String>>) -> Result<()> {
        let said = reply.await?;
        self.print(&format!("**{title}**\n\n{said}"));
        Ok(())
    }

    /// Ask one question and return what was typed.
    async fn ask(&self, question: &str) -> Result<String>;

    /// Offer a list and return the row chosen, or `None` if the owner backed out.
    ///
    /// The list is drawn and moved through where it is shown, so which keys move
    /// and which select belong to the frontend rather than to the command.
    async fn pick(&self, title: &str, items: Vec<PickItem>) -> Result<Option<usize>>;

    /// [`FrontendServices::pick`] for a choice whose effect can be seen before it
    /// is made: the list opens with the cursor on `start`, and `preview` is called
    /// with the row under the cursor each time it moves.
    ///
    /// The preview is the caller's to undo: a `None` answer means the choice was
    /// backed out of, and whatever the preview changed is still changed. The default
    /// never calls it, for a frontend that draws no list to move through.
    async fn pick_previewing(
        &self,
        title: &str,
        items: Vec<PickItem>,
        start: usize,
        preview: &(dyn Fn(usize) + Send + Sync),
    ) -> Result<Option<usize>> {
        let _ = (start, preview);
        self.pick(title, items).await
    }

    /// Let the person choose a model and its effort from `offers`, or back out.
    ///
    /// The surface draws the list and searches it, and may ask the session it shows for
    /// newer offers meanwhile. It changes nothing itself: what was chosen is the
    /// command's to apply. The default refuses, for a surface that draws no list.
    async fn pick_model(&self, offers: crate::ModelOffers) -> Result<Option<crate::ModelPick>> {
        let _ = offers;
        Err(crate::Error::Invalid(
            "this surface cannot show a list of models".to_owned(),
        ))
    }

    /// Have the person fill in `form`, or back out of it.
    ///
    /// The surface holds each value against its [type](crate::InputTakes) before the form can
    /// be sent. What else can be wrong with one is the command's to say, by asking again with
    /// [`FormInput::wrong`](crate::FormInput::wrong). The default refuses, for a surface that
    /// has no forms.
    async fn fill_in(&self, form: crate::InputForm) -> Result<crate::FilledInputs> {
        let _ = form;
        Err(crate::Error::Invalid(
            "this surface cannot show a form".to_owned(),
        ))
    }

    /// Show the conversation of the agent whose session is `agent`, over what is up, until
    /// the person goes back. They can send it messages there.
    ///
    /// The default refuses, for a surface that has no place for one.
    async fn show_agent(&self, agent: &SessionId) -> Result<()> {
        let _ = agent;
        Err(crate::Error::Invalid(
            "this surface cannot show an agent".to_owned(),
        ))
    }

    /// What sets providers up, when this surface's host can. The default is a host that
    /// cannot.
    fn providers(&self) -> Option<Arc<dyn ProviderAdmin>> {
        None
    }

    /// Lead the person through setting a provider up: which one, its key, and a model of
    /// it. Nothing is written when they back out, which is `None`.
    ///
    /// The session that is open knows the provider once it has reloaded. The default
    /// refuses, for a surface that has nowhere to type a key unseen.
    async fn set_up_provider(&self) -> Result<Option<crate::ProviderSetUp>> {
        Err(crate::providers::no_setup())
    }

    /// Let the person choose what to bring from other tools, or from the one that `only`
    /// names, and write it. Nothing is written when they back out, or when there is nothing
    /// to choose, which is `None`.
    ///
    /// The default refuses, for a surface that has no place for the list.
    async fn import_setup(&self, only: Option<&str>) -> Result<Option<ImportReport>> {
        let _ = only;
        Err(crate::import::no_import())
    }

    /// Lead the person through setting a provider up for its models, which the command
    /// offers next: which one, and its key. Answers what the config calls it, or `None` when
    /// they backed out and nothing was written.
    ///
    /// The session knows the provider once it has [read the config
    /// again](SessionHandle::apply_config). The default refuses, as
    /// [`set_up_provider`](Self::set_up_provider) does.
    async fn add_provider(&self) -> Result<Option<String>> {
        Err(crate::providers::no_setup())
    }

    /// The theme the surface is drawn in now, which a command that offers a
    /// choice of themes needs to open on and to put back.
    ///
    /// The default is the default theme, for a surface with no colours of its own.
    fn theme(&self) -> Theme {
        Theme::default()
    }

    /// Draw in `theme` from now on.
    ///
    /// The surface's own palette changes and the transcript is drawn again; nothing
    /// is written to config, which is the command's to do. The default refuses, for a
    /// surface with no colours to change.
    fn set_theme(&self, theme: Theme) -> Result<()> {
        let _ = theme;
        Err(crate::Error::Invalid(
            "this surface cannot change its theme".to_owned(),
        ))
    }

    /// Show `page` until the person closes it, and return once they have.
    ///
    /// The frontend draws it and moves through it, so which keys scroll, open a row,
    /// and close belong to the frontend rather than to the command. Nothing on it is
    /// logged. The default refuses, for a surface with nowhere to show one, and the
    /// command's own error is then what the person is told.
    async fn page(&self, page: Page) -> Result<()> {
        let _ = page;
        Err(crate::Error::Invalid(
            "this surface cannot show a page".to_owned(),
        ))
    }

    /// Show `page` and go on, to hear what the person does on it.
    ///
    /// The page is up until the person closes it or the answer is dropped. Like
    /// [`page`](Self::page) otherwise, and refused by default like it.
    async fn open_page(&self, page: Page) -> Result<Box<dyn OpenPage>> {
        let _ = page;
        Err(crate::Error::Invalid(
            "this surface cannot show a page".to_owned(),
        ))
    }

    /// The session lifecycle, for opening, listing, and closing sessions.
    fn sessions(&self) -> Arc<dyn Sessions>;

    /// The optional lifecycle hooks, when the surface is backed by a host that has them.
    fn control(&self) -> Option<Arc<dyn SessionControl>> {
        None
    }

    /// The optional surface data, when the surface is backed by a host that has it.
    fn surfaces(&self) -> Option<Arc<dyn SessionSurfaces>> {
        None
    }

    /// Config and theme administration, when the surface is backed by a host that has it.
    fn config(&self) -> Option<Arc<dyn ConfigAdmin>> {
        None
    }

    /// Plugin administration, when the surface is backed by a host that has it.
    fn plugins(&self) -> Option<Arc<dyn PluginAdmin>> {
        None
    }

    /// Worktree administration, when the surface is backed by a host that has it.
    fn worktrees(&self) -> Option<Arc<dyn WorktreeAdmin>> {
        None
    }

    /// The space that stored sessions take, when the surface is backed by a host that
    /// can say and trim it.
    fn storage(&self) -> Option<Arc<dyn StorageAdmin>> {
        None
    }

    /// What replaces the program with a newer one, when the surface is backed by a host
    /// that can.
    fn updates(&self) -> Option<Arc<dyn UpdateAdmin>> {
        None
    }

    /// Open the session `to` names and show it from when the command returns.
    ///
    /// The session is opened before this answers, so a command hears why it
    /// could not be, such as [`Error::Locked`](crate::Error::Locked) for one
    /// another process is writing. The surface says the warnings it was opened
    /// with, and closes the session it replaces; what the command printed goes
    /// with it to the new one.
    async fn switch_to(&self, to: SwitchTo) -> Result<Switched>;

    /// Every slash command the build has, as `/help` reads them, including the
    /// spellings each one answers to.
    ///
    /// Routing wants an alias collapsed onto the command it reaches; a listing
    /// wants the spelling, because a name nobody is told about is a name nobody
    /// types. One list carries both, so a command cannot be routable and
    /// undescribed, or described and unroutable.
    fn slash_docs(&self) -> Vec<CommandDoc>;

    /// Replace the surface's routable slash-command list after a reload.
    fn replace_slash_commands(&self, commands: Vec<Arc<SlashCommandEntry>>) {
        let _ = commands;
    }

    /// Replace the surface's prompt adornments after a reload or session switch.
    ///
    /// Like [`replace_slash_commands`](FrontendServices::replace_slash_commands),
    /// the next frame uses the new set rather than requiring a new surface.
    fn replace_prompt_adornments(&self, adornments: Vec<Arc<dyn PromptAdornment>>) {
        let _ = adornments;
    }

    /// Replace the surface's live statuses after a reload or a session switch.
    fn replace_statuses(&self, statuses: Vec<Arc<dyn StatusContribution>>) {
        let _ = statuses;
    }

    /// Replace the surface's source of spoken text after a reload or a session switch.
    fn replace_dictations(&self, dictations: Vec<Arc<dyn Dictation>>) {
        let _ = dictations;
    }

    /// Start a recording into the prompt field once the command has returned, or stop
    /// the one that is on, whatever the source's [`RecordMode`](crate::RecordMode): a
    /// typed command has no key to hold.
    ///
    /// The default refuses, for a surface that cannot take spoken text.
    fn dictate(&self) -> Result<()> {
        Err(crate::Error::Invalid(
            "this surface cannot take spoken text".to_owned(),
        ))
    }

    /// Leave the frontend, as `/quit` does.
    fn quit(&self);
}

/// One command as `/help` reads it.
///
/// It is the command's own answers gathered once, because a listing is written
/// from the list the loop routes against: a command that exists is a command that
/// is described, in the one place both are read from.
///
/// A frontend builds one with [`CommandDoc::new`] and the `with_*` methods, not as
/// a struct literal: the struct is `#[non_exhaustive]` so that a field added later,
/// as `kind` was, does not stop a frontend from compiling.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct CommandDoc {
    /// The name, without the slash.
    pub name: String,
    /// The arguments it takes, without the name: `[session-id]`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub usage: String,
    /// What kind of command it is, when it is not an ordinary one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<String>,
    /// What it is for, which is where `/help` lists it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<HelpTopic>,
    /// One line, for the listing.
    pub summary: String,
    /// What it does in full, for `/help <name>`.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub details: String,
    /// The other spellings it answers to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    /// The subcommands it takes, each documented like a command of its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subcommands: Vec<CommandDoc>,
    /// The names of the inputs it takes as `name=value`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<String>,
    /// What it adds to `/help` besides itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<HelpSection>,
}

impl CommandDoc {
    /// A command called `name` with a one-line `summary`, taking no arguments and
    /// having no aliases, details, or kind.
    #[must_use]
    pub fn new(name: impl Into<String>, summary: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            usage: String::new(),
            kind: None,
            topic: None,
            summary: summary.into(),
            details: String::new(),
            aliases: Vec::new(),
            subcommands: Vec::new(),
            inputs: Vec::new(),
            section: None,
        }
    }

    /// The arguments it takes, as [`SlashCommand::usage`] gives them.
    #[must_use]
    pub fn with_usage(mut self, usage: impl Into<String>) -> Self {
        self.usage = usage.into();
        self
    }

    /// What kind of command it is, as [`SlashCommandEntry::kind`] gives it.
    #[must_use]
    pub fn with_kind(mut self, kind: Option<String>) -> Self {
        self.kind = kind;
        self
    }

    /// What it is for, as [`SlashCommandEntry::help_topic`] gives it.
    #[must_use]
    pub fn with_topic(mut self, topic: Option<HelpTopic>) -> Self {
        self.topic = topic;
        self
    }

    /// What it does in full, as [`SlashCommand::details`] gives it.
    #[must_use]
    pub fn with_details(mut self, details: impl Into<String>) -> Self {
        self.details = details.into();
        self
    }

    /// The other spellings it answers to.
    #[must_use]
    pub fn with_aliases(mut self, aliases: Vec<String>) -> Self {
        self.aliases = aliases;
        self
    }

    /// The subcommands it takes, as [`SlashCommand::subcommands`] gives them.
    #[must_use]
    pub fn with_subcommands(mut self, subcommands: Vec<CommandDoc>) -> Self {
        self.subcommands = subcommands;
        self
    }

    /// The inputs it takes, as [`SlashCommand::inputs`] gives them.
    #[must_use]
    pub fn with_inputs(mut self, inputs: Vec<String>) -> Self {
        self.inputs = inputs;
        self
    }

    /// What it adds to `/help`, as [`SlashCommand::help_section`] gives it.
    #[must_use]
    pub fn with_section(mut self, section: Option<HelpSection>) -> Self {
        self.section = section;
        self
    }

    /// The name as it is typed, with the arguments it takes: `/resume [session-id]`.
    #[must_use]
    pub fn spelled(&self) -> String {
        match self.usage.is_empty() {
            true => format!("/{}", self.name),
            false => format!("/{} {}", self.name, self.usage),
        }
    }
}

impl fmt::Debug for dyn FrontendServices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrontendServices").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
