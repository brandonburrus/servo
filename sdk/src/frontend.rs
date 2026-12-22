//! The surfaces a person looks at, and the slash commands they type into one.
//!
//! A frontend owns the terminal (or whatever else shows a conversation) and drives
//! the session it was handed. A slash command runs inside that frontend, so it is
//! given [`FrontendServices`] to print, ask, and switch sessions through, and it is
//! written once for every frontend rather than once per surface.

use std::borrow::Cow;
use std::fmt;
use std::sync::Arc;

use async_trait::async_trait;
use futures::future::BoxFuture;

use crate::Result;
use crate::manager::{ResumeTarget, SessionManager};
use crate::palette::{Role, Theme};
use crate::session::SessionHandle;
use crate::status::StatusContribution;

/// What a frontend is asked to start on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FrontendStart {
    /// The session to bring back rather than start, when the command line named one.
    pub resume: Option<ResumeTarget>,
    /// The model to start on, in the `provider/model` form config uses.
    pub model: Option<String>,
    /// A task to send as the session's first turn.
    pub task: Option<String>,
    /// How much of a command a surface shows without being asked.
    pub commands: CommandLevel,
    /// How much of a session's working a surface folds into a summary.
    pub transcript: TranscriptVerbosity,
    /// What a line sent while a turn runs does by default.
    pub submit_while_running: SubmitWhileRunning,
    /// The colours a surface draws in. User-only, so it is the same in every
    /// workspace and is read once, when the process starts.
    pub theme: Theme,
}

/// What a line sent while a turn is running does: join that turn, or wait for the
/// next one.
///
/// The surface's one setting for it. `Steer` is the default because a person who
/// types over a running turn is usually correcting it, and the words are worth
/// more to the model before the turn is over than after.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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

/// How much of a session's working the terminal surface shows.
///
/// `Full` draws every block on its own. `Condensed` folds contiguous pure
/// thinking and running commands into one summary row, leaving the newest
/// action on screen until the next one arrives.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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

/// How much of a command a surface shows by default.
///
/// A command is evidence in two parts — what the agent said it was doing and what
/// it actually ran — and a third a reader opts into: what came back. The level is
/// one setting for every surface, so the terminal and the streamed log agree about
/// how much of the transcript is the record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PromptAdornmentSpan {
    /// What the span says.
    pub text: String,
    /// The semantic palette role it is drawn in.
    pub role: Role,
}

impl PromptAdornmentSpan {
    /// A span saying `text` in `role`.
    #[must_use]
    pub fn new(text: impl Into<String>, role: Role) -> Self {
        Self {
            text: text.into(),
            role,
        }
    }
}

/// The live state a prompt adornment renders from.
///
/// It is read once per frame and handed to every adornment that asks to be
/// drawn. An adornment's rendering must be a pure function of this state: the
/// same environment renders the same spans, and nothing changes just because a
/// surface drew a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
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
    /// The surface's animation tick, advancing while a surface redraws.
    pub tick: u64,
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

    /// The spans to draw, or `None` to draw nothing in this state.
    ///
    /// One call is one visual piece: the spans are drawn together with no gap
    /// between them, while separate adornments are separated by at least one
    /// cell. Returning `Some(vec![])` is treated the same as `None`.
    fn render(&self, env: &PromptAdornmentEnv<'_>) -> Option<Vec<PromptAdornmentSpan>>;
}

/// A surface that shows a session and takes input for it.
#[async_trait]
pub trait Frontend: Send + Sync + 'static {
    /// The id the build's plugin list, config, and `servo plugin ls` know it by.
    fn id(&self) -> &str;

    /// Take the slash commands the build registered.
    ///
    /// Called once, before [`run`](Frontend::run), with every command the enabled
    /// plugins contributed. Registration stays the one place a command is
    /// declared, so uniqueness and `/help` read the same list whichever surface is
    /// showing it. A surface that never runs `/name` lines can ignore this, which
    /// is why it has a body here.
    fn install(&self, commands: Vec<Arc<dyn SlashCommand>>) {
        let _ = commands;
    }

    /// Take the prompt adornments the build registered.
    ///
    /// Called once, before [`run`](Frontend::run), alongside
    /// [`install`](Frontend::install). A surface with no prompt can ignore this.
    fn install_prompt_adornments(&self, adornments: Vec<Arc<dyn PromptAdornment>>) {
        let _ = adornments;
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

    /// Run until the surface closes, and report the exit status.
    ///
    /// A frontend owns the process for the length of this call: it sets up its
    /// terminal, drives the session, and puts everything back before returning,
    /// including on a panic.
    async fn run(&self, manager: Arc<dyn SessionManager>, start: FrontendStart) -> Result<u8>;
}

