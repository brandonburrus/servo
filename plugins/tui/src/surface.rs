//! What a slash command shares with the loop that runs the surface.
//!
//! A command runs beside the loop, on a thread of its own, and is written for any
//! surface, so it reaches this one through [`FrontendServices`]: printing, asking,
//! picking, and switching sessions all come back here. The state a command touches is
//! therefore behind locks rather than owned by the loop.
//!
//! The loop is the only thing that draws and the only reader of keys. A command changes
//! what is to be shown and asks for a frame ([`Shared::ask_for_frame`]), and what it waits
//! for the person at is put up in the app, which the loop gives the keys to
//! ([`crate::app::modal`]).
//!
//! There is one of these for the whole process, from before the first frame until the
//! terminal is given back, and a session's [`App`] is put up in it ([`Shared::replace`]).
//!
//! # Lock order
//!
//! `keys`, then `app`, `screen`, `terminal`, `adornments`, `frames`: whoever holds one
//! takes only the ones after it. The rest (`commands`, `statuses`, `level`, `switched`,
//! `submitted`, `parked`, `presence`) are let go before anything else is taken.
//!
//! None is held across an `await`. What a plugin's own code runs under one, to draw an
//! adornment or to say a status, has no way back here to want another.

use servo_agent_plugin_sdk::{
    CreateOpts, EndReason, Machine, ResumeOpts, ResumeTarget, SwitchTo, Switched, UpdateAdmin,
};
use std::collections::VecDeque;
use std::future::{Future, poll_fn};
use std::io;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::task::ready;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use crossterm::event::{Event as Input, KeyEventKind};
use futures::FutureExt;
use futures::future::{BoxFuture, OptionFuture};
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use servo_agent_plugin_sdk::palette::Theme;
use servo_agent_plugin_sdk::signals::SignalWatcher;
use servo_agent_plugin_sdk::{
    CommandDoc, CommandLevel, Completions, ConfigAdmin, Dictation, Error, FilledInputs,
    FrontendHost, FrontendServices, ImportAdmin, ImportReport, InputForm, ListFilter, ModelOffers,
    ModelPick, NoticeKind, NotifyMethod, OpenPage, Opened, OwnerNotice, Page, PickItem,
    PluginAdmin, PromptAdornment, ProviderAdmin, ProviderSetUp, Result, SessionControl,
    SessionHandle, SessionId, SessionLibrary, SessionSurfaces, Sessions, SlashCommandEntry,
    StartupStep, StatusContribution, StorageAdmin, StreamItem, Warning, WorktreeAdmin,
};
use tokio::sync::{Notify, mpsc, oneshot};

use crate::app::modal::{PageId, Row, Shown};
use crate::app::{App, Block, Compactor, Copying};
use crate::clipboard::{self, Copied};
use crate::editor::{self, Edited};
use crate::fill::{self, Fill};
use crate::frontend::here;
use crate::history;
use crate::keybinds::Editor;
use crate::menu::{Candidate, Kind};
use crate::models::{self, Models};
use crate::notify::{Known, Presence};
use crate::picker::{self, Picker};
use crate::seen;
use crate::sessions::{Drafts, Place, Places};
use crate::setup::Purpose;
use crate::tab::{Stands, Takes};
use crate::terminal::{Events, Keyboard, Screen};
use crate::view::{self, View};
use crate::whole::{DRAWING, Whole};

mod handoff;
mod page;
mod stopping;

/// The terminal a surface draws on.
///
/// The writer is boxed so a test can draw into nothing: the process's own stdout
/// is a terminal only when a person is running it.
pub(crate) type Tty = Terminal<CrosstermBackend<Box<dyn io::Write + Send>>>;

/// The terminal on the process's stdout, sized as it is now.
///
/// A frame is one write, so what another thread asks the terminal while it is drawn
/// ([`Shared::ask_terminal`]) cannot land in the middle of an escape.
pub(crate) fn tty() -> io::Result<Tty> {
    let stdout = Whole::new(io::stdout(), DRAWING.clone());
    Terminal::new(CrosstermBackend::new(Box::new(stdout)))
}

/// A terminal that draws into nothing.
#[cfg(test)]
pub(crate) fn nowhere() -> Tty {
    use ratatui::layout::Rect;
    use ratatui::{TerminalOptions, Viewport};

    // A fixed viewport is the one size ratatui does not ask the terminal for.
    Terminal::with_options(
        CrosstermBackend::new(Box::new(io::sink()) as Box<dyn io::Write + Send>),
        TerminalOptions {
            viewport: Viewport::Fixed(Rect::new(0, 0, 80, 24)),
        },
    )
    .expect("a fixed viewport needs no terminal")
}

/// Why the list of sessions is still there after a person said no to a project.
pub(crate) const NOT_TRUSTED: &str =
    "The session was not opened, because its project is not trusted";

/// How long leaving waits for the terminal to answer what it was asked: far longer than
/// one takes, and short enough that one which never will does not hold the person up.
const REPLY: Duration = Duration::from_millis(500);

/// One short line for a plugin status, without control characters.
fn single_line(label: &str) -> Option<String> {
    let line = label.lines().map(str::trim).find(|line| !line.is_empty())?;
    let clean: String = line
        .chars()
        .filter(|character| !character.is_control())
        .collect();
    let clean = clean.trim();
    (!clean.is_empty()).then(|| clean.to_owned())
}

/// The first status a plugin has to show, in the order the host supplied.
fn first_status(statuses: &[Arc<dyn StatusContribution>]) -> Option<String> {
    statuses
        .iter()
        .find_map(|contribution| contribution.status().as_deref().and_then(single_line))
}

/// Holds one of the surface's flags up until it is dropped, however the wait
/// ends.
struct Raised<'a>(&'a AtomicBool);

impl<'a> Raised<'a> {
    fn new(flag: &'a AtomicBool) -> Self {
        flag.store(true, Ordering::Release);
        Self(flag)
    }
}

impl Drop for Raised<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

/// Takes down what a command has up once the command waits for it no longer, however that
/// came about: answered, cancelled, or in a panic.
struct Down<'a>(&'a Board);

impl Drop for Down<'_> {
    fn drop(&mut self) {
        let closed = self.0.app().close_abandoned();
        if closed {
            self.0.ask_for_frame();
        }
    }
}

/// The termination signals the process was sent, shared by every wait the surface
/// owns.
///
/// One watcher covers the opening and the loop. The first signal is remembered so every
/// waiter that starts after it sees it at once instead of blocking for a second one.
#[derive(Debug)]
pub(crate) struct Signals {
    watcher: tokio::sync::Mutex<Option<SignalWatcher>>,
    shutdown: AtomicBool,
    /// Told when a test raises one, which a wait that has begun cannot see otherwise.
    #[cfg(test)]
    raised: tokio::sync::Notify,
}

impl Signals {
    /// Watch the process's termination signals, when the runtime can.
    pub(crate) fn install() -> Arc<Self> {
        Arc::new(Self {
            watcher: tokio::sync::Mutex::new(SignalWatcher::install()),
            shutdown: AtomicBool::new(false),
            #[cfg(test)]
            raised: tokio::sync::Notify::new(),
        })
    }

    /// A surface already asked to leave, for a test of what that interrupts.
    #[cfg(test)]
    pub(crate) fn raised() -> Self {
        Self {
            watcher: tokio::sync::Mutex::new(None),
            shutdown: AtomicBool::new(true),
            #[cfg(test)]
            raised: tokio::sync::Notify::new(),
        }
    }

    /// A surface that owns no signal watcher, for a test with no process signals.
    #[cfg(test)]
    pub(crate) fn none() -> Self {
        Self {
            watcher: tokio::sync::Mutex::new(None),
            shutdown: AtomicBool::new(false),
            #[cfg(test)]
            raised: tokio::sync::Notify::new(),
        }
    }

    /// Ask the surface to leave, as a termination signal does.
    #[cfg(test)]
    pub(crate) fn raise(&self) {
        self.shutdown.store(true, Ordering::Release);
        self.raised.notify_waiters();
    }

    /// Whether a termination signal has already asked the surface to leave.
    pub(crate) fn shutdown_requested(&self) -> bool {
        self.shutdown.load(Ordering::Acquire)
    }

