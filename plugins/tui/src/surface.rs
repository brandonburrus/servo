//! What a slash command shares with the loop that runs the surface.
//!
//! A command runs inside this loop but is written for any surface, so it reaches
//! this one through [`FrontendServices`]: printing, asking, picking, and switching
//! sessions all come back here. The state a command touches is therefore behind
//! locks rather than owned by the loop — a command's `await` points are ones the
//! loop resumes from inside itself, and the two cannot both hold it.

use std::io;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use crossterm::event::{
    Event as Input, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
};
use futures::StreamExt;
use futures::future::BoxFuture;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use servo_agent_sdk::palette::Theme;
use servo_agent_sdk::{
    CommandDoc, CommandLevel, Error, FrontendServices, Page, PickItem, PromptAdornment, Result,
    SessionHandle, SessionManager, SlashCommand, StatusContribution, StreamItem,
};

use crate::app::{App, Block};
use crate::editor::{self, Edited};
use crate::frontend::TICK;
use crate::history;
use crate::keybinds::{Editor, Outcome};
use crate::keymap::{KeyAction, Keymap};
use crate::menu::{Candidate, Kind};
use crate::pager::{Control, Pager};
use crate::picker::{self, Picker};
use crate::terminal::Screen;
use crate::view::{self, View};

/// The terminal a surface draws on.
///
/// The writer is boxed so a test can draw into nothing: the process's own stdout
/// is a terminal only when a person is running it.
pub(crate) type Tty = Terminal<CrosstermBackend<Box<dyn io::Write + Send>>>;

/// The terminal on the process's stdout, sized as it is now.
pub(crate) fn tty() -> io::Result<Tty> {
    Terminal::new(CrosstermBackend::new(Box::new(io::stdout())))
}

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

/// The terminal, the app, and the keys, as a command sees them.
pub(crate) struct Shared {
    app: Mutex<App>,
    screen: Mutex<Screen>,
    terminal: Mutex<Tty>,
    /// Opened on the first read rather than with the surface: opening it takes
    /// the controlling terminal, which a test has none of.
    keys: tokio::sync::Mutex<Option<EventStream>>,
    commands: Mutex<Vec<Arc<dyn SlashCommand>>>,
    adornments: Mutex<Vec<Arc<dyn PromptAdornment>>>,
    statuses: Mutex<Vec<Arc<dyn StatusContribution>>>,
    /// The keys the surface was started with, handed to every app that replaces the
    /// first so a switch is a different session, not a different keyboard.
    /// The command level the surface was started on, kept so a replacement app
    /// shows what the first one was told to show.
    level: CommandLevel,
    manager: Arc<dyn SessionManager>,
    switched: Mutex<Option<Arc<dyn SessionHandle>>>,
    /// Turns a command asked to send, held until the command has returned.
    submitted: Submitted,
    /// The reply a command floated a box for, held until the command has returned.
    parked: Mutex<Option<BoxFuture<'static, Result<String>>>>,
    /// Every frame the surface draws goes through here, so a command's frames
    /// are measured as well as the loop's.
    frames: Mutex<Frames>,
}