/// One row of a picker a slash command asks the frontend to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PickItem {
    /// What the row says: one line, already formatted by the command.
    pub label: String,
    /// The second line, when there is something more to say than the label.
    pub detail: Option<String>,
    /// A column the row is known by, drawn at the right edge and dimmed: the id
    /// of what the label names. It gives up width before the label does.
    pub trailing: Option<String>,
}

impl PickItem {
    /// A row with nothing on its second line.
    #[must_use]
    pub fn new(label: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            detail: None,
            trailing: None,
        }
    }

    /// The same row with a second line.
    #[must_use]
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// The same row with a dimmed column at its right edge.
    #[must_use]
    pub fn with_trailing(mut self, trailing: impl Into<String>) -> Self {
        self.trailing = Some(trailing.into());
        self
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
/// A frontend builds none of its own; a command builds one with [`Page::text`] or
/// [`Page::table`]. The struct is `#[non_exhaustive]` so that a field added later does
/// not stop a frontend from compiling.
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

/// What a [`Page`] holds.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum PageContent {
    /// Text drawn exactly as given: wrapped to the width, never cut, scrolled. It is
    /// not Markdown, so what a record says is what the person reads.
    Text(String),
    /// Rows under column headings. The person moves through the rows and opens one
    /// that has a detail, which is shown as text and closed back to the table.
    Table {
        /// One heading per column.
        columns: Vec<String>,
        /// One line each, in the order given.
        rows: Vec<PageRow>,
    },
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
    /// frontend showing the same open detail across frames should hold the result.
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
    fn aliases(&self) -> &[&str] {
        &[]
    }

    /// Whether this command gives way when another plugin's command already
    /// holds one of its spellings.
    ///
    /// A command is normally claimed by name, and two plugins claiming one name
    /// stop the build from starting. A command whose names come from the
    /// workspace rather than the build, such as one per skill file in a
    /// repository, cannot be known to be free: a file called `help` must not be
    /// able to stop every session. Such a command returns `true`, and the host
    /// drops it with a warning instead of refusing. Two commands that both yield
    /// to nothing but each other are still a conflict.
    fn yields(&self) -> bool {
        false
    }

    /// What kind of command this is, for a list that sets one kind apart: `Skill`.
    ///
    /// A singular noun, capitalised. A surface may mark the command with it where
    /// commands are completed, and list the commands of one kind in a table of
    /// their own, headed by the kind in the plural. `None`, the default, is an
    /// ordinary command, and every command a build ships is that unless it says
    /// otherwise.
    fn kind(&self) -> Option<&str> {
        None
    }

    /// One line for `/help`.
    fn summary(&self) -> &str;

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

    /// Whether a person may cancel the command with Esc or Ctrl-C while it runs.
    ///
    /// A frontend awaits a command, so one that waits on something slow (a child
    /// session, a request) would otherwise hold the surface until it is done. A
    /// command that answers `true` is dropped when the person cancels, mid-`await`:
    /// it must commit nothing until it has finished, so that being dropped leaves
    /// things as they were, and it must not read keys of its own (`ask` and `pick`
    /// are for commands that wait on the person). The frontend says the command was
    /// cancelled and that nothing changed. Defaults to `false`: the command runs to
    /// the end, as every command did before this existed.
    fn cancellable(&self) -> bool {
        false
    }

    /// Whether the line that ran the command is shown in the conversation, where a
    /// typed line goes.
    ///
    /// A command whose answer is kept out of the conversation returns `false`, so
    /// that nothing of it is left on screen once it is done. The line is still kept
    /// for recall, as any typed line is. Defaults to `true`.
    fn echoed(&self) -> bool {
        true
    }

    /// Run it against the session the frontend is showing.
    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()>;
}