    /// Wait for a termination signal, or return at once when one already arrived.
    ///
    /// A closed channel counts as a request rather than a stream to spin on: the
    /// watcher cannot deliver another signal, and a surface that kept running would
    /// ignore every later one.
    pub(crate) async fn shutdown(&self) {
        if self.shutdown_requested() {
            return;
        }
        let mut watcher = self.watcher.lock().await;
        if self.shutdown_requested() {
            return;
        }
        match watcher.as_mut() {
            Some(watcher) => {
                let _ = watcher.recv().await;
            }
            #[cfg(test)]
            None => self.raised.notified().await,
            #[cfg(not(test))]
            None => std::future::pending::<()>().await,
        }
        self.shutdown.store(true, Ordering::Release);
    }
}

/// The app and the bell that has it drawn, for what goes on beside the loop.
#[derive(Clone)]
pub(crate) struct Board {
    app: Arc<Mutex<App>>,
    /// Told when something beside the loop changed what is to be shown.
    changed: Arc<Notify>,
    /// The texts of pages that wait for the person's editor.
    edits: Arc<Edits>,
}

/// A text of a page for the person to edit. Dropping `answer` says that it stays as it is.
pub(crate) struct Editing {
    pub(crate) text: String,
    pub(crate) answer: oneshot::Sender<std::result::Result<String, String>>,
}

#[derive(Default)]
struct Edits {
    waiting: Mutex<VecDeque<Editing>>,
    came: Notify,
}

impl Board {
    fn new(app: App) -> Self {
        Self {
            app: Arc::new(Mutex::new(app)),
            changed: Arc::default(),
            edits: Arc::default(),
        }
    }

    /// Have the loop open the person's editor on `text`, and answer what they saved, or why
    /// there is nothing. Only the loop can give the terminal away.
    async fn edited(&self, text: String) -> std::result::Result<String, String> {
        let (answer, answered) = oneshot::channel();
        self.edits
            .waiting
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .push_back(Editing { text, answer });
        self.edits.came.notify_one();
        let closed = || Err("the terminal is closing".to_owned());
        answered.await.unwrap_or_else(|_| closed())
    }

    pub(crate) fn app(&self) -> MutexGuard<'_, App> {
        self.app.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    fn ask_for_frame(&self) {
        self.changed.notify_one();
    }
}

/// What a command has for the prompt.
pub(crate) enum Filled {
    /// As if the person had typed it.
    Written(String),
    /// As if they had pasted it.
    Pasted(String),
}

/// The terminal, the app, and the keys, as a command sees them.
pub(crate) struct Shared {
    board: Board,
    screen: Mutex<Screen>,
    curls: crate::proof::Curls,
    terminal: Mutex<Tty>,
    keys: Mutex<Keyboard>,
    commands: Mutex<Vec<Arc<SlashCommandEntry>>>,
    adornments: Mutex<Vec<Arc<dyn PromptAdornment>>>,
    statuses: Mutex<Vec<Arc<dyn StatusContribution>>>,
    dictations: Mutex<Vec<Arc<dyn Dictation>>>,
    /// Set by a command that asked for a recording, until it has returned.
    dictate: AtomicBool,
    /// What a command has for the prompt, held until it has returned.
    fill: Mutex<Option<Filled>>,
    /// The first message of the session that a handoff opened, held until that is shown.
    handed: Mutex<Option<servo_agent_plugin_sdk::Input>>,
    /// The command level the surface was started on, kept so a replacement app
    /// shows what the first one was told to show.
    level: Mutex<CommandLevel>,
    host: FrontendHost,
    /// What was written and not sent in the sessions that are not on screen.
    drafts: Drafts,
    /// Where the session that is being opened is to be shown.
    places: Places,
    switched: Mutex<Option<Arc<dyn SessionHandle>>>,
    /// Set while `switch_to` waits for the manager.
    opening: AtomicBool,
    /// Set by a warning from a command, until the loop has looked.
    warned: AtomicBool,
    /// Turns a command asked to send, held until the command has returned.
    submitted: Submitted,
    /// The reply a command floated a box for, held until the command has returned.
    parked: Mutex<Option<BoxFuture<'static, Result<String>>>>,
    frames: Mutex<Frames>,
    /// Told when the process is to stop, which it does once the terminal was given back.
    stop_asked: Notify,
    /// Whether that is for the key, which stops all that the shell started with the process.
    stops_its_job: AtomicBool,
    /// Whether the person is at the terminal, by all that it has reported.
    presence: Mutex<Presence>,
    /// What the terminal was sent to tell the person something.
    #[cfg(test)]
    told: Mutex<Vec<String>>,
    /// What the next copy comes to, since a test leaves the machine's clipboard alone.
    #[cfg(test)]
    pub(crate) copying: Mutex<Option<BoxFuture<'static, std::result::Result<Copied, String>>>>,
    /// Every frame drawn, as the text it showed, and a blank one for the terminal given
    /// back.
    #[cfg(test)]
    drawn: Mutex<Vec<String>>,
}