impl Shared {
    /// The surface, before the first frame is drawn.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn new(
        app: App,
        screen: Screen,
        terminal: Tty,
        keys: Option<EventStream>,
        commands: Vec<Arc<dyn SlashCommand>>,
        adornments: Vec<Arc<dyn PromptAdornment>>,
        manager: Arc<dyn SessionManager>,
    ) -> Self {
        let level = app.commands;
        let app = adopted(app, &commands, level);
        Self {
            app: Mutex::new(app),
            screen: Mutex::new(screen),
            terminal: Mutex::new(terminal),
            keys: tokio::sync::Mutex::new(keys),
            commands: Mutex::new(commands),
            adornments: Mutex::new(crate::adornments::merged(adornments)),
            statuses: Mutex::new(Vec::new()),
            level,
            manager,
            switched: Mutex::new(None),
            submitted: Submitted::default(),
            parked: Mutex::new(None),
            frames: Mutex::new(Frames::new()),
        }
    }

    /// Write `draft` in the person's editor, with the terminal theirs while it runs.
    ///
    /// The editor is told apart from the other failures by what the person can do
    /// about it: there is none to run, which is the one with a hint.
    pub(crate) async fn edit(
        &self,
        draft: &str,
    ) -> std::result::Result<Edited, (String, Option<String>)> {
        let Some(editor) = editor::resolve(|name| std::env::var(name).ok()) else {
            return Err((
                "neither `$VISUAL` nor `$EDITOR` names an editor".to_owned(),
                Some("set one, such as `EDITOR=vi`, and start servo again".to_owned()),
            ));
        };
        self.screen
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .suspend();
        let edited = editor::run(&editor, draft).await;
        let resumed = self
            .screen
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .resume();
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
        resumed.map_err(|error| {
            (
                format!("the terminal could not be taken back: {error}"),
                None,
            )
        })?;
        edited.map_err(|problem| (problem, None))
    }

    /// A surface that draws into nothing and owns no terminal, for a test that
    /// drives what the loop does without a person at a keyboard.
    #[cfg(test)]
    pub(crate) fn detached(app: App, manager: Arc<dyn SessionManager>) -> Self {
        use ratatui::layout::Rect;
        use ratatui::{TerminalOptions, Viewport};

        // A fixed viewport is the one size ratatui does not ask the terminal for.
        let terminal = Terminal::with_options(
            CrosstermBackend::new(Box::new(io::sink()) as Box<dyn io::Write + Send>),
            TerminalOptions {
                viewport: Viewport::Fixed(Rect::new(0, 0, 80, 24)),
            },
        )
        .expect("a fixed viewport needs no terminal");
        Self::new(
            app,
            Screen::untaken(),
            terminal,
            None,
            Vec::new(),
            Vec::new(),
            manager,
        )
    }

    /// The app, for a caller that might be holding nothing else.
    pub(crate) fn app(&self) -> MutexGuard<'_, App> {
        self.app.lock().unwrap_or_else(|poison| poison.into_inner())
    }

    /// Take back the terminal and its screen so another surface can keep drawing
    /// on the same alternate screen instead of leaving and re-entering it, and the
    /// stream of keys with them.
    ///
    /// The stream goes on with the terminal because it must never be dropped while
    /// the process still reads keys: dropping one wakes the terminal's reader, and
    /// a wake nobody was waiting for is still pending when the next stream reads. A
    /// key that arrived with it shares its batch of events, and the reader gives up
    /// the batch on the wake, so the key is lost: it sits unread in the terminal
    /// and nothing ever says it is there.
    pub(crate) fn into_terminal(self) -> (Screen, Tty, Option<EventStream>) {
        (
            self.screen
                .into_inner()
                .unwrap_or_else(|poison| poison.into_inner()),
            self.terminal
                .into_inner()
                .unwrap_or_else(|poison| poison.into_inner()),
            self.keys.into_inner(),
        )
    }

    /// Observe the build's plugin statuses, already in display order.
    pub(crate) fn set_statuses(&self, statuses: Vec<Arc<dyn StatusContribution>>) {
        *self
            .statuses
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = statuses;
    }

    /// The first status a plugin reports, as a single clean line.
    fn current_status(&self) -> Option<String> {
        let statuses = self
            .statuses
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        first_status(&statuses)
    }

    /// Show what the app now holds, taking the terminal back first if it was given
    /// away.
    ///
    /// Every frame this surface draws comes through here — the loop's own, and the
    /// ones a command's printing and asking make — so this is the one place that
    /// has to know the terminal may not be this surface's any more. A panic a hook
    /// raised is caught upstream and the hook it ran gave the terminal back on its
    /// way, which leaves the surface drawing on the shell's screen in cooked mode;
    /// a command's own line would otherwise be inked there with no frame behind it.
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
        if screen.reclaim() {
            terminal.clear().map_err(terminal_error)?;
        }
        let mut settled = view::Settled::default();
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
                let mut view = View::from(&*app);
                view.adornments = &adornments;
                settled = view::draw(frame, &view);
            })
            .map_err(terminal_error)?;
        if let Some(began) = began {
            self.frames().drawn(began.elapsed());
        }
        // The draw is the only place that measures the transcript, so the row it
        // settled on and whether it stayed at the bottom come back here rather
        // than being guessed at from a keypress.
        app.settle(settled);
        Ok(())
    }

    /// The next key, paste, or resize, or `None` once the terminal is gone.
    ///
    /// The stream is behind an async mutex so that the one reader which matters —
    /// a command asking a question — can take the keys while the loop waits for
    /// the command to finish instead of drawing them into a prompt.
    pub(crate) async fn next_key(&self) -> Option<Input> {
        let mut keys = self.keys.lock().await;
        match keys.get_or_insert_with(EventStream::new).next().await {
            Some(Ok(event)) => {
                // The key is in hand here whether the loop reads it or a command
                // asking a question does, so this is where its wait begins. Only
                // what was typed counts: a resize, a focus change, a mouse report
                // and a key going back up are the terminal talking to itself, and
                // timing them would report a keystroke nobody made.
                if typed(&event) {
                    self.frames().input();
                }
                Some(event)
            }
            Some(Err(_)) | None => None,
        }
    }

    /// Put one item of the session's stream into the app.
    ///
    /// The delta clock starts when the session handed the event over, not when
    /// this line runs: an event that waited in the fanout while the loop was
    /// running a slash command waited there, and timing it from here would report
    /// that the surface drew it sooner than it could have.
    pub(crate) fn fold(&self, item: StreamItem) {
        let queued_at = match &item {
            StreamItem::Event { queued_at, .. } => *queued_at,
            StreamItem::Lagged { .. } => None,
        };
        self.frames().delta(queued_at);
        self.app().apply(item);
    }

    /// A batch of replayed items was folded at `at`, so the frame that draws
    /// them is timed from the fold rather than from the loop reading them.
    pub(crate) fn folded_at(&self, at: Instant) {
        self.frames().delta(Some(at));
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

    /// The turns the command that just ran asked to send, in the order it asked.
    pub(crate) fn take_submitted(&self) -> Vec<String> {
        self.submitted.take()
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
    /// session, not a different set of commands.
    pub(crate) fn replace(&self, app: App) {
        let commands = self
            .commands
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone();
        let mut app = adopted(app, &commands, self.level);
        let mut slot = self.app.lock().unwrap_or_else(|poison| poison.into_inner());
        // The keys the outgoing app answered from, including any a person moved in
        // this surface: a switch is a different session, not a different keyboard.
        app.keymap = Arc::clone(&slot.keymap);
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
        if before >= app.blocks.len() {
            return Vec::new();
        }
        app.blocks.split_off(before)
    }

    /// The command `name` routes to, by its own name or by an alias.
    pub(crate) fn find(&self, name: &str) -> Option<Arc<dyn SlashCommand>> {
        let commands = self
            .commands
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        named(&commands, name).cloned()
    }

    /// Leave an ask with no answer, and take back the half-typed one: the prompt is
    /// the next turn's, so an abandoned answer left in it would go off on Enter.
    fn unanswered(&self) -> String {
        self.app().drop_answer();
        String::new()
    }

    /// Wait for the startup question to be answered: `true` takes the first
    /// choice, `false` declines with Esc or Ctrl-C. Nothing else reaches the
    /// prompt while it is up.
    pub(crate) async fn startup(&self) -> Result<bool> {
        loop {
            self.draw()?;
            let event = match tokio::time::timeout(TICK, self.next_key()).await {
                Ok(Some(event)) => event,
                Ok(None) => return Err(Error::Other("the terminal was closed".to_owned())),
                Err(_) => continue,
            };
            match event {
                Input::Key(key) => {
                    if key.kind == KeyEventKind::Release {
                        continue;
                    }
                    let action = self.app().keymap.picker(&key);
                    match action {
                        Some(KeyAction::PickerCancel) => return Ok(false),
                        Some(KeyAction::PickerChoose) => {
                            return Ok(self.app().startup_choice().unwrap_or(false));
                        }
                        Some(KeyAction::PickerNext) => self.app().startup_move(true),
                        Some(KeyAction::PickerPrevious) => self.app().startup_move(false),
                        _ => {}
                    }
                }
                Input::Resize(_, _) => {}
                Input::Paste(_) | Input::FocusGained | Input::FocusLost | Input::Mouse(_) => {}
            }
        }
    }

    /// Open the box on `start` and wait for a row to be taken.
    ///
    /// The box is the app's while it is up, so the frame the loop draws and the
    /// keys this waits for are the same box: one draw path, one set of keys, and a
    /// resize that reaches both. Nothing is printed first: what is offered is the
    /// box, and the transcript keeps the turn that asked.
    async fn choose(
        &self,
        title: &str,
        items: Vec<PickItem>,
        start: usize,
        preview: Option<&(dyn Fn(usize) + Send + Sync)>,
    ) -> Result<Option<usize>> {
        if items.is_empty() {
            return Ok(None);
        }
        let room = picker::room(self.height());
        {
            let mut app = self.app();
            app.picker = Some(Picker::new(title, items, room).at(start));
            app.input.clear();
        }
        let chosen = self.choosing(preview).await;
        // The box comes down whatever ended it, and the frame that follows is the
        // surface the person was looking at before they were asked.
        self.app().picker = None;
        self.draw()?;
        chosen
    }

    /// Move the box's cursor one row, then show what the row it landed on would do.
    ///
    /// The preview runs with no lock held: it is the caller's, and it draws through
    /// this surface's own services, which take the app's lock themselves.
    fn moved(&self, down: bool, preview: Option<&(dyn Fn(usize) + Send + Sync)>) {
        let row = self.app().picker.as_mut().map(|open| {
            open.step(down);
            open.picked()
        });
        if let (Some(Some(row)), Some(preview)) = (row, preview) {
            preview(row);
        }
    }

    /// Move the box's cursor until a row is taken or the box is dismissed.
    async fn choosing(
        &self,
        preview: Option<&(dyn Fn(usize) + Send + Sync)>,
    ) -> Result<Option<usize>> {
        loop {
            self.draw()?;
            let event = match tokio::time::timeout(TICK, self.next_key()).await {
                Ok(Some(event)) => event,
                Ok(None) => return Err(Error::Other("the terminal was closed".to_owned())),
                // Nothing was typed: the wait is resumed rather than ended, for the
                // same reasons an ask's is. Drawing also takes the terminal back,
                // which is what lets a ctrl-c in cooked mode arrive as a key.
                Err(_) => continue,
            };
            match event {
                Input::Key(key) => {
                    if key.kind == KeyEventKind::Release {
                        continue;
                    }
                    let action = self.app().keymap.picker(&key);
                    match action {
                        Some(KeyAction::PickerCancel) => return Ok(None),
                        // Both keys take the row: a list is chosen from with either
                        // the hand on the arrows or the hand on the letters, and
                        // space is what a list reader already expects to take one.
                        Some(KeyAction::PickerChoose) => {
                            return Ok(self.app().picker.as_ref().and_then(Picker::picked));
                        }
                        Some(KeyAction::PickerNext) => self.moved(true, preview),
                        Some(KeyAction::PickerPrevious) => self.moved(false, preview),
                        _ => {}
                    }
                }
                Input::Resize(_, height) => {
                    if let Some(open) = self.app().picker.as_mut() {
                        open.resize(height);
                    }
                }
                Input::Paste(_) | Input::FocusGained | Input::FocusLost | Input::Mouse(_) => {}
            }
        }
    }

    /// Answer from `keymap` from the next keypress on: the screen that moved a key
    /// has already written the file, and what is in force is what it now says.
    fn adopt(&self, keymap: Arc<Keymap>) {
        self.app().keymap = keymap;
    }

    /// Show the `/keybinds` screen, narrowed to `filter`, until it is closed.
    ///
    /// Like a picker it is the loop's own for as long as it is up: the keys are
    /// the screen's and the frame the loop draws is the screen's, so there is one
    /// draw path and one set of keys.
    pub(crate) async fn keybinds(&self, filter: &str) -> Result<()> {
        let height = self.height();
        {
            let mut app = self.app();
            let editor = Editor::open(Arc::clone(&app.keymap), history::home(), filter, height);
            app.keybinds = Some(editor);
        }
        let result = self.editing().await;
        // Down whatever ended it, so the frame that follows is the surface the person
        // was on before they asked.
        self.app().keybinds = None;
        self.draw()?;
        result
    }

    async fn editing(&self) -> Result<()> {
        loop {
            self.draw()?;
            let event = match tokio::time::timeout(TICK, self.next_key()).await {
                Ok(Some(event)) => event,
                Ok(None) => return Err(Error::Other("the terminal was closed".to_owned())),
                Err(_) => continue,
            };
            match event {
                Input::Key(key) => {
                    if key.kind == KeyEventKind::Release {
                        continue;
                    }
                    let outcome = self.app().keybinds.as_mut().map(|editor| editor.key(&key));
                    match outcome {
                        None | Some(Outcome::Close) => return Ok(()),
                        Some(Outcome::Changed(keymap)) => self.adopt(keymap),
                        Some(Outcome::Stay) => {}
                    }
                }
                Input::Paste(text) => {
                    if let Some(editor) = self.app().keybinds.as_mut() {
                        editor.type_filter(&text);
                    }
                }
                Input::Resize(_, height) => {
                    if let Some(editor) = self.app().keybinds.as_mut() {
                        editor.resize(height);
                    }
                }
                Input::FocusGained | Input::FocusLost | Input::Mouse(_) => {}
            }
        }
    }

    /// Move through the page until it closes.
    ///
    /// The page is the app's while it is up, so the frame the loop draws and the keys
    /// this waits for are the same page: one draw path, one set of keys, and a resize
    /// that reaches both. The frame comes first on every pass, because what a key
    /// moves through is what the last frame measured.
    async fn paging(&self) -> Result<()> {
        loop {
            self.draw()?;
            let event = match tokio::time::timeout(TICK, self.next_key()).await {
                Ok(Some(event)) => event,
                Ok(None) => return Err(Error::Other("the terminal was closed".to_owned())),
                // Nothing was typed: the wait is resumed rather than ended, for the
                // same reasons an ask's is.
                Err(_) => continue,
            };
            match event {
                Input::Key(key) => {
                    if key.kind == KeyEventKind::Release {
                        continue;
                    }
                    let control = self.app().page.as_mut().map(|page| page.key(key));
                    if control != Some(Control::Stay) {
                        return Ok(());
                    }
                }
                Input::Resize(_, _)
                | Input::Paste(_)
                | Input::FocusGained
                | Input::FocusLost
                | Input::Mouse(_) => {}
            }
        }
    }

    /// How many rows the terminal has, for a box that has to be sized before the
    /// frame that draws it is built.
    ///
    /// The view sizes everything from the frame it is given; a box that scrolls is
    /// moved through between frames, so it needs the height a frame early. The
    /// terminal is asked once, and a resize keeps it true after that.
    fn height(&self) -> u16 {
        self.terminal
            .lock()
            .map(|terminal| terminal.size().map_or(DEFAULT_ROWS, |size| size.height))
            .unwrap_or(DEFAULT_ROWS)
    }
}

/// Turns a command has asked the surface to send.
///
/// They wait here until the command returns: a command that fails after asking
/// has sent nothing, and the loop is what knows whether it did.
#[derive(Debug, Default)]
struct Submitted(Mutex<Vec<String>>);

impl Submitted {
    fn push(&self, text: String) {
        self.0
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .push(text);
    }

    fn take(&self) -> Vec<String> {
        std::mem::take(&mut *self.0.lock().unwrap_or_else(|poison| poison.into_inner()))
    }
}

/// The command `name` routes to, by its own name or by an alias.
pub(crate) fn named<'a>(
    commands: &'a [Arc<dyn SlashCommand>],
    name: &str,
) -> Option<&'a Arc<dyn SlashCommand>> {
    commands
        .iter()
        .find(|command| command.name() == name || command.aliases().contains(&name))
}