/// What a slash command can do to the surface it runs in.
///
/// The session is not here: it is passed to
/// [`SlashCommand::run`](SlashCommand::run) so a command cannot quietly act on a
/// session the frontend is no longer showing.
#[async_trait]
pub trait FrontendServices: Send + Sync {
    /// Show a block of markdown in the conversation.
    ///
    /// It is rendered the way a reply is, and it is not logged: a slash command
    /// talks to the person, not to the model.
    fn print(&self, markdown: &str);

    /// Tell the person something to look twice at, where the command carried on.
    ///
    /// Plain text, bare of any `warning:` label: the surface draws it the way it
    /// draws every other warning, so what a command says reads the same as what
    /// the surface said when it opened. The default prints it with a label, for a
    /// surface that has no style of its own for one.
    fn warn(&self, message: &str) {
        self.print(&format!("Warning: {message}"));
    }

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

    /// Show what `reply` resolves to apart from the conversation, until the person
    /// closes it.
    ///
    /// For an answer that is not part of the conversation: nothing is added to it
    /// or to the log, and nothing is left behind once it is closed. A surface that
    /// can float it returns at once and owns `reply`, so the conversation goes on
    /// drawing while the answer is out; closing it before the answer lands drops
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

    /// The manager, for opening, listing, and closing sessions.
    fn manager(&self) -> Arc<dyn SessionManager>;

    /// Show a different session from now on.
    async fn switch_to(&self, session: Arc<dyn SessionHandle>) -> Result<()>;

    /// Every slash command the build has, as `/help` reads them, including the
    /// spellings each one answers to.
    ///
    /// Routing wants an alias collapsed onto the command it reaches; a listing
    /// wants the spelling, because a name nobody is told about is a name nobody
    /// types. One list carries both, so a command cannot be routable and
    /// undescribed, or described and unroutable.
    fn slash_docs(&self) -> Vec<CommandDoc>;

    /// Replace the surface's routable slash-command list after a reload.
    fn replace_slash_commands(&self, commands: Vec<Arc<dyn SlashCommand>>) {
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
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct CommandDoc {
    /// The name, without the slash.
    pub name: String,
    /// The arguments it takes, without the name: `[session-id]`.
    pub usage: String,
    /// What kind of command it is, when it is not an ordinary one.
    pub kind: Option<String>,
    /// One line, for the listing.
    pub summary: String,
    /// What it does in full, for `/help <name>`.
    pub details: String,
    /// The other spellings it answers to.
    pub aliases: Vec<String>,
    /// The subcommands it takes, each documented like a command of its own.
    pub subcommands: Vec<CommandDoc>,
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
            summary: summary.into(),
            details: String::new(),
            aliases: Vec::new(),
            subcommands: Vec::new(),
        }
    }

    /// The arguments it takes, as [`SlashCommand::usage`] gives them.
    #[must_use]
    pub fn with_usage(mut self, usage: impl Into<String>) -> Self {
        self.usage = usage.into();
        self
    }

