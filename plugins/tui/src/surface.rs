//! What a slash command shares with the loop that runs the surface.
//!
//! A command runs inside this loop but is written for any surface, so it reaches
//! this one through [`FrontendServices`]: printing, asking, picking, and switching
//! sessions all come back here. The state a command touches is therefore behind
//! locks rather than owned by the loop — a command's `await` points are ones the
//! loop resumes from inside itself, and the two cannot both hold it.

use std::fmt::Write as _;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use crossterm::event::{
    Event as Input, EventStream, KeyCode, KeyEvent, KeyEventKind, KeyModifiers,
};
use futures::StreamExt;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use servo_plugin_api::{
    Error, FrontendServices, PickItem, Result, SessionHandle, SessionManager, SlashCommand,
    StreamItem,
};

use crate::app::{App, Block};
use crate::frontend::TICK;
use crate::terminal::Screen;
use crate::view::{self, View};

/// The terminal, the app, and the keys, as a command sees them.
pub(crate) struct Shared {
    app: Mutex<App>,
    screen: Mutex<Screen>,
    terminal: Mutex<Terminal<CrosstermBackend<io::Stdout>>>,
    keys: tokio::sync::Mutex<EventStream>,
    commands: Vec<Arc<dyn SlashCommand>>,
    manager: Arc<dyn SessionManager>,
    switched: Mutex<Option<Arc<dyn SessionHandle>>>,
    /// Every frame the surface draws goes through here, so a command's frames
    /// are measured as well as the loop's.
    frames: Mutex<Frames>,
}

impl Shared {
    /// The surface, before the first frame is drawn.
    pub(crate) fn new(
        app: App,
        screen: Screen,
        terminal: Terminal<CrosstermBackend<io::Stdout>>,
        commands: Vec<Arc<dyn SlashCommand>>,
        manager: Arc<dyn SessionManager>,
    ) -> Self {
        Self {
            app: Mutex::new(app),
            screen: Mutex::new(screen),
            terminal: Mutex::new(terminal),
            keys: tokio::sync::Mutex::new(EventStream::new()),
            commands,
            manager,
            switched: Mutex::new(None),
            frames: Mutex::new(Frames::new()),
        }
    }