#[async_trait]
impl FrontendServices for Shared {
    fn print(&self, markdown: &str) {
        self.app().said(markdown);
        let _ = self.draw();
    }

    fn warn(&self, message: &str) {
        self.app().warning(message);
        let _ = self.draw();
    }

    /// Ask, and give back what was typed up to Enter.
    ///
    /// An empty line, Escape, or ctrl-c is no answer at all: the command that
    /// asked says what it does with nothing, and `/model` with nothing changes
    /// nothing.
    async fn ask(&self, question: &str) -> Result<String> {
        {
            let mut app = self.app();
            app.question(question.to_owned());
            app.input.clear();
        }
        self.draw()?;
        loop {
            let event = match tokio::time::timeout(TICK, self.next_key()).await {
                Ok(Some(event)) => event,
                Ok(None) => return Err(Error::Other("the terminal was closed".to_owned())),
                // Nothing was typed, and an answer is still wanted: the wait is
                // resumed rather than ended. A panic elsewhere in the process can
                // have given the terminal away while this waited, and a terminal in
                // cooked mode sends ctrl-c to the process rather than to the keys —
                // the wait would never end with the cancellation the prompt offers.
                // Drawing takes the terminal back, which is what lets the next
                // ctrl-c arrive here to be read as no answer at all.
                Err(_) => {
                    self.draw()?;
                    continue;
                }
            };
            match event {
                Input::Key(key) => {
                    if key.kind == KeyEventKind::Release {
                        continue;
                    }
                    let keymap = Arc::clone(&self.app().keymap);
                    match keymap.focus(&key) {
                        Some(KeyAction::Cancel | KeyAction::Interrupt) => {
                            return Ok(self.unanswered());
                        }
                        action if submits(action, &key) => return Ok(self.app().take_answer()),
                        // Alt+Enter is not an answer, and the field would send it
                        // as a prompt, which `ask` drops with what was typed.
                        Some(KeyAction::SubmitAlternate) => {}
                        _ => {
                            // Every other key edits the line the way it would edit
                            // a turn being typed: the prompt is one prompt.
                            self.app().key(key);
                            self.draw()?;
                        }
                    }
                }
                Input::Paste(text) => {
                    self.app().paste(&text);
                    self.draw()?;
                }
                Input::Resize(_, _) => self.draw()?,
                Input::FocusGained | Input::FocusLost | Input::Mouse(_) => {}
            }
        }
    }