impl Shared {
    /// The surface, before the first frame is drawn.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        app: App,
        screen: Screen,
        terminal: Tty,
        keys: Option<Events>,
        commands: Vec<Arc<SlashCommandEntry>>,
        adornments: Vec<Arc<dyn PromptAdornment>>,
        host: FrontendHost,
    ) -> Self {
        let level = app.commands;
        let app = adopted(app, &commands, level);
        Self {
            board: Board::new(app),
            screen: Mutex::new(screen),
            curls: crate::proof::Curls::here(),
            terminal: Mutex::new(terminal),
            keys: Mutex::new(Keyboard::reading(keys)),
            commands: Mutex::new(commands),
            adornments: Mutex::new(crate::adornments::merged(adornments)),
            statuses: Mutex::new(Vec::new()),
            dictations: Mutex::new(Vec::new()),
            dictate: AtomicBool::new(false),
            fill: Mutex::default(),
            handed: Mutex::default(),
            level: Mutex::new(level),
            host,
            drafts: Drafts::default(),
            places: Places::default(),
            switched: Mutex::new(None),
            opening: AtomicBool::new(false),
            warned: AtomicBool::new(false),
            submitted: Submitted::default(),
            parked: Mutex::new(None),
            frames: Mutex::new(Frames::new()),
            stop_asked: Notify::new(),
            stops_its_job: AtomicBool::new(false),
            presence: Mutex::new(Presence::new(Instant::now())),
            #[cfg(test)]
            told: Mutex::new(Vec::new()),
            #[cfg(test)]
            copying: Mutex::new(None),
            #[cfg(test)]
            drawn: Mutex::new(Vec::new()),
        }
    }

    /// The next text of a page to edit. Nothing is lost when this is dropped.
    pub(crate) async fn edit_asked(&self) -> Editing {
        loop {
            let next = self
                .board
                .edits
                .waiting
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .pop_front();
            if let Some(next) = next {
                return next;
            }
            self.board.edits.came.notified().await;
        }
    }

    /// Write `draft` in the person's editor, with the terminal theirs while it runs.
    ///
    /// The editor is told apart from the other failures by what the person can do
    /// about it: there is none to run, which is the one with a hint.
    ///
    /// Nothing here reads the terminal meanwhile, or the editor would lose keys to it. The
    /// end-to-end editors never read what is typed: open the line, and a note of `/memory`,
    /// with `EDITOR=vi` by hand after changing this path.
    pub(crate) async fn edit(&self, draft: &str) -> std::result::Result<Edited, (String, String)> {
        self.with_editor(
            async |editor| editor::run(editor, draft).await,
            "check $VISUAL/$EDITOR names an editor that can start and save the draft file, then try again",
        )
        .await
    }

    /// Open `file` at `line` in the person's editor, as [`Shared::edit`] opens a draft.
    pub(crate) async fn edit_file(
        &self,
        file: &Path,
        line: Option<u64>,
    ) -> std::result::Result<Edited, (String, String)> {
        self.with_editor(
            async |editor| editor::open(editor, file, line).await,
            "check $VISUAL/$EDITOR names an editor that can start",
        )
        .await
    }

    /// Run `work` with the person's editor and with the terminal given to it. `hint` is
    /// what to do when it could not be run.
    async fn with_editor(
        &self,
        work: impl AsyncFnOnce(&str) -> std::result::Result<Edited, String>,
        hint: &str,
    ) -> std::result::Result<Edited, (String, String)> {
        let Some(editor) = editor::resolve(|name| std::env::var(name).ok()) else {
            return Err((
                "neither $VISUAL nor $EDITOR names an editor".to_owned(),
                "set one, such as EDITOR=vi, and start servo again".to_owned(),
            ));
        };
        let edited = self.lent(work(&editor)).await.map_err(|problem| {
            (
                problem,
                "restart the terminal or run servo from one that supports suspending, then open the editor again".to_owned(),
            )
        })?;
        edited.map_err(|problem| (problem, hint.to_owned()))
    }

    /// Do `work` with the terminal given up to it, or say why it could not be taken back.
    pub(crate) async fn lent<T>(
        &self,
        work: impl Future<Output = T>,
    ) -> std::result::Result<T, String> {
        self.hear_page().await;
        let paused = self.keys_wait().await;
        self.screen
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .suspend();
        let done = work.await;
        let resumed = self
            .screen
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .resume();
        drop(paused);
        self.presence().edited(Instant::now());
        // What the surface drew is not what the terminal shows now, so the next
        // frame is drawn in full rather than as the difference from one that left.
        // Both buffers are emptied by swapping twice: `Terminal::clear` asks the
        // terminal where its cursor is first, which a terminal that does not answer
        // makes wait out a timeout and then give up before it has reset anything.
        {
            let mut terminal = self
                .terminal
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            terminal.swap_buffers();
            terminal.swap_buffers();
        }
        match resumed {
            Ok(()) => Ok(done),
            Err(error) => Err(format!("the terminal could not be taken back: {error}")),
        }
    }

    /// A surface that draws into nothing and owns no terminal, for a test that
    /// drives what the loop does without a person at a keyboard.
    #[cfg(test)]
    pub(crate) fn detached(app: App, sessions: Arc<dyn Sessions>) -> Self {
        Self::detached_with(app, FrontendHost::new(sessions))
    }

    /// A detached surface over a full host, for a test that needs the optional
    /// capabilities as well as the session set.
    #[cfg(test)]
    pub(crate) fn detached_with(app: App, host: FrontendHost) -> Self {
        Self::new(
            app,
            Screen::untaken(),
            nowhere(),
            None,
            Vec::new(),
            Vec::new(),
            host,
        )
    }

    /// The app, for a caller that might be holding nothing else.
    pub(crate) fn app(&self) -> MutexGuard<'_, App> {
        self.board.app()
    }

    /// Ask the terminal how it reports keys, once the first frame is up.
    ///
    /// Nothing here waits for the answer: whoever reads the next key takes it in first.
    pub(crate) fn ask_terminal(&self) {
        let mut keys = self.keys();
        self.ask_page(&mut keys);
        keys.ask();
    }

    /// Ask the terminal what page it has, when that is due.
    fn ask_page(&self, keys: &mut Keyboard) {
        if keys.daylight.asks() {
            self.screen
                .lock()
                .unwrap_or_else(|poison| poison.into_inner())
                .tell(crate::daylight::ASK);
        }
    }

    /// Know that this terminal says what page it has, for a theme that follows it.
    pub(crate) fn follow_page(&self) {
        self.keys().daylight.begin();
        self.app().follow_page();
    }

    /// Have the tab say that the session called `title` stands as `stands` does.
    pub(crate) fn name_tab(&self, takes: Takes, title: Option<&str>, stands: Stands) {
        let name = crate::tab::name(stands, title, &self.app().cwd);
        let screen = self
            .screen
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        // One that is not this surface's is not told, so nothing may count as said.
        if screen.is_taken() {
            screen.tell(&crate::tab::says(takes, name, stands));
        }
    }

    fn keys(&self) -> MutexGuard<'_, Keyboard> {
        self.keys
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    pub(crate) fn presence(&self) -> MutexGuard<'_, Presence> {
        self.presence
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// Know which terminal this is.
    pub(crate) fn is_in(&self, known: Known) {
        self.presence().is_in(known);
    }

    /// Whether the person is looking elsewhere at `now`.
    pub(crate) fn away(&self, now: Instant) -> bool {
        self.presence().away(now)
    }

    /// Have the terminal say `notice` of the session called `title` by `method`.
    pub(crate) fn tell(
        &self,
        method: NotifyMethod,
        title: Option<&str>,
        notice: &OwnerNotice,
        id: &str,
    ) {
        let known = self.presence().known();
        let Some(sequence) = known.says(method, title, notice, id) else {
            return;
        };
        self.screen
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .tell(&sequence);
        #[cfg(test)]
        self.told
            .lock()
            .expect("the record is not poisoned")
            .push(sequence);
    }

    /// What the terminal was sent to tell the person something, once each.
    #[cfg(test)]
    pub(crate) fn told(&self) -> Vec<String> {
        std::mem::take(&mut *self.told.lock().expect("the record is not poisoned"))
    }

    /// Have the loop draw what changed, which it does at its next tick: a command that
    /// prints a hundred lines is one frame, as a reply that comes in a hundred pieces is.
    pub(crate) fn ask_for_frame(&self) {
        self.board.ask_for_frame();
    }

    /// Wait until something beside the loop asked for a frame.
    pub(crate) async fn frame_asked(&self) {
        self.board.changed.notified().await;
    }

    /// Give the terminal back for good, whatever still holds this surface.
    ///
    /// A terminal that was asked something and has not answered would print its answer
    /// at the shell's prompt, so the answer is waited for, though not for long.
    pub(crate) async fn give_back(&self) {
        let answered = poll_fn(|cx| pin!(self.keys().answer()).poll(cx));
        let _ = tokio::time::timeout(REPLY, answered).await;
        self.hear_page().await;
        // What is typed from here on is for the shell.
        let paused = self.keys_wait().await;
        self.keys().leave_to(paused);
        self.screen
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .restore();
        #[cfg(test)]
        self.drawn
            .lock()
            .expect("the record is not poisoned")
            .push(String::new());
    }

    /// Have nothing here read the terminal until what this answers is dropped.
    async fn keys_wait(&self) -> Option<crate::reader::Paused> {
        let paused = self.keys().pause();
        let paused = tokio::time::timeout(REPLY, paused).await;
        paused.ok().flatten()
    }

    /// Wait for what the terminal was asked of its page, though not for long.
    async fn hear_page(&self) {
        let heard = poll_fn(|cx| pin!(self.keys().hear_page()).poll(cx));
        let _ = tokio::time::timeout(REPLY, heard).await;
    }

    /// How much of a command every app from the next one on shows.
    pub(crate) fn set_level(&self, level: CommandLevel) {
        *self
            .level
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = level;
    }

    /// Observe the build's plugin statuses, already in display order.
    pub(crate) fn set_statuses(&self, statuses: Vec<Arc<dyn StatusContribution>>) {
        *self
            .statuses
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = statuses;
    }

    /// The source of spoken text, when a plugin installed one.
    pub(crate) fn dictation(&self) -> Option<Arc<dyn Dictation>> {
        self.dictations
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .first()
            .cloned()
    }

    /// Whether the command that has returned asked for a recording.
    pub(crate) fn take_dictate(&self) -> bool {
        self.dictate.swap(false, Ordering::AcqRel)
    }

    /// Keep `what` for the prompt until the command has returned.
    fn fills(&self, what: Filled) -> Result<()> {
        if !self.app().beneath_modal(|app| app.input.is_empty()) {
            return Err(Error::Invalid(
                "something is in the prompt already".to_owned(),
            ));
        }
        seen::done();
        *self
            .fill
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some(what);
        Ok(())
    }

    /// What the command that has returned had for the prompt.
    pub(crate) fn take_fill(&self) -> Option<Filled> {
        self.fill
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take()
    }

    /// The first status a plugin reports, as a single clean line.
    fn current_status(&self) -> Option<String> {
        let statuses = self
            .statuses
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        first_status(&statuses)
    }

    /// Whether a plugin reports something other than what the last frame showed,
    /// which is what makes a status that starts or ends on an idle surface draw.
    pub(crate) fn plugin_status_changed(&self) -> bool {
        let status = self.current_status();
        self.app().plugin_status != status
    }

    /// Show what the app now holds, taking the terminal back first if it was given
    /// away.
    ///
    /// Only the loop calls this, and it is the one place that has to know the terminal
    /// may not be this surface's any more. A panic of a hook or a command is caught
    /// upstream and the hook it ran gave the terminal back on its way, which leaves the
    /// surface drawing on the shell's screen in cooked mode.
    /// The alternate screen that comes back is blank, so the frame is drawn in full
    /// rather than over what is not there.
    pub(crate) fn draw(&self) -> Result<()> {
        let plugin_status = self.current_status();
        let mut app = self.app();
        app.plugin_status = plugin_status;
        let mut screen = self
            .screen
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let mut terminal = self
            .terminal
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let drawing = DRAWING.begin();
        if screen.reclaim() {
            // Not `clear`, which asks the terminal where the cursor is: the keyboard's
            // reader can take the answer, and two seconds without one end the surface.
            let size = terminal.size().map_err(terminal_error)?;
            terminal.resize(size.into()).map_err(terminal_error)?;
        }
        let mut settled = view::Settled::default();
        let mut more = false;
        let mut turning = false;
        // A frame in an untraced run is not timed at all: two clock reads and a
        // lock per frame to measure something nobody subscribed to is a cost the
        // sixty-first of the second pays for the first.
        let began = traced().then(Instant::now);
        let adornments = self
            .adornments
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        terminal
            .draw(|frame| {
                app.bring_agents_forward();
                #[cfg(not(test))]
                crate::pictures::spinner::colored(app.palette.ground().is_some());
                let mut view = View::from(&*app);
                view.adornments = &adornments;
                settled = view::draw(frame, &view);
                #[cfg(test)]
                self.record(frame.buffer_mut());
                // Last, so whatever was drawn over a link has taken its place.
                crate::links::link(frame.buffer_mut(), || view::numbers(&view));
                crate::proof::curl(frame.buffer_mut(), &app.palette, self.curls);
                // Ahead of the frame, which is written when this returns.
                let (pictures, unsent) =
                    crate::pictures::show(frame.buffer_mut(), &self.board.changed);
                more = unsent;
                if !pictures.is_empty() {
                    screen.tell(&pictures);
                }
                let (frames, images) =
                    crate::pictures::spinner::turn(frame.buffer_mut(), app.palette.ground());
                turning = images;
                if !frames.is_empty() {
                    screen.tell(&frames);
                }
            })
            .map_err(terminal_error)?;
        drop(drawing);
        io::Write::flush(terminal.backend_mut()).map_err(terminal_error)?;
        if more {
            self.ask_for_frame();
        }
        screen.point(app.caret());
        screen.hand(app.hover.is_some());
        if let Some(began) = began {
            self.frames().drawn(began.elapsed());
        }
        // The draw is the only place that measures the transcript, so the row it
        // settled on and whether it stayed at the bottom come back here rather
        // than being guessed at from a keypress.
        app.settle(settled);
        app.turning_marks = turning;
        Ok(())
    }

    /// The next key, paste, or resize, or `None` once the terminal is gone.
    ///
    /// The keyboard is locked while it is looked at and not while it is waited for, and a
    /// wait that is dropped loses nothing: what has been read is handed over in the same
    /// look.
    pub(crate) async fn next_key(&self) -> Option<Input> {
        let mut waited = false;
        let event = poll_fn(|cx| {
            let mut keys = self.keys();
            if let Some(reports_keys) = ready!(pin!(keys.answer()).poll(cx)) {
                self.screen
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .hear_keyboard(reports_keys);
            }
            let event = pin!(keys.next()).poll(cx);
            // Looked at once before it is waited for, which is what tells a key that was
            // there from one still to be typed.
            if event.is_pending() && !waited && keys.is_through() {
                waited = true;
                self.app().caught_up();
            }
            self.ask_page(&mut keys);
            let turned = keys.daylight.take_changed();
            drop(keys);
            if turned {
                self.app().follow_page();
                self.ask_for_frame();
            }
            event
        })
        .await?;
        // Only what was typed counts: a resize, a focus change, a mouse report and a key
        // going back up are the terminal talking to itself, and timing them would report a
        // keystroke nobody made.
        let typed = typed(&event);
        // Here, where every reader passes: one that waits for the session to open drops the
        // report, and a terminal says it once.
        self.presence().heard(&event, typed, Instant::now());
        if typed {
            self.frames().input();
        }
        if let Some(breaks) = crate::pace::writes(&event) {
            self.app().keyed_now(breaks);
        }
        Some(event)
    }

    /// Put one item of the session's stream into the app, and say whether it
    /// changed anything the screen would show.
    ///
    /// The delta clock starts when the session handed the event over, not when
    /// this line runs: an event that waited in the fanout while the loop was
    /// elsewhere waited there, and timing it from here would report that the surface
    /// drew it sooner than it could have.
    pub(crate) fn fold(&self, item: StreamItem) -> bool {
        let queued_at_unix_us = match &item {
            StreamItem::Event {
                queued_at_unix_us, ..
            } => *queued_at_unix_us,
            StreamItem::Lagged { .. } | _ => None,
        };
        self.frames().delta(queued_at_unix_us);
        self.app().apply(item)
    }

    /// What waits for the person until they open it, as the first plugin with one says.
    pub(crate) fn waiting(&self) -> Option<servo_agent_plugin_sdk::Waiting> {
        let held = self.adornments.lock();
        let held = held.unwrap_or_else(|poison| poison.into_inner()).clone();
        held.iter().find_map(|adornment| adornment.waits())
    }

    /// Whether a plugin contributed prompt adornments, which may draw from the
    /// tick and so need the idle tick to keep drawing.
    pub(crate) fn plugin_adornments(&self) -> bool {
        let held = self
            .adornments
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        held.len() > crate::adornments::builtin_slice().len()
    }

    /// A batch of replayed items was folded at `at`, so the frame that draws
    /// them is timed from the fold rather than from the loop reading them.
    pub(crate) fn folded_at(&self, at: Instant) {
        self.frames().folded(at);
    }

    /// The session is open and this surface shows it, so its frames are ready ones.
    pub(crate) fn attached(&self) {
        self.frames().attached();
    }

    /// What the surface's timings are measured against.
    fn frames(&self) -> MutexGuard<'_, Frames> {
        self.frames
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
    }

    /// The session a command asked to be shown instead of this one.
    pub(crate) fn take_switch(&self) -> Option<Arc<dyn SessionHandle>> {
        self.switched
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take()
    }

    /// Keep `session`, which was opened and that nobody will see, for whoever leaves to
    /// close.
    pub(crate) fn keep_unshown(&self, session: Arc<dyn SessionHandle>) {
        *self
            .switched
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some(session);
    }

    /// Whether a session is being opened for a command. The manager may be
    /// creating a worktree off this thread, which dropping the command would not
    /// stop, so nothing cancels it until the manager answers.
    pub(crate) fn opening(&self) -> bool {
        self.opening.load(Ordering::Acquire)
    }

    /// Whether a warning was given since this was last asked.
    pub(crate) fn take_warned(&self) -> bool {
        self.warned.swap(false, Ordering::AcqRel)
    }

    /// Put away a session a command opened that will never be shown. What it does may be
    /// older than its opening, so it goes on where it can.
    pub(crate) async fn discard(&self, session: Arc<dyn SessionHandle>) {
        let sessions = self.host.sessions();
        let closed = match session.activity().surfaces {
            Some(_) => sessions.leave(session, EndReason::Completed).await,
            None => sessions.close(session, EndReason::Completed).await,
        };
        if let Err(error) = closed {
            let hint = crate::error_hint::hint(
                &error,
                "quit Servo to release it, then /resume it if it is needed",
            );
            self.app().warning(
                format!("a session that was opened could not be closed: {error}"),
                hint,
            );
        }
    }

    /// The turns the command that just ran asked to send, in the order it asked.
    pub(crate) fn take_submitted(&self) -> Vec<String> {
        self.submitted.take()
    }

    /// The line that is shown for them, when it is not the one that was typed.
    pub(crate) fn take_submitted_line(&self) -> Option<String> {
        self.submitted.take_line()
    }

    /// Copy something, and say what came of it in a few words.
    pub(crate) async fn copy_words(&self, copying: &Copying) -> String {
        let what = copying.what;
        let (text, _) = clipboard::plain(&copying.text);
        match self.copy(&text).await {
            Ok(Copied::Tool(_)) => format!("Copied {what}"),
            // Short, as the first one has to leave room for what it teaches.
            Ok(Copied::Terminal) if what == crate::selecting::SELECTION => {
                "Asked the terminal to copy it".to_owned()
            }
            Ok(Copied::Terminal) => format!("Asked the terminal to copy {what}"),
            Err(error) => format!("Could not copy {what}: {error}"),
        }
    }

    #[cfg(not(test))]
    async fn copy(&self, text: &str) -> std::result::Result<Copied, String> {
        clipboard::copy(text).await
    }

    #[cfg(test)]
    async fn copy(&self, _: &str) -> std::result::Result<Copied, String> {
        let copying = self.copying.lock().unwrap().take();
        copying.expect("the test says what a copy comes to").await
    }

    /// The reply the command that just ran floated a box for, which the loop owns
    /// from here on.
    pub(crate) fn take_aside(&self) -> Option<BoxFuture<'static, Result<String>>> {
        self.parked
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .take()
    }

    /// Put a different session's app up, after a switch.
    ///
    /// The app that replaces this one is `App::new` again, so it is given the
    /// completion list the way the first one was: a switch is a different
    /// session, not a different set of commands. It is not a different person either, so
    /// the line they are writing goes on in it ([`App::take_over`]).
    pub(crate) fn replace(&self, app: App) {
        let commands = self
            .commands
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        let level = *self
            .level
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let mut app = adopted(app, &commands, level);
        let mut slot = self.app();
        app.take_over(&mut slot);
        *slot = app;
    }

    /// The blocks the app gained since `before`, taken off it.
    ///
    /// A switch replaces the app, so what the command said while it was opening
    /// the session — a torn log it repaired, a line it could not act on — would go
    /// with the app it was said in. Taking them off here is what carries them
    /// across.
    pub(crate) fn take_since(&self, before: usize) -> Vec<Block> {
        let mut app = self.app();
        if before >= app.blocks.end() {
            return Vec::new();
        }
        let before = before.max(app.blocks.start());
        app.blocks.split_off(before)
    }

    /// What a command completing its arguments reads through.
    pub(crate) fn reading(&self) -> crate::offers::Reading {
        crate::offers::Reading {
            host: self.host.clone(),
            docs: self.slash_docs(),
        }
    }

    /// The command `name` routes to, by its own name or by an alias.
    pub(crate) fn find(&self, name: &str) -> Option<Arc<SlashCommandEntry>> {
        let commands = self
            .commands
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        named(&commands, name).cloned()
    }

    /// Open the session that `to` names, for the loop to show once what asked for it is over.
    pub(crate) async fn open(&self, to: SwitchTo) -> Result<Switched> {
        let sessions = self.host.sessions();
        let opening = Raised::new(&self.opening);
        let opened = match to {
            SwitchTo::Stored(stored) => {
                sessions
                    .resume(ResumeOpts::new(ResumeTarget::Id(stored.id), here()?))
                    .await?
            }
            SwitchTo::New(new) => {
                let mut opts = CreateOpts::none();
                opts.cwd = new.cwd;
                opts.worktree = new.worktree;
                opts.purpose = new.purpose;
                opts.read_only = new.read_only;
                opts.only_command = new.only_command;
                opts.handed_off_from = new.handed_off_from;
                opts.model = new.model;
                let effort = new
                    .effort
                    .map(servo_agent_plugin_sdk::ReasoningEffort::parse);
                opts.open.effort = effort.transpose()?;
                let opened = sessions.create(opts).await?;
                if let Some(mode) = new.mode {
                    self.in_mode(&opened.session, mode).await?;
                }
                if let Some(first) = new.first {
                    self.hands(
                        servo_agent_plugin_sdk::Input::new(first.text).typed_as(first.typed),
                    );
                }
                opened
            }
            SwitchTo::Aside(aside) => {
                drop(opening);
                let library = self.library().ok_or_else(|| {
                    Error::Invalid("this terminal has no sessions in the background".to_owned())
                })?;
                let cwd = aside.session.cwd.clone();
                let id = library.start(aside.session, &aside.task).await?;
                return Ok(Switched::new(id).with_cwd(cwd));
            }
            _ => {
                return Err(Error::Invalid(
                    "this surface cannot open what the command asked for".to_owned(),
                ));
            }
        };
        drop(opening);
        Ok(self.shows_next(opened).await)
    }

    /// Keep the session that was `opened` for the loop to show, and say what there is to say
    /// about opening it.
    async fn shows_next(&self, opened: Opened) -> Switched {
        for warning in &opened.warnings {
            self.warn(warning);
        }
        if let Some(agent) = opened.agent {
            let place = Place::of_agent(agent);
            self.places().set(&opened.session.id(), Some(place));
        }
        let switched = Switched::new(opened.session.id()).with_cwd(opened.session.cwd());
        // Held until the loop has caught up: the session is open here and shown
        // there, and the loop is the one that can close what it replaces.
        let unshown = self
            .switched
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .replace(opened.session);
        if let Some(unshown) = unshown {
            self.discard(unshown).await;
        }
        seen::done();
        switched
    }

    /// Where the stored session `id` works, when its project may have to be asked about: one
    /// that runs has settled that.
    async fn works_in(&self, id: &str) -> Option<PathBuf> {
        let running = self.host.library()?.running().await.unwrap_or_default();
        if running.iter().any(|session| session.id.as_str() == id) {
            return None;
        }
        let all = ListFilter::all().with_limit(usize::MAX);
        let listed = self.host.sessions().list(all).await.ok()?;
        // The start of an id is enough for the store, which refuses one that two have.
        let mut entries = listed.entries.into_iter();
        let named = entries.find(|meta| meta.id.as_str().starts_with(id))?;
        Some(PathBuf::from(named.cwd))
    }

    /// Settle what a session in `dir` may be given of its project, asking the person when
    /// that has to be. It is an error when they say no.
    pub(crate) async fn settle_in(&self, dir: &Path) -> Result<()> {
        let Some(control) = self.host.control() else {
            return Ok(());
        };
        let answer = match control.startup_in(dir).await? {
            StartupStep::Ready(answer) => *answer,
            StartupStep::Ask(question) => {
                seen::asked();
                let (reply, answered) = oneshot::channel();
                self.app().asking_here(question, reply);
                self.ask_for_frame();
                // Nobody is there to say yes any more.
                let accept = answered.await.unwrap_or(false);
                control.answer_startup(accept).await?
            }
            _ => {
                return Err(Error::Invalid(
                    "this surface does not know what the session asks for".to_owned(),
                ));
            }
        };
        for warning in &answer.warnings {
            self.warn(warning);
        }
        match answer.proceed {
            true => Ok(()),
            false => Err(Error::Invalid(NOT_TRUSTED.to_owned())),
        }
    }

    /// What was written and not sent in the sessions that are not on screen.
    pub(crate) fn drafts(&self) -> Drafts {
        self.drafts.clone()
    }

    /// Where the session that is being opened is to be shown.
    pub(crate) fn places(&self) -> &Places {
        &self.places
    }

    /// What brings a setup from other tools, on the computer that has one.
    pub(crate) fn imports(&self) -> Option<Arc<dyn ImportAdmin>> {
        self.host.imports()
    }

    /// Every session there is, when the host can say.
    pub(crate) fn library(&self) -> Option<Arc<dyn SessionLibrary>> {
        self.host.library()
    }

    /// Put `shown` up and wait at it, for as long as the caller goes on waiting.
    pub(crate) async fn wait_at<T>(&self, shown: Shown, answer: impl Future<Output = T>) -> T {
        // Declared first, so it goes last: what is up counts as abandoned once `answer`
        // has let go of its end of the channel.
        let _down = Down(&self.board);
        self.app().show_modal(shown);
        self.ask_for_frame();
        answer.await
    }

    /// Show `offers` until something is chosen, asking `session` for them again when the
    /// person wants that.
    async fn models_screen(
        &self,
        offers: ModelOffers,
        adds: bool,
        on: Option<&str>,
        session: Option<Arc<dyn SessionHandle>>,
    ) -> Option<models::Outcome> {
        let (heard, mut keys) = mpsc::unbounded_channel();
        let shown = {
            let height = self.height();
            let app = self.app();
            let mut screen =
                Models::open(Arc::clone(&app.keymap), offers, height).with_adding(adds);
            if let Some(provider) = on {
                screen = screen.on(provider);
            }
            Shown::Models {
                screen: Box::new(screen),
                heard,
            }
        };
        let answer = async move {
            let mut asking = OptionFuture::default();
            loop {
                tokio::select! {
                    key = keys.recv() => match key {
                        Some(models::Outcome::Refresh) => {
                            let session = session.clone();
                            asking = Some(Box::pin(async move {
                                match session {
                                    Some(session) => session.models(true).await,
                                    None => Err(Error::Other("there is no session to ask".to_owned())),
                                }
                            }))
                            .into();
                        }
                        answer => return answer,
                    },
                    Some(offers) = &mut asking => {
                        asking = OptionFuture::default();
                        let offers = offers.map_err(|error| {
                            format!("The models could not be refreshed: {error}")
                        });
                        self.app().models_offered(offers);
                        self.ask_for_frame();
                    }
                }
            }
        };
        self.wait_at(shown, answer).await
    }

    /// Open the box on `start` and wait for a row to be taken.
    ///
    /// Nothing is printed first: what is offered is the box, and the transcript keeps the
    /// turn that asked. The preview runs here and with no lock held: it is the caller's,
    /// and it shows what it does through this surface's own services.
    async fn choose(
        &self,
        title: &str,
        items: Vec<PickItem>,
        start: usize,
        preview: Option<&(dyn Fn(usize) + Send + Sync)>,
    ) -> Option<usize> {
        seen::asked();
        let (heard, mut rows) = mpsc::unbounded_channel();
        let taken = async move {
            while let Some(row) = rows.recv().await {
                match row {
                    Row::Taken(row) => return Some(row),
                    Row::Marked(row) => {
                        if let Some(preview) = preview {
                            preview(row);
                        }
                    }
                }
            }
            None
        };
        let chosen = if items.is_empty() {
            None
        } else {
            let mut picker = Picker::new(title, items, picker::room(self.height())).at(start);
            // The person may be in the middle of the next line, whose letters and `Enter`
            // are no answer to a list that comes up under them.
            if self.app().released {
                picker = picker.under_typing();
            }
            self.wait_at(Shown::List { picker, heard }, taken).await
        };
        if chosen.is_none() {
            seen::refused();
        }
        chosen
    }

    /// Show the `/keybinds` screen, narrowed to `filter`, until it is closed.
    pub(crate) async fn keybinds(&self, filter: &str) {
        let height = self.height();
        let (keymap, vim) = {
            let app = self.app();
            (Arc::clone(&app.keymap), app.hands.is_some())
        };
        let editor = Editor::open(keymap, history::home(), filter, height).with_vim(vim);
        let (heard, closed) = oneshot::channel();
        let shown = Shown::Keybinds {
            editor: Box::new(editor),
            heard,
        };
        if self.wait_at(shown, closed).await.is_ok() {
            seen::done();
        }
    }

    /// Show the `/help` screen, until it is closed. `redact` hides what the session would
    /// not show, since a file can say anything of itself.
    pub(crate) async fn help(&self, redact: impl Fn(&str) -> String) {
        let clean = |text: &str| redact(&servo_agent_plugin_sdk::display_safe(text));
        let (heard, closed) = oneshot::channel();
        let shown = Shown::Help {
            screen: Box::new(crate::help::Screen::new(self.slash_docs(), &clean)),
            heard,
        };
        if self.wait_at(shown, closed).await.is_ok() {
            seen::done();
        }
    }

    /// How many rows the terminal has, for a box that has to be sized before the
    /// frame that draws it is built.
    ///
    /// The view sizes everything from the frame it is given; a box that scrolls is
    /// moved through between frames, so it needs the height a frame early. The
    /// terminal is asked once, and a resize keeps it true after that.
    pub(crate) fn height(&self) -> u16 {
        self.terminal
            .lock()
            .map(|terminal| terminal.size().map_or(DEFAULT_ROWS, |size| size.height))
            .unwrap_or(DEFAULT_ROWS)
    }
}

