//! What a surface shows: pages, the lines around the prompt, completions, and commands.

use serde::{Deserialize, Serialize};
use std::borrow::Cow;
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;

use crate::changes::{ChangeStatus, ChangedFile, FileDiff, LineCounts};
use crate::{
    Browser, BrowserCell, BrowserSheets, BrowserSource, Diagram, GithubState, PermissionMode,
    QuestionReview, Role, SessionId, Sheet, WorktreeChoice,
};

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
/// # use servo_agent_protocol::CommandActivity;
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

fn prose() -> Role {
    Role::Prose
}

#[cfg(test)]
mod tests;