    /// Choose one of the rows, with the keys a list takes rather than a number
    /// typed into the prompt.
    async fn pick(&self, title: &str, items: Vec<PickItem>) -> Result<Option<usize>> {
        self.choose(title, items, 0, None).await
    }

    async fn pick_previewing(
        &self,
        title: &str,
        items: Vec<PickItem>,
        start: usize,
        preview: &(dyn Fn(usize) + Send + Sync),
    ) -> Result<Option<usize>> {
        self.choose(title, items, start, Some(preview)).await
    }

    fn theme(&self) -> Theme {
        self.app().palette.theme().clone()
    }

    fn set_theme(&self, theme: Theme) -> Result<()> {
        self.app().set_theme(theme);
        self.draw()
    }

    /// Show the page, and give the surface back when it is closed.
    ///
    /// Nothing is printed first and nothing is logged: a page is something looked at,
    /// and the transcript keeps the turn that asked for it.
    async fn page(&self, page: Page) -> Result<()> {
        {
            let mut app = self.app();
            app.page = Some(Pager::new(page, self.height()));
            app.input.clear();
        }
        let shown = self.paging().await;
        // The page comes down whatever ended it, and the frame that follows is the
        // surface the person was looking at before they asked.
        self.app().page = None;
        self.draw()?;
        shown
    }