/// How long to wait before a project that is still being read is asked again.
const READING: Duration = Duration::from_millis(200);

/// The files that finish `typed`. One that is asked `again` has a moment first.
fn find_files(
    session: Option<Arc<dyn SessionHandle>>,
    typed: String,
    again: bool,
) -> BoxFuture<'static, Completions> {
    async move {
        if again {
            tokio::time::sleep(READING).await;
        }
        match session {
            // One that cannot say has none to offer.
            Some(session) => session.complete(&typed).await.unwrap_or_default(),
            None => Completions::default(),
        }
    }
    .boxed()
}

/// Turns a command has asked the surface to send.
///
/// They wait here until the command returns: a command that fails after asking
/// has sent nothing, and the loop is what knows whether it did.
#[derive(Debug, Default)]
struct Submitted {
    turns: Mutex<Vec<String>>,
    line: Mutex<Option<String>>,
}

impl Submitted {
    fn push(&self, text: String) {
        self.turns
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .push(text);
    }

    fn take(&self) -> Vec<String> {
        let mut turns = self.turns.lock().unwrap_or_else(|p| p.into_inner());
        std::mem::take(&mut *turns)
    }

    fn show(&self, line: String) {
        *self.line.lock().unwrap_or_else(|p| p.into_inner()) = Some(line);
    }