    /// The app, for a caller that might be holding nothing else.
    pub(crate) fn app(&self) -> MutexGuard<'_, App> {
        self.app.lock().unwrap_or_else(|poison| poison.into_inner())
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
        let mut app = self.app();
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
        let mut settled = view::Settled {
            top: app.scroll,
            follow: app.follow,
        };
        // A frame in an untraced run is not timed at all: two clock reads and a
        // lock per frame to measure something nobody subscribed to is a cost the
        // sixty-first of the second pays for the first.
        let began = traced().then(Instant::now);
        terminal
            .draw(|frame| settled = view::draw(frame, &View::from(&*app)))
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
        match keys.next().await {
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

    /// Put a different session's app up, after a switch.
    pub(crate) fn replace(&self, app: App) {
        *self.app.lock().unwrap_or_else(|poison| poison.into_inner()) = app;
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
    pub(crate) fn find(&self, name: &str) -> Option<&Arc<dyn SlashCommand>> {
        named(&self.commands, name)
    }

    /// Leave an ask with no answer, and take back the half-typed one: the prompt is
    /// the next turn's, so an abandoned answer left in it would go off on Enter.
    fn unanswered(&self) -> String {
        self.app().drop_answer();
        String::new()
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

    /// Ask, and give back what was typed up to Enter.
    ///
    /// An empty line, Escape, or ctrl-c is no answer at all: the command that
    /// asked says what it does with nothing, and `/model` with nothing changes
    /// nothing.
    async fn ask(&self, question: &str) -> Result<String> {
        {
            let mut app = self.app();
            app.note(question.to_owned());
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
                    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                    match key.code {
                        KeyCode::Esc => return Ok(self.unanswered()),
                        KeyCode::Char('c') if ctrl => return Ok(self.unanswered()),
                        KeyCode::Enter if submits(&key) => return Ok(self.app().take_answer()),
                        _ => {
                            // Every other key edits the line the way it would edit
                            // a turn being typed: the prompt is one prompt.
                            self.app().key(key);
                            self.draw()?;
                        }
                    }
                }
                Input::Paste(text) => {
                    self.app().input.insert(&text);
                    self.draw()?;
                }
                Input::Resize(_, _) => self.draw()?,
                Input::FocusGained | Input::FocusLost | Input::Mouse(_) => {}
            }
        }
    }

    async fn pick(&self, title: &str, items: Vec<PickItem>) -> Result<Option<usize>> {
        if items.is_empty() {
            return Ok(None);
        }
        let mut list = String::new();
        // Every row is drawn: a picker that stopped at the screen would leave the
        // rest of what a command offered impossible to name, and `/resume` can
        // supply more sessions than fit. The terminal scrolls; a choice does not.
        for (at, item) in items.iter().enumerate() {
            let _ = write!(list, "{}. {}", at + 1, item.label);
            if let Some(detail) = &item.detail {
                let _ = write!(list, " — {detail}");
            }
            list.push('\n');
        }
        self.print(&list);
        let answer = self.ask(title).await?;
        Ok(picked(&answer, items.len()))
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

    fn slash_commands(&self) -> Vec<(String, String)> {
        listed(&self.commands)
    }

    fn quit(&self) {
        self.app().quit = true;
    }
}

/// The rows `/help` lists, from the commands the build registered.
///
/// An alias is a spelling of a command and not a second one, so it is listed
/// under the name it reaches: `/exit` appears because it can be typed, and says
/// which command it runs.
pub(crate) fn listed(commands: &[Arc<dyn SlashCommand>]) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    for command in commands {
        let name = command.name();
        rows.push((name.to_owned(), command.summary().to_owned()));
        for alias in command.aliases() {
            rows.push((
                (*alias).to_owned(),
                format!("{} (same as `/{name}`)", command.summary()),
            ));
        }
    }
    rows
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
            target: "servo_tui",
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

fn picked(answer: &str, len: usize) -> Option<usize> {
    let named = answer.trim().parse::<usize>().ok()?;
    named.checked_sub(1).filter(|at| *at < len)
}

/// A terminal that cannot be driven is a surface that cannot run.
pub(crate) fn terminal_error(error: io::Error) -> Error {
    Error::Other(format!("the terminal could not be driven: {error}"))
}

/// Whether a key is the one that submits an answer.
///
/// A modified Enter is how a prompt that takes more than a line says one: the
/// prompt a turn is typed in inserts a newline on shift-enter and alt-enter, so
/// the answer gets the same keys and only a plain Enter ends it.
fn submits(key: &KeyEvent) -> bool {
    key.code == KeyCode::Enter
        && !key
            .modifiers
            .intersects(KeyModifiers::ALT | KeyModifiers::SHIFT)
}

#[cfg(test)]
mod tests {
    use crossterm::event::KeyEvent;

    use super::*;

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

    /// An answer names the row it was read from, so the first row is one and the
    /// math that turns it into an index has to subtract exactly once.
    #[test]
    fn an_answer_names_the_row_it_was_read_from() {
        assert_eq!(picked("1", 3), Some(0));
        assert_eq!(picked("3", 3), Some(2));
        assert_eq!(picked(" 2 ", 3), Some(1));
        assert_eq!(picked("0", 3), None, "the list starts at one");
        assert_eq!(picked("4", 3), None, "there is no fourth row");
        assert_eq!(picked("", 3), None);
        assert_eq!(picked("two", 3), None);
    }

    /// An answer is submitted on a plain Enter: the modified Enter that inserts a
    /// newline in a turn's prompt is a newline in an answer too, so a command
    /// asking for several lines is not handed half of one.
    #[test]
    fn only_a_plain_enter_submits_an_answer() {
        assert!(submits(&KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)));
        for modifiers in [
            KeyModifiers::SHIFT,
            KeyModifiers::ALT,
            KeyModifiers::SHIFT | KeyModifiers::ALT,
        ] {
            assert!(
                !submits(&KeyEvent::new(KeyCode::Enter, modifiers)),
                "{modifiers:?} is a newline, not an answer"
            );
        }
        assert!(!submits(&KeyEvent::new(
            KeyCode::Char('a'),
            KeyModifiers::NONE
        )));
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

    /// Every row a command offered is drawn, so a long list is still a list where
    /// the last row can be named.
    #[test]
    fn the_last_row_of_a_long_list_can_be_named() {
        assert_eq!(picked("50", 50), Some(49));
        assert_eq!(picked("51", 50), None, "there is no fifty-first row");
    }
}