    fn submit(&self, text: String) -> Result<()> {
        self.submitted.push(text);
        Ok(())
    }

    /// Float a box for `reply` and return at once.
    ///
    /// The command that asked is awaited inside the loop's own `select`, so the
    /// session's events are not read while it runs; waiting here for a reply that
    /// takes as long as a model does would freeze the conversation behind the box.
    /// The reply is parked for the loop instead, which polls it beside everything
    /// else and drops it when the box goes, and the box is drawn pending now.
    async fn aside(&self, title: &str, reply: BoxFuture<'static, Result<String>>) -> Result<()> {
        self.app().float(title);
        let displaced = self
            .parked
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .replace(Box::pin(survived(reply)));
        // Dropped after the lock is let go, since stopping the work behind it is
        // code this surface does not own.
        drop(displaced);
        self.draw()
    }

    fn manager(&self) -> Arc<dyn SessionManager> {
        Arc::clone(&self.manager)
    }

    async fn switch_to(&self, session: Arc<dyn SessionHandle>) -> Result<()> {
        // Held until the loop has caught up: the session is open here and shown
        // there, and the loop is the one that can close what it replaces.
        *self
            .switched
            .lock()
            .unwrap_or_else(|poison| poison.into_inner()) = Some(session);
        Ok(())
    }

    fn slash_docs(&self) -> Vec<CommandDoc> {
        let commands = self
            .commands
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        listed(&commands)
    }

    fn replace_statuses(&self, statuses: Vec<Arc<dyn StatusContribution>>) {
        self.set_statuses(statuses);
    }

    fn replace_slash_commands(&self, mut commands: Vec<Arc<dyn SlashCommand>>) {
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

    fn quit(&self) {
        self.app().quit = true;
    }
}

/// The longest description the command list shows before cutting it at a word.
const SUMMARY_MAX: usize = 80;

/// The rows a line can be completed to, from the commands the build registered.
///
/// The same list `/help` prints and the router dispatches, derived rather than
/// kept beside them, so a command that can be typed can be completed.
pub(crate) fn candidates(commands: &[Arc<dyn SlashCommand>]) -> Vec<Candidate> {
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
                kind: if command.kind() == Some("Skill") {
                    Kind::Skill
                } else {
                    Kind::Command
                },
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
fn adopted(mut app: App, commands: &[Arc<dyn SlashCommand>], level: CommandLevel) -> App {
    app.candidates = candidates(commands);
    app.commands = level;
    app
}

/// The commands `/help` reads, from the commands the build registered.
///
/// One entry per command, under the name it is typed by. An alias is a spelling of
/// a command and not a second one, so it belongs on that command's entry rather
/// than as a peer: see [`crate::commands::listing`], which is where it is named.
pub(crate) fn listed(commands: &[Arc<dyn SlashCommand>]) -> Vec<CommandDoc> {
    commands
        .iter()
        .map(|command| {
            CommandDoc::new(command.name(), command.summary())
                .with_usage(command.usage())
                .with_kind(command.kind().map(str::to_owned))
                .with_details(command.details())
                .with_aliases(
                    command
                        .aliases()
                        .iter()
                        .map(|alias| (*alias).to_owned())
                        .collect(),
                )
                .with_subcommands(command.subcommands())
        })
        .collect()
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
        }
    }

    /// A key or a paste is waiting for its frame.
    fn input(&mut self) {
        self.input_at = Some(Instant::now());
    }