    fn take_line(&self) -> Option<String> {
        self.line.lock().unwrap_or_else(|p| p.into_inner()).take()
    }
}

/// The command `name` routes to, by its own name or by an alias.
pub(crate) fn named<'a>(
    commands: &'a [Arc<SlashCommandEntry>],
    name: &str,
) -> Option<&'a Arc<SlashCommandEntry>> {
    commands
        .iter()
        .find(|command| command.name() == name || command.aliases().contains(&name))
}

#[async_trait]
impl FrontendServices for Shared {
    fn machine(&self) -> Option<Arc<Machine>> {
        self.app().machine.clone()
    }

    fn print(&self, markdown: &str) {
        seen::printed();
        self.app()
            .said(&servo_agent_plugin_sdk::tilde_said(markdown));
        self.ask_for_frame();
    }

    fn warn(&self, warning: &Warning) {
        self.warned.store(true, Ordering::Release);
        // The command being run is the only one that can have said it is compacting,
        // and one that has warns only to say that failed.
        self.app().by_command(|app| {
            app.compaction_failed(
                Compactor::Command,
                warning.message.clone(),
                warning.hint.clone(),
            );
        });
        self.ask_for_frame();
    }

    fn notice(&self, kind: NoticeKind, message: &str) {
        match kind {
            NoticeKind::Compaction => {
                // A compaction, or nothing to compact: either way the context is as asked.
                seen::done();
                self.app()
                    .by_command(|app| app.compacted(Compactor::Command, message));
            }
            NoticeKind::Feedback => {
                let mut app = self.app();
                if let Some(screen) = &mut app.diff {
                    screen.told(message, false);
                }
                if let Some(screen) = &mut app.cost {
                    screen.told(message, false);
                }
                app.by_command(|app| app.feedback(message));
            }
            NoticeKind::Goal(note) => {
                self.app().by_command(|app| app.goal(note, message));
            }
            NoticeKind::Plan(note) => {
                self.app()
                    .by_command(|app| app.note(crate::app::NoteKind::Plan(note), message));
            }
            _ => return,
        }
        self.ask_for_frame();
    }

