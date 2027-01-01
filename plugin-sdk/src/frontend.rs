//! The surfaces a person looks at, and the slash commands they type into one.
//!
//! A frontend owns the terminal (or whatever else shows a conversation) and drives
//! the session it was handed. A slash command runs inside that frontend, so it is
//! given [`FrontendServices`] to print, ask, and switch sessions through, and it is
//! written once for every frontend rather than once per surface.

use crate::protocol::{
    CommandActivity, CommandDoc, Completion, HelpSection, HelpTopic, Page, PromptAdornmentSlot,
    PromptAdornmentSpan, SwitchTo, Switched, Waiting,
};
use std::fmt;
use std::ops::Deref;
use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use futures::future::BoxFuture;

use crate::Result;
use crate::browsing::BrowserLink;
use crate::described::ProgramLink;
use crate::dictation::Dictation;
use crate::given::GivenServers;
use crate::import::{ImportAdmin, ImportReport};
use crate::library::SessionLibrary;
use crate::manager::{
    ConfigAdmin, PluginAdmin, ResumeTarget, SessionControl, SessionSurfaces, Sessions,
    WorktreeAdmin,
};
use crate::page_actions::OpenPage;
use crate::protocol::Attachment;
use crate::protocol::BrowserCell;
use crate::protocol::Warning;
use crate::protocol::{NoticeKind, PickItem, ReasoningEffort, SessionId};
use crate::protocol::{Presentation, WorktreeChoice};
use crate::providers::ProviderAdmin;
use crate::session::SessionHandle;
use crate::snippet::SnippetReader;
use crate::status::StatusContribution;
use crate::storage::StorageAdmin;
use crate::theme::Theme;
use crate::update::UpdateAdmin;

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
    canvases: Option<crate::CanvasLink>,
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
            canvases: None,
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

    /// Add the apps that can show the canvases of the sessions.
    #[must_use]
    pub fn with_canvases(mut self, canvases: crate::CanvasLink) -> Self {
        self.canvases = Some(canvases);
        self
    }

    /// The apps that can show the canvases of the sessions, when the host takes them.
    #[must_use]
    pub fn canvases(&self) -> Option<&crate::CanvasLink> {
        self.canvases.as_ref()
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

impl fmt::Debug for dyn FrontendServices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrontendServices").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod tests;