    /// A session event is waiting for its frame, from when it was handed over.
    ///
    /// An event with no moment of its own — one replayed from the log — starts
    /// the clock now, because there is no wait to include.
    pub(crate) fn delta(&mut self, queued_at: Option<Instant>) {
        self.delta_at = Some(queued_at.unwrap_or_else(Instant::now));
    }

    /// One frame went up: how long it took, how long the run has been going, and
    /// how long the things it is drawing waited. Nothing subscribes unless the
    /// run named a trace file.
    ///
    /// The frame also says when it landed on the wall clock, because that is the
    /// clock a harness outside the process can compare with its own: what a
    /// harness notices by polling is later than the frame by however long it took
    /// to notice.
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
            at_unix_us: SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_micros() as u64,
            input: since(self.input_at.take()),
            delta: since(self.delta_at.take()),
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

/// Whether a key, which the keymap resolved to `action`, submits an answer.
///
/// The key that sends a prompt sends an answer, and so does the alternate submit:
/// a modified Enter is how a prompt that takes more than a line says one, and the
/// prompt a turn is typed in inserts a newline on shift-enter, so the answer gets
/// the same key and only a plain (or ctrl-) Enter ends it. An alt-enter is neither
/// — it is not a newline in the prompt, and `ask` lets it do nothing. The
/// exception is that one chord, not every key with Alt in it: an alternate submit
/// moved to `Alt+S` sends the answer.
fn submits(action: Option<KeyAction>, key: &KeyEvent) -> bool {
    match action {
        Some(KeyAction::Submit) => true,
        Some(KeyAction::SubmitAlternate) => {
            !(key.code == KeyCode::Enter && key.modifiers.contains(KeyModifiers::ALT))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use crossterm::event::{KeyCode, KeyEvent};

    use super::*;
    use crate::history::History;
    use crate::keymap::Key;

    struct Status(Option<&'static str>);

    impl StatusContribution for Status {
        fn id(&self) -> &'static str {
            "test"
        }

        fn status(&self) -> Option<String> {
            self.0.map(str::to_owned)
        }
    }

    #[test]
    fn the_first_status_with_a_label_wins_and_reads_as_one_clean_line() {
        let statuses: Vec<Arc<dyn StatusContribution>> = vec![
            Arc::new(Status(None)),
            Arc::new(Status(Some(" \n  Waiting for OS Keychain...\nmore\n"))),
            Arc::new(Status(Some("Later"))),
        ];
        assert_eq!(
            first_status(&statuses).as_deref(),
            Some("Waiting for OS Keychain...")
        );
        assert_eq!(first_status(&[]), None);
        assert_eq!(first_status(&[Arc::new(Status(Some(" \n\t ")))]), None);
        assert_eq!(
            first_status(&[Arc::new(Status(Some("Wait\u{7}ing")))]).as_deref(),
            Some("Waiting")
        );
    }

    #[test]
    fn submitted_turns_come_back_in_the_order_they_were_asked_for_and_only_once() {
        let submitted = Submitted::default();
        submitted.push("first".to_owned());
        submitted.push("second".to_owned());
        assert_eq!(submitted.take(), ["first", "second"]);
        assert!(
            submitted.take().is_empty(),
            "taken turns are not sent twice"
        );
    }

    #[test]
    fn nothing_submitted_is_nothing_to_send() {
        assert!(Submitted::default().take().is_empty());
    }

    /// A keystroke is what the person at the keyboard did, and the terminal reports
    /// a great deal they did not: a resize, a focus change, a mouse move and the key
    /// going back up all arrive on the same stream.
    #[test]
    fn only_what_was_typed_is_a_keystroke() {
        let press = |kind| {
            let mut key = KeyEvent::new(KeyCode::Char('a'), KeyModifiers::NONE);
            key.kind = kind;
            Input::Key(key)
        };
        assert!(typed(&press(KeyEventKind::Press)));
        assert!(typed(&press(KeyEventKind::Repeat)));
        assert!(!typed(&press(KeyEventKind::Release)));
        assert!(typed(&Input::Paste("a".to_owned())));
        assert!(!typed(&Input::Resize(80, 24)));
        assert!(!typed(&Input::FocusGained));
    }

    /// An answer is submitted on a plain Enter: the shift-enter that inserts a
    /// newline in a turn's prompt is a newline in an answer too, so a command
    /// asking for several lines is not handed half of one.
    #[test]
    fn only_a_plain_enter_submits_an_answer() {
        let keymap = Keymap::default();
        let submits = |key: KeyEvent| submits(keymap.focus(&key), &key);
        assert!(submits(KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)));
        assert!(
            submits(KeyEvent::new(KeyCode::Enter, KeyModifiers::CONTROL)),
            "the alternate submit sends an answer too"
        );
        for modifiers in [
            KeyModifiers::SHIFT,
            KeyModifiers::ALT,
            KeyModifiers::SHIFT | KeyModifiers::ALT,
        ] {
            assert!(
                !submits(KeyEvent::new(KeyCode::Enter, modifiers)),
                "{modifiers:?} does not submit the answer"
            );
        }
        assert!(!submits(KeyEvent::new(
            KeyCode::Char('a'),
            KeyModifiers::NONE
        )));
    }

    /// The Alt+Enter exception is for Enter: a person who moved the alternate
    /// submit to `Alt+S` sends an answer with it, and the alt-enter they gave up
    /// is nothing.
    #[test]
    fn an_alternate_submit_moved_to_an_alt_key_submits_the_answer() {
        let mut keys = Keymap::default_keys();
        keys[KeyAction::SubmitAlternate as usize] = vec![Key::parse("alt+s").expect("a key")];
        let keymap = Keymap::from_keys(keys);
        let press = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::ALT);
        assert!(submits(keymap.focus(&press), &press));
        let enter = KeyEvent::new(KeyCode::Enter, KeyModifiers::ALT);
        assert!(
            !submits(keymap.focus(&enter), &enter),
            "the alt-enter given up answers nothing"
        );
    }

    /// The delta clock starts when the session handed the event over, not when
    /// the loop got to it: an event that queued behind a command or a slow turn
    /// is timed with the wait in it, which is what the spec's target measures.
    #[test]
    fn a_delta_is_timed_from_the_moment_it_was_handed_over() {
        let mut frames = Frames::new();
        frames.delta(Some(Instant::now() - Duration::from_millis(40)));
        let queued = frames
            .frame(Duration::from_micros(5))
            .delta
            .expect("the frame times the delta it drew");
        assert!(
            queued >= Duration::from_millis(40),
            "the wait in the queue is in it: {queued:?}"
        );

        // Nothing said when it was handed over — a replayed event — so the
        // frame has no wait of its own to report and starts from itself.
        frames.delta(None);
        let replayed = frames.frame(Duration::from_micros(5)).delta;
        assert!(
            replayed.is_some_and(|at| at < Duration::from_millis(40)),
            "a replay is timed from the fold: {replayed:?}"
        );
    }

    /// The completion list walks the same canonical order as `/help`: sessions,
    /// models, daily drivers, security, then configuration and updates.
    #[test]
    fn completion_offers_the_commands_in_the_canonical_order() {
        let names: Vec<String> = candidates(&crate::commands::builtins())
            .into_iter()
            .map(|candidate| candidate.name)
            .collect();
        assert_eq!(
            names,
            [
                "new",
                "resume",
                "fork",
                "rename",
                "copy",
                "model",
                "effort",
                "plugin",
                "permissions",
                "sandbox",
                "system-prompt",
                "inspect",
                "theme",
                "keybinds",
                "config",
                "changelog",
                "reload",
                "help",
                "quit",
            ]
        );
    }

    struct Kinded {
        name: &'static str,
        kind: Option<&'static str>,
    }

    #[async_trait]
    impl SlashCommand for Kinded {
        fn name(&self) -> &str {
            self.name
        }

        fn kind(&self) -> Option<&str> {
            self.kind
        }

        fn summary(&self) -> &str {
            "a command"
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

    struct Long;

    #[async_trait]
    impl SlashCommand for Long {
        fn name(&self) -> &str {
            "long"
        }

        fn summary(&self) -> &str {
            "This skill should be used when analyzing, aggregating, summarizing, or plotting data in any format at all"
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

    /// The list a line opens keeps a command's description to one readable row,
    /// cut at a word, while `/help` gets the whole description to fit the terminal.
    #[test]
    fn the_command_list_cuts_a_long_description_at_a_word() {
        let commands: Vec<Arc<dyn SlashCommand>> = vec![Arc::new(Long)];
        let rows = candidates(&commands);
        assert_eq!(
            rows[0].summary,
            "This skill should be used when analyzing, aggregating, summarizing, or plotting…"
        );
    }

    /// A command of a kind reaches the list with that kind, so completion can
    /// tell a skill from an ordinary command without parsing its summary.
    #[test]
    fn candidates_keep_the_kind_of_a_skill() {
        let commands: Vec<Arc<dyn SlashCommand>> = vec![
            Arc::new(Kinded {
                name: "help",
                kind: None,
            }),
            Arc::new(Kinded {
                name: "review",
                kind: Some("Skill"),
            }),
        ];
        let rows = candidates(&commands);
        assert_eq!(rows[0].kind, Kind::Command);
        assert_eq!(rows[1].kind, Kind::Skill);
        assert_eq!(rows[1].summary, "[Skill] a command");
    }

    /// A session switched to is a fresh `App`, so the completion list is the
    /// surface's and not the first app's: a replacement that never came through
    /// here offers nothing when a line is typed, which is the field that stopped
    /// working after a `/new` or a `/resume` and stayed that way.
    #[test]
    fn a_replaced_app_is_given_the_completion_list() {
        let commands = crate::commands::builtins();
        let mut bare = App::new("a/model".to_owned(), History::at(None));
        bare.input.replace("/he");
        assert!(
            bare.list().is_none_or(|menu| menu.rows.is_empty()),
            "a bare app has nothing to offer"
        );

        let ready = adopted(bare, &commands, CommandLevel::Command);
        let menu = ready.list().expect("the app the surface adopts completes");
        let names: Vec<&str> = menu.rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["help"], "`/he` opens the one command it spells");
    }

    /// The level is the surface's too. An app the surface adopts shows what the
    /// surface was started with rather than the default a fresh `App` carries,
    /// which is what a `/new` used to reset a configured `tui.bash_verbosity` to.
    #[test]
    fn a_replaced_app_is_given_the_command_level() {
        let commands = crate::commands::builtins();
        let bare = App::new("a/model".to_owned(), History::at(None));
        assert_eq!(
            bare.commands,
            CommandLevel::default(),
            "a bare app carries the default"
        );
        let ready = adopted(bare, &commands, CommandLevel::Output);
        assert_eq!(ready.commands, CommandLevel::Output);
    }

    /// The box's size is the terminal's, not a constant: a short terminal gets a
    /// short box rather than one drawn off the screen.    /// The box's size is the terminal's, not a constant: a short terminal gets a
    /// short box rather than one drawn off the screen.
    #[test]
    fn a_short_terminal_gets_a_short_box() {
        assert!(picker::room(12) < picker::room(40));
        assert!(picker::room(3) >= 1, "one row is always worth showing");
    }

    /// A reply that never lands, which the surface would wait on forever if it
    /// awaited it.
    fn never() -> BoxFuture<'static, Result<String>> {
        Box::pin(std::future::pending())
    }

    /// Flags that the future holding it was dropped, which is what stops the work
    /// behind a reply.
    struct Dropped(Arc<std::sync::atomic::AtomicBool>);

    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    /// A reply that never lands and says when it is dropped.
    fn watched(dropped: &Arc<std::sync::atomic::AtomicBool>) -> BoxFuture<'static, Result<String>> {
        let held = Dropped(Arc::clone(dropped));
        Box::pin(async move {
            let _held = held;
            std::future::pending().await
        })
    }

    fn was(dropped: &Arc<std::sync::atomic::AtomicBool>) -> bool {
        dropped.load(std::sync::atomic::Ordering::SeqCst)
    }

    /// A manager that opens nothing: a box is the surface's own, and asks no one.
    struct NoSessions;

    #[async_trait]
    impl SessionManager for NoSessions {
        async fn create(
            &self,
            _opts: servo_agent_sdk::CreateOpts,
        ) -> Result<servo_agent_sdk::Opened> {
            Err(Error::Other("this manager opens nothing".into()))
        }

        async fn resume(
            &self,
            _opts: servo_agent_sdk::ResumeOpts,
        ) -> Result<servo_agent_sdk::Opened> {
            Err(Error::Other("this manager resumes nothing".into()))
        }

        async fn list(
            &self,
            _filter: servo_agent_sdk::ListFilter,
        ) -> Result<servo_agent_sdk::Listing> {
            Ok(servo_agent_sdk::Listing::default())
        }

        fn models(&self) -> Vec<String> {
            Vec::new()
        }

        async fn close(
            &self,
            _session: Arc<dyn SessionHandle>,
            _reason: servo_agent_sdk::EndReason,
        ) -> Result<()> {
            Ok(())
        }
    }

    fn surface() -> Shared {
        let app = App::new("a/model".to_owned(), History::at(None));
        Shared::detached(app, Arc::new(NoSessions))
    }

    /// Float a box, failing the test rather than hanging it if the surface waits
    /// for a reply that is never coming.
    async fn float(shared: &Shared, title: &str, reply: BoxFuture<'static, Result<String>>) {
        tokio::time::timeout(Duration::from_secs(2), shared.aside(title, reply))
            .await
            .expect("the surface did not wait for the reply")
            .expect("floated");
    }

    /// The command that floated the box returns at once: the surface owns the reply
    /// from here, and the loop it was called from has a stream to keep reading.
    #[tokio::test]
    async fn an_aside_returns_without_waiting_for_the_reply() {
        use futures::FutureExt;

        let shared = surface();
        let returned = shared.aside("btw", never()).now_or_never();

        assert!(matches!(returned, Some(Ok(()))), "it did not wait");
        let app = shared.app();
        let open = app.aside.as_ref().expect("the box is up");
        assert_eq!(open.title, "btw");
        assert_eq!(open.state, crate::aside::State::Pending);
        assert!(app.blocks.is_empty(), "nothing is said in the transcript");
        drop(app);
        assert!(
            shared.take_aside().is_some(),
            "the reply is parked for the loop"
        );
    }

    /// What is parked is handed over once: the loop that took it owns it.
    #[tokio::test]
    async fn the_parked_reply_is_handed_over_once() {
        let shared = surface();
        assert!(shared.take_aside().is_none(), "nothing was floated");
        float(&shared, "btw", never()).await;
        assert!(shared.take_aside().is_some());
        assert!(shared.take_aside().is_none(), "it is the loop's now");
    }

    /// One aside at a time: floating another puts its reply where the first was and
    /// drops the first, which is how the work behind it is stopped.
    #[tokio::test]
    async fn a_second_aside_drops_the_reply_of_the_first() {
        let first = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let second = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let shared = surface();

        float(&shared, "one", watched(&first)).await;
        assert!(!was(&first), "parked, not dropped");
        float(&shared, "two", watched(&second)).await;

        assert!(was(&first), "the replaced reply is dropped");
        assert!(!was(&second));
        assert_eq!(
            shared
                .app()
                .aside
                .as_ref()
                .map(|open| open.title.clone())
                .as_deref(),
            Some("two")
        );
        drop(shared.take_aside());
        assert!(was(&second), "and so is one nobody took");
    }

    /// A reply that panics is the box's failure, not an unwind through the loop that
    /// closes the session.
    #[tokio::test]
    async fn a_reply_that_panics_is_a_failure_rather_than_an_unwind() {
        let shared = surface();
        float(&shared, "btw", Box::pin(async { panic!("it fell over") })).await;

        let landed = shared.take_aside().expect("parked").await;

        let error = landed.expect_err("a panic is a failure");
        assert!(error.to_string().contains("it fell over"), "{error}");
    }

    /// A different session is a different surface: the box and what it waits on do
    /// not follow the person into it.
    #[tokio::test]
    async fn a_switched_to_session_has_no_box() {
        let shared = surface();
        float(&shared, "btw", never()).await;

        shared.replace(App::new("b/model".to_owned(), History::at(None)));

        assert!(shared.app().aside.is_none());
    }
}