    fn progress(&self, kind: NoticeKind, message: &str) {
        if kind == NoticeKind::Compaction {
            self.app()
                .by_command(|app| app.compaction_running(Compactor::Command, message));
            self.ask_for_frame();
        }
    }

    fn done(&self) {
        seen::done();
    }

    /// Ask, and give back what was typed up to Enter.
    ///
    /// An empty line, Escape, or ctrl-c is no answer at all: the command that
    /// asked says what it does with nothing, and `/model` with nothing changes
    /// nothing.
    async fn ask(&self, question: &str) -> Result<String> {
        seen::asked();
        self.app().by_command(|app| app.question(question));
        let (heard, answer) = oneshot::channel();
        let aside = Box::default();
        let answer = self.wait_at(Shown::Ask { aside, heard }, answer).await;
        if answer.is_err() {
            seen::refused();
        }
        Ok(answer.unwrap_or_default())
    }

    /// Choose one of the rows, with the keys a list takes rather than a number
    /// typed into the prompt.
    async fn pick(&self, title: &str, items: Vec<PickItem>) -> Result<Option<usize>> {
        Ok(self.choose(title, items, 0, None).await)
    }

    async fn pick_previewing(
        &self,
        title: &str,
        items: Vec<PickItem>,
        start: usize,
        preview: &(dyn Fn(usize) + Send + Sync),
    ) -> Result<Option<usize>> {
        Ok(self.choose(title, items, start, Some(preview)).await)
    }

    /// Ask for the inputs in the prompt field's place, with the files of the project to choose
    /// from.
    async fn fill_in(&self, form: InputForm) -> Result<FilledInputs> {
        seen::asked();
        let (heard, mut keys) = mpsc::unbounded_channel();
        let shown = {
            let app = self.app();
            let fill = Fill::open(Arc::clone(&app.keymap), form);
            if let Some(typed) = fill.wanted() {
                let _ = heard.send(fill::Outcome::Files(typed));
            }
            Shown::Inputs {
                fill: Box::new(fill),
                heard,
            }
        };
        let session = seen::acts_on();
        let answer = async move {
            let mut looking = OptionFuture::default();
            let mut typed = String::new();
            loop {
                tokio::select! {
                    key = keys.recv() => match key? {
                        fill::Outcome::Files(wanted) => {
                            typed = wanted;
                            looking = Some(find_files(session.clone(), typed.clone(), false)).into();
                        }
                        fill::Outcome::Done(filled) => return Some(filled),
                        fill::Outcome::Stay => {}
                    },
                    Some(offered) = &mut looking => {
                        looking = OptionFuture::default();
                        // The project is still being read, so that there may be more.
                        if offered.reading {
                            looking = Some(find_files(session.clone(), typed.clone(), true)).into();
                        }
                        self.app().inputs_offered(&typed, offered);
                        self.ask_for_frame();
                    }
                }
            }
        };
        match self.wait_at(shown, answer).await {
            Some(filled) => Ok(filled),
            None => {
                seen::refused();
                Ok(FilledInputs::default())
            }
        }
    }