    /// What kind of command it is, as [`SlashCommand::kind`] gives it.
    #[must_use]
    pub fn with_kind(mut self, kind: Option<String>) -> Self {
        self.kind = kind;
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
mod tests {
    use super::*;

    #[test]
    fn a_line_sent_while_a_turn_runs_steers_unless_told_otherwise() {
        assert_eq!(SubmitWhileRunning::default(), SubmitWhileRunning::Steer);
    }

    #[test]
    fn every_submit_mode_is_named_by_its_config_value() {
        for mode in SubmitWhileRunning::ALL {
            assert_eq!(SubmitWhileRunning::parse(mode.as_str()), Some(mode));
            assert_eq!(mode.to_string(), mode.as_str());
        }
    }

    #[test]
    fn a_name_that_is_not_a_submit_mode_parses_to_nothing() {
        for name in ["", "Steer", "queued", "interrupt"] {
            assert_eq!(SubmitWhileRunning::parse(name), None, "{name:?}");
        }
    }

    #[test]
    fn the_alternate_submit_does_the_other_thing_and_twice_is_the_same() {
        assert_eq!(
            SubmitWhileRunning::Steer.inverse(),
            SubmitWhileRunning::Queue
        );
        assert_eq!(
            SubmitWhileRunning::Queue.inverse(),
            SubmitWhileRunning::Steer
        );
        for mode in SubmitWhileRunning::ALL {
            assert_eq!(mode.inverse().inverse(), mode);
        }
    }

    struct Plain;

    #[async_trait]
    impl SlashCommand for Plain {
        fn name(&self) -> &str {
            "plain"
        }

        fn summary(&self) -> &str {
            "does nothing"
        }

        async fn run(
            &self,
            _args: &str,
            _services: &dyn FrontendServices,
            _session: Arc<dyn SessionHandle>,
        ) -> Result<()> {
            Ok(())
        }
    }

    /// A doc is built from its name and summary, and each `with_*` sets its own field
    /// and leaves the rest.
    #[test]
    fn a_command_doc_is_built_up_from_a_name_and_a_summary() {
        let bare = CommandDoc::new("review", "Reviews");
        assert_eq!(bare.spelled(), "/review");
        assert_eq!(
            (bare.kind.as_deref(), bare.aliases.is_empty()),
            (None, true)
        );
        let sub = CommandDoc::new("list", "Lists the reviews");
        let doc = CommandDoc::new("review", "Reviews")
            .with_usage("[pr]")
            .with_kind(Some("Skill".to_owned()))
            .with_details("In full.")
            .with_aliases(vec!["rv".to_owned()])
            .with_subcommands(vec![sub.clone()]);
        assert_eq!(doc.spelled(), "/review [pr]");
        assert_eq!(doc.kind.as_deref(), Some("Skill"));
        assert_eq!(
            (doc.details.as_str(), doc.aliases.as_slice()),
            ("In full.", ["rv".to_owned()].as_slice())
        );
        assert_eq!(doc.summary, "Reviews");
        assert_eq!(doc.subcommands, [sub]);
        assert!(bare.subcommands.is_empty());
    }

    /// A command is an ordinary one unless it names a kind.
    #[test]
    fn a_slash_command_has_no_kind_unless_it_names_one() {
        assert_eq!(Plain.kind(), None);
    }

    /// A command runs to the end unless it says a person may cancel it.
    #[test]
    fn a_slash_command_cannot_be_cancelled_unless_it_says_so() {
        assert!(!Plain.cancellable());
    }

    /// A command's line is part of what is on screen unless it says otherwise.
    #[test]
    fn a_slash_command_is_echoed_unless_it_says_otherwise() {
        assert!(Plain.echoed());
    }

    /// A surface that implements only what the trait requires, and remembers what
    /// it was asked to print.
    #[derive(Default)]
    struct Bare {
        printed: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait]
    impl FrontendServices for Bare {
        fn print(&self, markdown: &str) {
            self.printed.lock().unwrap().push(markdown.to_owned());
        }

        async fn ask(&self, _: &str) -> Result<String> {
            Ok(String::new())
        }

        async fn pick(&self, _: &str, _: Vec<PickItem>) -> Result<Option<usize>> {
            Ok(None)
        }

        fn manager(&self) -> Arc<dyn SessionManager> {
            unreachable!("the test never asks for the manager")
        }

        async fn switch_to(&self, _: Arc<dyn SessionHandle>) -> Result<()> {
            Ok(())
        }

        fn slash_docs(&self) -> Vec<CommandDoc> {
            Vec::new()
        }

        fn quit(&self) {}
    }

    /// A surface with no style for a warning still says it is one.
    #[test]
    fn a_surface_with_no_warning_style_prints_it_with_a_label() {
        let surface = Bare::default();
        surface.warn("the config is odd");
        assert_eq!(
            *surface.printed.lock().unwrap(),
            ["Warning: the config is odd"]
        );
    }

    /// A surface with no colours to change refuses a theme rather than saying it
    /// applied one, and a surface with no list to move through still lets the
    /// choice be made, without ever calling the preview.
    #[tokio::test]
    async fn a_surface_with_no_colours_refuses_a_theme_and_never_previews() {
        let surface = Bare::default();
        assert_eq!(
            surface.theme(),
            Theme::default(),
            "it has no theme of its own"
        );
        let error = surface.set_theme(Theme::dark()).unwrap_err();
        assert!(
            matches!(&error, crate::Error::Invalid(message) if message.contains("cannot change its theme")),
            "{error}"
        );
        let previewed = std::sync::atomic::AtomicUsize::new(0);
        let chosen = surface
            .pick_previewing("Theme", vec![PickItem::new("dark")], 0, &|_| {
                previewed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            })
            .await
            .unwrap();
        assert_eq!(chosen, None, "the plain pick answered");
        assert_eq!(previewed.load(std::sync::atomic::Ordering::SeqCst), 0);
    }

    #[test]
    fn a_frontend_starts_on_the_dark_theme_unless_told_otherwise() {
        assert_eq!(FrontendStart::default().theme.name(), "dark");
    }

    /// A surface with nowhere to float an answer waits for it and prints it under
    /// its title.
    #[tokio::test]
    async fn a_surface_with_no_box_prints_the_aside_under_its_title() {
        let surface = Bare::default();
        surface
            .aside(
                "btw",
                Box::pin(async { Ok("because it is lazy".to_owned()) }),
            )
            .await
            .expect("the answer arrives");
        assert_eq!(
            *surface.printed.lock().unwrap(),
            ["**btw**\n\nbecause it is lazy"]
        );
    }

    /// A reply that fails is the command's failure, and nothing is printed for it.
    #[tokio::test]
    async fn an_aside_that_fails_prints_nothing_and_reports_the_failure() {
        let surface = Bare::default();
        let error = surface
            .aside(
                "btw",
                Box::pin(async { Err(crate::Error::Other("no route".to_owned())) }),
            )
            .await
            .unwrap_err();
        assert!(error.to_string().contains("no route"), "{error}");
        assert!(surface.printed.lock().unwrap().is_empty());
    }

    #[test]
    fn a_surface_that_cannot_start_a_turn_refuses_to_submit() {
        let error = Bare::default().submit("hello".to_owned()).unwrap_err();
        assert!(
            matches!(&error, crate::Error::Invalid(message) if message.contains("cannot send a turn")),
            "{error}"
        );
    }

    /// A surface with nowhere to show a page says so, so a command can print what it
    /// has instead of showing nothing.
    #[tokio::test]
    async fn a_surface_with_no_pages_refuses_to_show_one() {
        let error = Bare::default()
            .page(Page::text("Title", "body"))
            .await
            .unwrap_err();
        assert!(
            matches!(&error, crate::Error::Invalid(message) if message.contains("cannot show a page")),
            "{error}"
        );
    }

    /// A text page holds the text as given, and a table keeps its headings and its
    /// rows in the order they were handed over.
    #[test]
    fn a_page_is_built_from_its_title_and_what_it_holds() {
        let text = Page::text("System prompt", "line one\nline two");
        assert_eq!(text.title, "System prompt");
        assert_eq!(
            text.content,
            PageContent::Text("line one\nline two".to_owned())
        );

        let table = Page::table(
            "Messages",
            ["Id", "Role"],
            vec![PageRow::new(["msg_1", "user"]), PageRow::new(["msg_2"])],
        );
        let PageContent::Table { columns, rows } = table.content else {
            panic!("a table page holds a table");
        };
        assert_eq!(columns, ["Id", "Role"]);
        assert_eq!(rows[0].cells, ["msg_1", "user"]);
        assert_eq!(
            rows[1].cells,
            ["msg_2"],
            "a short row is kept as it was given"
        );
    }

    /// A row has nothing to open until it is given something.
    #[test]
    fn a_page_row_opens_only_when_it_has_a_detail() {
        let bare = PageRow::new(["a"]);
        assert_eq!(bare.detail, None);
        let rich = PageRow::new(["a"]).with_detail("the whole record");
        assert_eq!(
            rich.detail.as_ref().map(|detail| detail.text()),
            Some(Cow::Borrowed("the whole record"))
        );
        assert_eq!(rich.cells, bare.cells, "a detail leaves the cells alone");
    }

    /// A lazy detail runs when it is read, and cloning a row shares its provider
    /// rather than building the detail again.
    #[test]
    fn a_lazy_detail_is_built_only_when_read() {
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = Arc::clone(&reads);
        let row = PageRow::new(["a"]).with_detail_lazy(move || {
            count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            "built on open".to_owned()
        });
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 0);
        let cloned = row.clone();
        assert_eq!(cloned, row, "a clone shares the same provider");
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 0);
        let detail = row.detail.as_ref().expect("a detail");
        assert_eq!(detail.text(), "built on open");
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