    /// Show the models, and ask the session for newer offers as often as the person does.
    async fn pick_model(&self, offers: ModelOffers) -> Result<Option<ModelPick>> {
        seen::asked();
        let session = seen::acts_on();
        let admin = self.host.providers().filter(|_| session.is_some());
        let mut offers = offers;
        let mut on = None;
        let picked = loop {
            let answer = self
                .models_screen(
                    offers.clone(),
                    admin.is_some(),
                    on.as_deref(),
                    session.clone(),
                )
                .await;
            let (Some(models::Outcome::Add), Some(admin), Some(session)) =
                (&answer, &admin, &session)
            else {
                break answer;
            };
            if let Some(set_up) = self.set_up(&**admin, Purpose::ForItsModels).await? {
                on = Some(set_up.name);
                // The provider is written down by now, so a session that cannot take it yet
                // is not a setup that failed.
                match session.reload().await {
                    Ok(_) => offers = models::like(&offers, session.models(false).await?),
                    Err(error) => {
                        let name = on.as_deref().unwrap_or_default();
                        self.warn(&Warning::new(
                            format!("{name} was added, but this session does not have it: {error}"),
                            "run /reload to try again",
                        ));
                        break None;
                    }
                }
            }
        };
        match picked {
            Some(models::Outcome::Picked(pick)) => Ok(Some(pick)),
            _ => {
                seen::refused();
                Ok(None)
            }
        }
    }

    fn providers(&self) -> Option<Arc<dyn ProviderAdmin>> {
        self.host.providers()
    }

    async fn set_up_provider(&self) -> Result<Option<ProviderSetUp>> {
        let admin = self
            .host
            .providers()
            .ok_or_else(|| Error::Invalid("this surface cannot set a provider up".to_owned()))?;
        seen::asked();
        let set_up = self.set_up(&*admin, Purpose::Asked).await?;
        if set_up.is_none() {
            seen::refused();
        }
        Ok(set_up)
    }

    async fn import_setup(&self, only: Option<&str>) -> Result<Option<ImportReport>> {
        let admin = self.imports().ok_or_else(crate::importing::refused)?;
        seen::asked();
        match self.import(&*admin, only).await? {
            Some(Ok(report)) => return Ok(Some(report)),
            Some(Err(nothing)) => self.notice(NoticeKind::Feedback, &nothing),
            None => seen::refused(),
        }
        Ok(None)
    }

    async fn add_provider(&self) -> Result<Option<String>> {
        let admin = self
            .host
            .providers()
            .ok_or_else(|| Error::Invalid("this surface cannot set a provider up".to_owned()))?;
        let set_up = self.set_up(&*admin, Purpose::ForItsModels).await?;
        Ok(set_up.map(|set_up| set_up.name))
    }

    fn theme(&self) -> Theme {
        self.app().palette.theme().clone()
    }

    fn set_theme(&self, theme: Theme) -> Result<()> {
        self.app().set_theme(theme);
        self.ask_for_frame();
        Ok(())
    }

    /// Show the page, and give the surface back when it is closed.
    ///
    /// Nothing is printed first and nothing is logged: a page is something looked at,
    /// and the transcript keeps the turn that asked for it.
    async fn show_agent(&self, agent: &SessionId) -> Result<()> {
        /// Takes the screen down when the command goes before the person does.
        struct Leaves<'a>(&'a Shared);

        impl Drop for Leaves<'_> {
            fn drop(&mut self) {
                self.0.app().leave_agent();
                self.0.ask_for_frame();
            }
        }

        let gone = self.app().open_agent(agent.clone());
        let _leaves = Leaves(self);
        self.ask_for_frame();
        // It is dropped and never sent.
        gone.await.ok();
        Ok(())
    }

    async fn page(&self, page: Page) -> Result<()> {
        let id = PageId::next();
        let tint = self.app().diff_tint;
        let (shown, readings) = page::shown(id, page, self.height(), tint);
        let closed = page::attend(self.board.clone(), id, readings, None);
        match self.wait_at(shown, closed).await {
            Ok(true) => seen::printed(),
            Ok(false) => {}
            // What fails in the command's own code fails the command.
            Err(panic) => std::panic::resume_unwind(panic),
        }
        Ok(())
    }

    /// Show the page and go on. One that nothing can be done on counts as looked at, like
    /// one that was closed. The command says itself what came of any other.
    async fn open_page(&self, page: Page) -> Result<Box<dyn OpenPage>> {
        if !page::has_actions(&page) {
            seen::printed();
        }
        Ok(Box::new(page::Up::open(
            self.board.clone(),
            page,
            self.height(),
        )))
    }

    fn submit(&self, text: String) -> Result<()> {
        seen::done();
        self.submitted.push(text);
        Ok(())
    }

    fn submit_as(&self, text: String, line: String) -> Result<()> {
        self.submitted.show(line);
        self.submit(text)
    }

    fn fill_prompt(&self, text: &str) -> Result<()> {
        self.fills(Filled::Written(text.to_owned()))
    }

    fn paste_prompt(&self, text: &str) -> Result<()> {
        self.fills(Filled::Pasted(text.to_owned()))
    }

    /// Float a box for `reply` and return at once.
    ///
    /// The reply is parked for the loop, which polls it beside everything else and drops it
    /// when the box goes. The command is over once it has asked: waiting here for a reply
    /// that takes as long as a model does would hold every line sent meanwhile.
    async fn aside(&self, title: &str, reply: BoxFuture<'static, Result<String>>) -> Result<()> {
        seen::floated();
        self.app().float(title);
        let displaced = self
            .parked
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .replace(Box::pin(survived(reply)));
        // Dropped after the lock is let go, since stopping the work behind it is
        // code this surface does not own.
        drop(displaced);
        self.ask_for_frame();
        Ok(())
    }

    fn sessions(&self) -> Arc<dyn Sessions> {
        self.host.sessions()
    }

    fn control(&self) -> Option<Arc<dyn SessionControl>> {
        self.host.control()
    }

    fn surfaces(&self) -> Option<Arc<dyn SessionSurfaces>> {
        self.host.surfaces()
    }

    fn config(&self) -> Option<Arc<dyn ConfigAdmin>> {
        self.host.config()
    }

    fn plugins(&self) -> Option<Arc<dyn PluginAdmin>> {
        self.host.plugins()
    }

    fn worktrees(&self) -> Option<Arc<dyn WorktreeAdmin>> {
        self.host.worktrees()
    }

    fn storage(&self) -> Option<Arc<dyn StorageAdmin>> {
        self.host.storage()
    }

    fn updates(&self) -> Option<Arc<dyn UpdateAdmin>> {
        self.host.updates()
    }

    async fn switch_to(&self, to: SwitchTo) -> Result<Switched> {
        if let SwitchTo::Stored(stored) = &to
            && let Some(dir) = self.works_in(&stored.id).await
        {
            self.settle_in(&dir).await?;
        }
        self.open(to).await
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        let commands = self
            .commands
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let mut docs = listed(&commands);
        drop(commands);
        if self.app().surfaces.is_none() {
            docs.retain(|doc| doc.name != crate::commands::DETACH);
        }
        docs
    }

    fn replace_statuses(&self, statuses: Vec<Arc<dyn StatusContribution>>) {
        self.set_statuses(statuses);
    }

    fn replace_dictations(&self, dictations: Vec<Arc<dyn Dictation>>) {
        *self
            .dictations
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = dictations;
    }

    fn dictate(&self) -> Result<()> {
        if self.dictation().is_none() {
            return Err(Error::Invalid(
                "no plugin listens for spoken text".to_owned(),
            ));
        }
        seen::done();
        self.dictate.store(true, Ordering::Release);
        Ok(())
    }

    fn replace_slash_commands(&self, mut commands: Vec<Arc<SlashCommandEntry>>) {
        // The surface's own builtins stay routable even if a host rebuilt a plugin
        // list that did not include them. A command already running keeps its own
        // `Arc`; only the table routes later lines to the replacement.
        for builtin in crate::commands::builtins() {
            if !commands
                .iter()
                .any(|command| command.name() == builtin.name())
            {
                commands.push(builtin);
            }
        }
        let fresh = {
            let mut slot = self
                .commands
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            *slot = commands;
            slot.clone()
        };
        self.app().candidates = candidates(&fresh);
    }

    fn replace_prompt_adornments(&self, adornments: Vec<Arc<dyn PromptAdornment>>) {
        *self
            .adornments
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = crate::adornments::merged(adornments);
    }

    /// Ask to leave. The loop answers once the command that asked has returned: it
    /// has the session, which is what knows whether anything is still going.
    fn quit(&self) {
        seen::done();
        self.app().leave = true;
    }
}

/// The longest description the command list shows before cutting it at a word.
const SUMMARY_MAX: usize = 80;

/// The rows a line can be completed to, from the commands the build registered.
///
/// The same list `/help` prints and the router dispatches, derived rather than
/// kept beside them, so a command that can be typed can be completed.
pub(crate) fn candidates(commands: &[Arc<SlashCommandEntry>]) -> Vec<Candidate> {
    let keys: Vec<(&str, Option<&str>)> = commands
        .iter()
        .map(|command| (command.name(), command.kind()))
        .collect();
    let ranks = crate::commands::canonical_ranks(&keys);
    let mut rows: Vec<(usize, Candidate)> = commands
        .iter()
        .zip(ranks)
        .map(|(command, rank)| {
            let description = crate::list::fit_at_word(command.summary(), SUMMARY_MAX);
            let candidate = Candidate {
                name: command.name().to_owned(),
                // A command of a kind says so before what it does, so a list of
                // commands that mixes kinds reads as one.
                summary: match command.kind() {
                    Some(kind) => format!("[{kind}] {description}"),
                    None => description,
                },
                aliases: command
                    .aliases()
                    .iter()
                    .map(|alias| (*alias).to_owned())
                    .collect(),
                kind: match command.kind() {
                    Some("Skill") => Kind::Skill,
                    Some("Workflow") => Kind::Workflow,
                    _ => Kind::Command,
                },
                inputs: command.command().inputs(),
                // `<name>` is one it cannot go without, as `/help` writes them.
                needs_more: command.command().usage().starts_with('<'),
                label: None,
                state: None,
            };
            (rank, candidate)
        })
        .collect();
    rows.sort_by_key(|(rank, _)| *rank);
    rows.into_iter().map(|(_, candidate)| candidate).collect()
}

/// `app`, with the completion list and the command level this surface was built
/// with.
///
/// Every app that reaches a running surface comes through here — the one the loop
/// starts on and the one a switch puts up in its place — because both are the
/// surface's, not the first app's: an app built without the list draws a field
/// that offers nothing for the rest of the surface's life, which is what a `/new`
/// or a `/resume` used to leave behind, and an app built without the level shows
/// `description` commands to someone whose config asked for `output`.
fn adopted(mut app: App, commands: &[Arc<SlashCommandEntry>], level: CommandLevel) -> App {
    app.candidates = candidates(commands);
    app.commands = level;
    app
}

/// The commands `/help` reads, from the commands the build registered.
///
/// One entry per command, under the name it is typed by. An alias is a spelling of
/// a command and not a second one, so it belongs on that command's entry rather
/// than as a peer: see [`crate::commands::listing`], which is where it is named.
pub(crate) fn listed(commands: &[Arc<SlashCommandEntry>]) -> Vec<CommandDoc> {
    commands.iter().map(|command| command.doc()).collect()
}

/// Whether a terminal report is something the person at the keyboard did.
fn typed(event: &Input) -> bool {
    match event {
        Input::Key(key) => key.kind != KeyEventKind::Release,
        Input::Paste(_) => true,
        _ => false,
    }
}

/// Which item an answer names: counted from one, and only if there is one there.
///
/// A list of twenty drawn under a screen of ten rows is answered by the number
/// that was read off it, so anything past the end is no answer at all.
/// What the surface's timings are measured against: when the run began, how many
/// frames went up, and what has arrived without one.
pub(crate) struct Frames {
    started: Instant,
    count: u64,
    input_at: Option<Instant>,
    delta_at: Option<Instant>,
    /// Whether a session is open to send a prompt to.
    ready: bool,
}

/// Now on the wall clock, in microseconds since the Unix epoch.
fn unix_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| u64::try_from(since.as_micros()).unwrap_or(u64::MAX))
        .unwrap_or_default()
}

/// Whether this run asked for frame timings.
///
/// A run that named no trace file has no subscriber listening, and a measurement
/// nobody reads is not worth three clock reads per frame.
fn traced() -> bool {
    tracing::enabled!(target: crate::trace::TARGET, tracing::Level::DEBUG)
}

impl Frames {
    pub(crate) fn new() -> Self {
        Self {
            started: Instant::now(),
            count: 0,
            input_at: None,
            delta_at: None,
            ready: false,
        }
    }

    /// A key or a paste is waiting for its frame.
    fn input(&mut self) {
        self.input_at = Some(Instant::now());
    }

    /// A session event is waiting for its frame, from when it was handed over.
    ///
    /// An event with no moment of its own — one replayed from the log — starts
    /// the clock now, because there is no wait to include, and so does one
    /// stamped ahead of the wall clock, which can step backwards. The first
    /// undrawn delta is the one the frame waits on: keeping the oldest keeps the
    /// metric honest when a burst of deltas arrives before the next frame.
    pub(crate) fn delta(&mut self, queued_at_unix_us: Option<u64>) {
        self.delta_at.get_or_insert_with(|| {
            let waited = queued_at_unix_us.map_or(0, |queued| unix_us().saturating_sub(queued));
            let now = Instant::now();
            now.checked_sub(Duration::from_micros(waited))
                .unwrap_or(now)
        });
    }

    /// A batch of replayed events, folded at `at`, is waiting for its frame.
    pub(crate) fn folded(&mut self, at: Instant) {
        self.delta_at.get_or_insert(at);
    }

    /// A session is attached, so every frame from here on can send a prompt.
    pub(crate) fn attached(&mut self) {
        self.ready = true;
    }

    /// One frame went up: how long it took, how long the run has been going, and
    /// how long the things it is drawing waited. Nothing subscribes unless the
    /// run named a trace file.
    ///
    /// The frame also says when it landed on the wall clock, because that is the
    /// clock a harness outside the process can compare with its own: what a
    /// harness notices by polling is later than the frame by however long it took
    /// to notice. It says too whether a prompt could be sent when it landed, since
    /// something on the screen is not yet a surface to work in.
    pub(crate) fn drawn(&mut self, render: Duration) {
        if !traced() {
            return;
        }
        let frame = self.frame(render);
        tracing::debug!(
            target: "servo_agent_tui",
            frame = frame.count,
            render_us = frame.render.as_micros() as u64,
            since_start_us = frame.since_start.as_micros() as u64,
            at_unix_us = frame.at_unix_us,
            since_input_us = frame.input.map(|at| at.as_micros() as u64),
            since_delta_us = frame.delta.map(|at| at.as_micros() as u64),
            ready = frame.ready,
        );
    }

    /// The numbers one frame reports, taken before anything is written: a frame
    /// that is measured is a frame whose waits are over.
    fn frame(&mut self, render: Duration) -> Frame {
        self.count += 1;
        let since = |at: Option<Instant>| at.map(|at| at.elapsed());
        Frame {
            count: self.count,
            render,
            since_start: self.started.elapsed(),
            at_unix_us: unix_us(),
            input: since(self.input_at.take()),
            delta: since(self.delta_at.take()),
            ready: self.ready,
        }
    }
}

/// One frame's timings, as the trace line reports them.
#[derive(Debug)]
struct Frame {
    count: u64,
    render: Duration,
    since_start: Duration,
    at_unix_us: u64,
    input: Option<Duration>,
    delta: Option<Duration>,
    ready: bool,
}

/// `reply`, with a panic in it caught and answered as the failure it is.
///
/// The loop polls the reply itself, where a panic would unwind through the code that
/// closes the session; a command's own panic is caught the same way for the same
/// reason.
async fn survived(reply: BoxFuture<'static, Result<String>>) -> Result<String> {
    use futures::FutureExt;

    match std::panic::AssertUnwindSafe(reply).catch_unwind().await {
        Ok(landed) => landed,
        Err(payload) => Err(Error::Other(format!(
            "the reply panicked: {}",
            crate::frontend::panicked(&*payload)
        ))),
    }
}

/// The rows a terminal is assumed to have when it will not say.
const DEFAULT_ROWS: u16 = 24;

/// A terminal that cannot be driven is a surface that cannot run.
pub(crate) fn terminal_error(error: io::Error) -> Error {
    Error::Other(format!("the terminal could not be driven: {error}"))
}

#[cfg(test)]
mod tests;
