//! The interactive surface: a session, a transcript, and a prompt.
//!
//! The loop is one `select` over three things that can happen — the session wrote
//! an event, a key was pressed, time passed — and one draw after each. Drawing on a
//! timer rather than on every delta is what keeps a fast reply from spending the
//! turn redrawing: the deltas fold in as they arrive, and the screen catches up at
//! the next tick or at the next keystroke.
//!
//! A line that opens with `/` does not reach the session. It names a slash command
//! the build registered, which runs here and talks to the person instead: what it
//! says is a block in the transcript, and none of it is logged.

use std::fmt;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::Duration;

use async_trait::async_trait;
use crossterm::event::{Event as Input, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use futures::{FutureExt, StreamExt};
use servo_agent_sdk::palette::Palette;
use servo_agent_sdk::{
    CreateOpts, Delivery, EndReason, Error, EventStream, Frontend, FrontendHost, FrontendServices,
    FrontendStart, Opened, Placed, PromptAdornment, Result, ResumeOpts, SessionControl,
    SessionHandle, SessionSurfaces, Sessions, SlashCommandEntry, StatusContribution, StreamItem,
    TurnOutcome, Warning,
};
use servo_agent_sdk::{EventPayload, SessionId, TurnId, TurnReason};
use tokio::time::Instant;

use crate::app::{Action, App, Block, Compactor, ERROR_ABOVE, NoteKind};
use crate::calls::{Calls, Came, Kind, Landed};
use crate::commands;
use crate::editor::Edited;
use crate::held::{Ahead, Ending, Position, Work};
use crate::history::{self, History};
use crate::keymap_file;
use crate::leaving::{Going, Leaving};
use crate::notice;
use crate::offers::Offers;
use crate::opening::{self, Ended, Ready, Taken};
use crate::seen;
use crate::surface::{Shared, Signals, terminal_error};
use crate::trace;

/// How often the screen catches up with what arrived. A delta is not a reason to
/// draw: a fast reply sends hundreds of them and the eye sees none of them.
///
/// 33 ms rather than 60 ms so the oldest undrawn delta waits at most about one
/// tick, plus the frame, against the 50 ms p95 target. Marks and spinner wedges
/// turn every fourth tick so the motion on screen still reads at about the same
/// pace as before.
pub(crate) const TICK: Duration = Duration::from_millis(33);

/// How long a command or a switch runs before the surface says it is busy: long
/// enough that one which answers at once does not flash a row.
pub(crate) const NOTICE: Duration = Duration::from_millis(200);

/// What the surface says it is doing while a session put away takes its time to close.
const CLOSING: &str = "Closing the previous session";

/// How long the events of a finished turn are still collected before the outcome
/// settles what the turn did. The stream can answer that nothing is ready while
/// events are still queued, so a drain that stops at the first quiet read would
/// leave the turn's last events behind the outcome.
const SETTLE: Duration = Duration::from_secs(2);

/// How long a read waits for the next event of a finished turn. The turn is over,
/// so this is not a wait for work: it is how long the queue is given to be read.
const QUIET: Duration = Duration::from_millis(250);

/// The terminal frontend.
#[derive(Default)]
pub(crate) struct Interactive {
    /// The commands the build registered, set once before the surface runs.
    commands: OnceLock<Vec<Arc<SlashCommandEntry>>>,
    adornments: OnceLock<Vec<Arc<dyn PromptAdornment>>>,
    /// The build's live statuses, set once before the surface runs.
    statuses: OnceLock<Vec<Arc<dyn StatusContribution>>>,
}

impl fmt::Debug for Interactive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Interactive")
            .field("commands", &self.commands.get().map(Vec::len))
            .field("adornments", &self.adornments.get().map(Vec::len))
            .field("statuses", &self.statuses.get().map(Vec::len))
            .finish()
    }
}

#[async_trait]
impl Frontend for Interactive {
    fn id(&self) -> &str {
        "tui"
    }

    fn install(&self, commands: Vec<Arc<SlashCommandEntry>>) {
        // Once, before `run`: a command set that arrived mid-session would be a
        // second build of the registry, which is a bug in whoever installed it.
        let _ = self.commands.set(commands);
    }

    fn install_prompt_adornments(&self, adornments: Vec<Arc<dyn PromptAdornment>>) {
        let _ = self.adornments.set(adornments);
    }

    fn install_statuses(&self, statuses: Vec<Arc<dyn StatusContribution>>) {
        let _ = self.statuses.set(statuses);
    }

    async fn run(&self, host: FrontendHost, start: FrontendStart) -> Result<u8> {
        let signals = Signals::install();
        // Ahead of everything that is read: until it is, the terminal prints what is
        // typed on the shell's screen.
        self.run_on(Taken::take(), host, start, signals).await
    }
}

impl Interactive {
    /// Run the surface on `terminal`, from the first frame until it has given it back.
    async fn run_on(
        &self,
        terminal: io::Result<Taken>,
        host: FrontendHost,
        start: FrontendStart,
        signals: Arc<Signals>,
    ) -> Result<u8> {
        let caps = Capabilities::of(&host);
        // Read before anything is drawn: the startup question is answered with these
        // keys too. What is wrong with the file is said once the surface is up.
        let (keymap, key_warnings) = keymap_file::load(history::home().as_deref());
        let Taken {
            screen,
            terminal,
            keys,
        } = match terminal {
            Ok(taken) => taken,
            Err(error) => {
                let error = terminal_error(error);
                return opening::without_terminal(caps, start, &signals, error).await;
            }
        };
        trace::install();
        let shared = Arc::new(Shared::new(
            opening::blank(&start, keymap, History::load()),
            screen,
            terminal,
            keys,
            self.commands.get().cloned().unwrap_or_default(),
            self.adornments.get().cloned().unwrap_or_default(),
            host,
            Arc::clone(&signals),
        ));
        shared.set_statuses(self.statuses.get().cloned().unwrap_or_default());
        show(shared, caps, start, key_warnings, signals).await
    }
}

/// Open the session on a surface that is up already, and show it until the person leaves.
pub(crate) async fn show(
    shared: Arc<Shared>,
    caps: Capabilities,
    start: FrontendStart,
    warnings: Vec<Warning>,
    signals: Arc<Signals>,
) -> Result<u8> {
    let task = start.task.clone();
    let ready = match opening::begin(&shared, &signals, &caps, start, warnings).await? {
        Ended::Ready(ready) => ready,
        Ended::Left(code) => return Ok(code),
    };
    // A failure once the session is open still gives it back: the manager
    // holds the closer, so a session returned without one keeps its teardown,
    // and whatever runs at the end of a session, from happening.
    let mut kept = Arc::clone(&ready.session);
    match attend(shared, *ready, task, &mut kept, caps.clone(), signals).await {
        Ok(code) => Ok(code),
        Err(error) => {
            // The session that failed is the one being shown, which a `/new` or
            // `/resume` may have replaced since this began. Keeping the handle
            // rather than the session it first named is what closes the right
            // one, and the one a switch closed stays closed.
            let _ = caps.sessions.close(kept, EndReason::Error).await;
            Err(error)
        }
    }
}

/// The capabilities a surface reads from its host, taken once per run.
#[derive(Clone)]
pub(crate) struct Capabilities {
    pub(crate) sessions: Arc<dyn Sessions>,
    pub(crate) control: Option<Arc<dyn SessionControl>>,
    pub(crate) surfaces: Option<Arc<dyn SessionSurfaces>>,
}

impl Capabilities {
    fn of(host: &FrontendHost) -> Self {
        Self {
            sessions: host.sessions(),
            control: host.control(),
            surfaces: host.surfaces(),
        }
    }
}

/// Draw, fold, and answer keys until the surface quits.
async fn attend(
    shared: Arc<Shared>,
    ready: Ready,
    task: Option<String>,
    session: &mut Arc<dyn SessionHandle>,
    caps: Capabilities,
    signals: Arc<Signals>,
) -> Result<u8> {
    let stream = ready.show(&shared);
    // A task the command line named is the session's first turn, sent the way a
    // typed prompt is, so the surface opens on a turn already running rather than
    // on an empty transcript nobody asked it to wait for.
    let mut monitor = Monitor::default();
    if let Some(task) = task {
        {
            // Sent without asking where the session belongs, so it is placed: a
            // session that has run a turn must not be moved to a worktree after it.
            let mut app = shared.app();
            app.placed = true;
            app.sent(task.clone());
        }
        if let Err(error) = monitor.send(session, task.clone(), &task) {
            shared.give_back().await;
            return Err(error);
        }
    }
    let mut attended = Attended {
        shared,
        session,
        caps,
        signals,
        stream,
        monitor,
        reply: Reply::default(),
        agents: crate::agents::Watch::default(),
        offers: Offers::default(),
        leaving: None,
        dirty: true,
        arrived: false,
        resized: false,
    };
    // A failure from here on is a failure of a surface that is up, not of the
    // start: the session is open and has a log, so this is held until the
    // session is closed and its id printed rather than returned as a session
    // that never began, which would drop the only pointer to what the run kept.
    let failure = attended.run().await.err();
    attended.leave(failure).await
}

/// The surface while it is up: what the loop holds between one event and the next.
struct Attended<'a> {
    shared: Arc<Shared>,
    session: &'a mut Arc<dyn SessionHandle>,
    caps: Capabilities,
    signals: Arc<Signals>,
    stream: EventStream,
    /// Watching the session go idle is what lets the surface leave a turn whose
    /// finish event it will never see: a log write that fails once is latched,
    /// and the actor stays silent about the turn it could not record. The probe
    /// is polled rather than awaited so the fold keeps draining while a turn runs.
    monitor: Monitor,
    /// The answer a floated box is waiting on, polled by the loop rather than
    /// inside the command that floated it: that command is awaited by the loop,
    /// so the session's events would not be read for as long as the answer took.
    reply: Reply,
    /// What the open `/agents` screen is waiting on, polled here for the same reason.
    agents: crate::agents::Watch,
    /// What the command on the line is being asked about its arguments.
    offers: Offers,
    /// The person asked to leave, and the session may be about to come to rest.
    leaving: Option<Asked>,
    dirty: bool,
    /// Whether a folded event changed something the screen shows since the last
    /// frame. A burst of deltas folds without drawing; the next tick puts one
    /// frame up for the whole burst.
    arrived: bool,
    /// A resize is another thing that arrives in bursts, one report per step of
    /// a window drag. Deferring it to the same tick coalesces the burst into one
    /// layout instead of laying the whole transcript out per step.
    resized: bool,
}

/// A person who asked to leave, before it is known whether there is something to ask them.
///
/// A turn's finish is on the stream before the session counts itself idle, and the surface
/// runs on another thread than the session, so it can fold the finish and be asked to leave
/// inside that gap. With nothing in flight on screen the session is given until then to
/// agree. With a turn in flight it is asked once: the person is leaving mid-turn.
struct Asked {
    until: Instant,
    /// The lines sent since were sent after it.
    since: Position,
}

impl Attended<'_> {
    /// Draw, and answer whatever comes next, until the surface is left.
    async fn run(&mut self) -> Result<()> {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            self.answer_leaving();
            if self.dirty {
                // Taking the terminal back from a hook that panicked belongs to
                // the draw rather than to the loop: a command prints and asks on
                // its own, and those frames would otherwise land on the shell's
                // screen in cooked mode.
                self.shared.draw()?;
                self.dirty = false;
                self.resized = false;
            }
            if self.shared.app().quit {
                break;
            }
            self.follow_turn();
            // Ahead of the release, which waits for the answer a box was floated for.
            self.reply.follow(&self.shared);
            if self.release().await? {
                continue;
            }
            self.agents.follow(&self.shared.app(), self.session);
            self.follow_offers();
            tokio::select! {
                // Folded without a draw: a burst of deltas is one redraw on the
                // next tick, not one redraw each.
                item = self.stream.next() => match item {
                    Some(item) => self.take_in(item),
                    None => break,
                },
                event = self.shared.next_key() => match event {
                    Some(Input::Key(key)) => {
                        let action = pressed(&self.shared, key);
                        self.act(action).await?;
                    }
                    Some(Input::Paste(text)) => {
                        self.shared.app().paste(&text);
                        self.dirty = true;
                    }
                    // The wheel moves the transcript, and only that: a click
                    // is not a thing this surface has a target for, so it
                    // asks for no frame.
                    Some(Input::Mouse(mouse)) => {
                        if self.shared.app().wheel(&mouse) {
                            self.dirty = true;
                        }
                    }
                    // A different size is a different transcript: the terminal
                    // keeps nothing and the next draw lays it out again. The
                    // tick schedules that draw so a drag's resize reports
                    // become one frame.
                    Some(Input::Resize(_, _)) => self.resized = true,
                    // The stream is over: there is no key left to route, and a
                    // redraw on a stream that stays ready would spin.
                    None => break,
                    // Focus changes and other terminal-only reports are
                    // dropped by the surface; they draw nothing.
                    Some(_) => {}
                },
                // The answer to a box a command floated. The turn behind it is
                // still being read and drawn by the arms around this one.
                landed = self.reply.landed(), if self.reply.is_waiting() => {
                    self.shared.app().landed(landed);
                    self.dirty = true;
                }
                offered = self.offers.landed(), if self.offers.is_waiting() => {
                    self.shared.app().offered = offered;
                    self.dirty = true;
                }
                // Heard here because waiting for it where it was made would hold the
                // frame and the keys: a turn can take as long to start as an OS
                // keychain prompt stays up.
                Some(landed) = self.monitor.calls.next() => self.land(landed),
                news = self.agents.next() => {
                    self.arrived |= self.agents.heard(&mut self.shared.app(), news);
                }
                // A termination signal the process was sent rather than
                // typed: raw mode turns a typed Ctrl-C into a keypress. A
                // supervisor's or a `kill` stops the surface on the ordinary
                // path, so the turn is interrupted and closed and the
                // terminal is given back.
                _ = self.signals.shutdown() => {
                    self.shared.app().quit = true;
                    self.dirty = true;
                }
                _ = tick.tick() => self.tick(),
            }
        }
        Ok(())
    }

    /// Send the next line that was held, once it can go, and say whether anything was
    /// done about the lines that wait.
    async fn release(&mut self) -> Result<bool> {
        let idle = self.at_rest();
        let unsaid = self.is_owed_an_ending(idle);
        let ahead = self.ahead();
        let action = {
            let mut app = self.shared.app();
            match ahead {
                Some(ahead) => app.waiting.bar(ahead),
                None => app.waiting.unbar(),
            }
            if unsaid { None } else { app.release(idle) }
        };
        match action {
            Some(action) => self.act(action).await.map(|()| true),
            None => Ok(false),
        }
    }

    /// What a line that is sent now has to wait for, when it cannot go yet. A command that
    /// starts was sent last of all, whatever is still to be heard of a turn before it.
    fn ahead(&self) -> Option<Ahead> {
        let beside = self.under_way();
        match self.monitor.calls.ahead(self.session, beside) {
            Some(Ahead::Work(work)) => Some(Ahead::Work(work)),
            _ if self.monitor.settling.is_some() => Some(Ahead::Work(Work::Turn)),
            None if self.leaving.is_some() => Some(Ahead::Answer(beside)),
            asked => asked,
        }
    }

    /// The work that goes on, and is not over before it is known how it ended.
    fn under_way(&self) -> Option<Work> {
        let app = self.shared.app();
        match app.person_running() {
            true => Some(Work::Shell),
            false => (app.status.busy() || self.monitor.watching.is_some()).then_some(Work::Turn),
        }
    }

    /// Whether nothing is going on that a line could still be waiting for.
    ///
    /// Asked of the session and not only of the screen: a turn just sent is not on the
    /// screen yet, and a command for the shell is refused beside one.
    fn at_rest(&self) -> bool {
        !self.shared.app().status.busy()
            && !self.monitor.calls.busy(self.session)
            && self.monitor.watching.is_none()
            && self.monitor.settling.is_none()
            && !self.reply.is_waiting()
            && self.session.wait_idle().now_or_never().is_some()
    }

    /// Whether the session may still be about to say how the line that was let go ended.
    /// A session is at rest as soon as it has committed an ending, and a stream can answer
    /// that nothing is ready while it holds it, so a line is not judged on what has been
    /// read by chance.
    fn is_owed_an_ending(&mut self, idle: bool) -> bool {
        let owed = {
            let app = self.shared.app();
            // Nothing is released while the person is leaving or a permission question is
            // up, so there is nothing to judge.
            idle && app.leaving.is_none() && app.permissions.is_empty() && app.waiting.unsaid()
        };
        if !owed {
            self.monitor.hearing = None;
            return false;
        }
        let hearing = &mut self.monitor.hearing;
        !hearing.get_or_insert_with(Patience::new).over()
    }

    /// Ask the command on the line what finishes its arguments.
    fn follow_offers(&mut self) {
        let typed = self
            .shared
            .app()
            .completing()
            .map(|(name, args)| (name.to_owned(), args.to_owned()));
        let line = typed.as_ref().map(|(name, args)| (&**name, &**args));
        self.offers.follow(line, |name, args| {
            let command = self.shared.find(name)?;
            Some(crate::offers::ask(
                command,
                args.to_owned(),
                self.shared.reading(),
                Arc::clone(self.session),
            ))
        });
    }

    /// Take in what the session said next.
    fn take_in(&mut self, item: StreamItem) {
        // What it answered comes before what it did after that: a steered line is booked
        // before the turn that read it says so.
        self.hear_answers();
        let settling = self.monitor.settling.as_ref();
        let closes = settling.is_some_and(|settling| {
            let turn = settling.outcome.as_ref().map(|outcome| &outcome.turn_id);
            closes_turn(&item, turn)
        });
        self.fold(item);
        self.monitor.heard();
        if closes {
            self.settle();
        }
    }

    /// Fold one event in without drawing it.
    fn fold(&mut self, item: servo_agent_sdk::StreamItem) {
        let refresh = touches_reasoning(&item);
        let mode = permission::touches_mode(&item);
        let changed = self.shared.fold(item);
        if refresh {
            refresh_reasoning(&self.shared, &**self.session);
        }
        if mode {
            self.refresh_permissions();
        }
        self.arrived |= changed || refresh || mode;
    }

    /// Move the clocks, and draw when something on screen changed.
    fn tick(&mut self) {
        let background =
            refresh_background(&self.shared, &**self.session) | self.recount_before_leaving();
        let closing = self.say_closing();
        let spinned = self.shared.app().spin();
        if self.arrived
            || background
            || closing
            || spinned
            || self.resized
            || self.shared.plugin_adornments()
            || self.shared.plugin_status_changed()
        {
            self.arrived = false;
            self.resized = false;
            self.dirty = true;
        }
    }

    /// Say that a session put away is still being closed, once that has taken long enough to
    /// notice and while the one on screen has nothing to say itself. Says whether that
    /// changed what is shown.
    fn say_closing(&self) -> bool {
        let closing = self.monitor.calls.closing();
        let noticed = closing.is_some_and(|since| since.elapsed() >= NOTICE);
        let mut app = self.shared.app();
        let label = (noticed && !app.status.busy()).then(|| CLOSING.to_owned());
        let changed = app.activity != label;
        app.activity = label;
        changed
    }

    /// Watch the running turn, and take in how it ended once it has settled.
    fn follow_turn(&mut self) {
        // A command the person ran is busy and is no turn: the session has
        // no outcome to report for it, so watching for one would end the
        // run as a turn that could not be reported on.
        //
        // Asked under one lock: the mutex is not reentrant, so a second
        // `shared.app()` in the same condition would wait for the first.
        let turn_running = {
            let app = self.shared.app();
            app.status.busy() && !app.person_running()
        };
        if self.monitor.settling.is_none() {
            if turn_running && self.monitor.watching.is_none() {
                self.monitor.watch(Arc::clone(self.session));
            }
            if let Some(ended) = self.monitor.settled() {
                // A turn whose closing event has already been folded is
                // over: the surface saw it go idle, and there is nothing
                // left to collect. One the session cannot report an
                // outcome for names no turn, so whether it said all it
                // will is not known.
                let closed = ended.is_ok() && !self.shared.app().status.busy();
                self.monitor.settling = Some(Settling {
                    outcome: ended.ok(),
                    patience: Patience::new(),
                });
                if closed {
                    self.settle();
                }
            }
        }
        // Looked at on every pass, and the clock makes one of those at every tick.
        let settling = self.monitor.settling.as_ref();
        if settling.is_some_and(|settling| settling.patience.over()) {
            self.settle();
        }
        // A prompt a locked send left owed is stored on any pass that finds
        // the surface idle, not only the pass that saw a turn end: the flush
        // takes the lock without waiting, so a send that met another
        // session's write has to be tried again, and a command that ran
        // with no turn behind it has no turn ending to be tried on.
        if !self.shared.app().status.busy() {
            self.shared.app().history.flush();
        }
    }

    /// Take in the outcome of a turn that has said all it will.
    fn settle(&mut self) {
        let Some(settling) = self.monitor.settling.take() else {
            return;
        };
        refresh_reasoning(&self.shared, &**self.session);
        refresh_branch(&self.shared, &**self.session);
        self.refresh_permissions();
        settling.show(&mut self.shared.app());
        self.dirty = true;
    }

    /// Ask the session on screen for something, and go on.
    fn call<F>(&mut self, kind: Kind, asking: impl FnOnce(Arc<dyn SessionHandle>) -> F)
    where
        F: Future<Output = Came> + Send + 'static,
    {
        if let Some(landed) = self.monitor.calls.make(self.session, kind, asking) {
            self.hear_answers();
            self.land(landed);
        }
    }

    /// Take in every call that has been answered already, in the order they were.
    fn hear_answers(&mut self) {
        while let Some(landed) = self.monitor.calls.answered() {
            self.land(landed);
        }
    }

    /// Take in what a call came to.
    fn land(&mut self, landed: Landed) {
        // A session that was put away has nothing to say in the one that took its place,
        // but that it did not close: this is where anyone would look for it.
        let closed = matches!(landed.came, Came::Closed(_));
        if !closed && !Arc::ptr_eq(&landed.session, self.session) {
            return;
        }
        match landed.came {
            Came::Sent { taken: Ok(()), .. }
            | Came::Done { done: Ok(()), .. }
            | Came::Closed(Ok(())) => return,
            Came::Closed(Err(error)) => {
                let hint = crate::error_hint::hint(
                    &error,
                    "the replacement session is running; check the session directory is writable and no other servo process holds the old session",
                );
                self.shared.app().warning(unclosed(&error), hint);
            }
            Came::Sent {
                line,
                taken: Err(error),
            } => {
                self.shared.app().discard_mention_notes(&line);
                failed(
                    &self.shared,
                    &error,
                    "check the session is still running, then send it again",
                );
            }
            Came::Steered { line, taken } => {
                steered(&self.shared, self.session, &mut self.monitor, line, taken);
            }
            Came::Done {
                done: Err(error),
                hint,
            } => failed(&self.shared, &error, hint),
            // Its block comes from the events the session commits for it, and there is no
            // turn to watch: the command ending is what returns the surface to idle.
            Came::Shell(Ok(())) => return,
            Came::Shell(Err(error)) => {
                let hint = crate::error_hint::hint(
                    &error,
                    "check the command and try again; /quit closes the session if commands cannot run",
                );
                let mut app = self.shared.app();
                app.report(error.to_string(), hint);
                app.give_back_after(Work::Shell, Ending::Failed);
            }
            Came::Stopped(stopped) => {
                if let Err(error) = stopped {
                    let hint = crate::error_hint::hint(
                        &error,
                        "run /jobs to see what is still running, then try force-stop again",
                    );
                    self.shared.app().report(
                        format!("could not force-stop background jobs: {error}"),
                        hint,
                    );
                }
                refresh_background(&self.shared, &**self.session);
            }
            Came::Permitted(taken) => self.permitted(taken),
            Came::Saved(warnings) => {
                for warning in warnings {
                    self.shared.warn(&warning);
                }
            }
            Came::Mode {
                changed,
                report,
                since,
            } => self.mode_settled(changed, report, since),
        }
        self.dirty = true;
    }

    /// Do what a key asked for.
    async fn act(&mut self, action: Action) -> Result<()> {
        match action {
            Action::None => self.dirty = true,
            Action::Send(line) => {
                if let Some(next) = deliver(
                    &self.shared,
                    &mut *self.session,
                    &self.caps,
                    &mut self.monitor,
                    line,
                )
                .await?
                {
                    self.stream = next;
                }
                self.dirty = true;
            }
            Action::Steer(line) => {
                let wire = self.shared.app().wire(&line);
                self.shared.app().handing();
                self.call(Kind::Ask, |session| async move {
                    let taken = session.steer(servo_agent_sdk::Input::new(wire)).await;
                    Came::Steered { line, taken }
                });
                self.dirty = true;
            }
            Action::Edit => {
                edit_line(&self.shared).await;
                self.dirty = true;
            }
            Action::Shell(command) => self.run_line(command).await?,
            Action::Slash(line) => self.run_slash(line).await?,
            Action::InlineSkills {
                line,
                skills,
                steer,
            } => self.send_skills(line, skills, steer).await?,
            Action::Interrupt => {
                self.call(Kind::Ask, |session| async move {
                    Came::Done {
                        done: session.interrupt().await,
                        hint: "try stopping the turn again; /quit closes the session if it will not stop",
                    }
                });
                self.dirty = true;
            }
            Action::Quit => self.shared.app().leave = true,
            Action::Agents(ask) => {
                self.agents.ask(ask, self.session);
                self.dirty = true;
            }
            Action::Resolve(id, decision) => {
                // Refused only when the request is no longer
                // pending, which the reader should know.
                self.call(Kind::Ask, |session| async move {
                    Came::Done {
                        done: session.resolve_approval(&id, decision).await,
                        hint: "the request is no longer pending; answer the prompt that is on screen",
                    }
                });
                self.dirty = true;
            }
            Action::ResolveQuestion(id, reply) => {
                self.call(Kind::Ask, |session| async move {
                    Came::Done {
                        done: session.resolve_question(&id, reply).await,
                        hint: "the question is no longer pending; answer the prompt that is on screen",
                    }
                });
                self.dirty = true;
            }
            Action::ResolvePermission(id, answer) => {
                self.answer_permission(id, answer);
                self.dirty = true;
            }
            Action::CyclePermissions => {
                self.next_mode();
                self.dirty = true;
            }
            Action::ForceStop => {
                if let Some(background) = self.session.background() {
                    self.call(Kind::Ask, |_| async move {
                        Came::Stopped(background.stop_all().await)
                    });
                }
                self.dirty = true;
            }
        }
        Ok(())
    }

    /// Leave on a signal, and for a person who asked to when nothing is going;
    /// otherwise ask them whether to end what is.
    ///
    /// A signal and a terminal that is gone never ask: nobody is there to answer.
    fn answer_leaving(&mut self) {
        if self.signals.shutdown_requested() {
            self.shared.app().quit = true;
            return;
        }
        if std::mem::take(&mut self.shared.app().leave) && self.leaving.is_none() {
            self.leaving = Some(Asked {
                until: Instant::now() + QUIET,
                since: self.shared.app().waiting.position(),
            });
        }
        let Some(asked) = &self.leaving else {
            return;
        };
        let turn = self.session.wait_idle().now_or_never().is_none();
        // Looked at on every pass, and the clock makes one of those at every tick.
        if turn && !self.shared.app().status.busy() && Instant::now() < asked.until {
            return;
        }
        let since = asked.since;
        self.leaving = None;
        refresh_background(&self.shared, &**self.session);
        let going = self.going(turn);
        let mut app = self.shared.app();
        match going.any() {
            true => {
                app.leaving = Some(Leaving::new(going));
                app.give_back_since(since, "you asked to quit");
            }
            false => app.quit = true,
        }
        self.dirty = true;
    }

    /// What leaving now would end, `turn` being whether the session is at work.
    fn going(&self, turn: bool) -> Going {
        let app = self.shared.app();
        let command = app.person_running() || self.monitor.calls.start_a_command(self.session);
        Going {
            turns: usize::from(turn && !command),
            commands: usize::from(command),
            agents: app.live_agents,
            jobs: app.background_jobs,
        }
    }

    /// Count again what the question about leaving names, and leave once it is
    /// nothing: the person asked to, and there is nothing left to ask about. Says
    /// whether that changed anything.
    fn recount_before_leaving(&self) -> bool {
        if self.shared.app().leaving.is_none() {
            return false;
        }
        let turn =
            self.shared.app().status.busy() || self.session.wait_idle().now_or_never().is_none();
        let going = self.going(turn);
        let mut app = self.shared.app();
        app.quit |= !going.any();
        app.quit
            || app
                .leaving
                .as_mut()
                .is_some_and(|leaving| leaving.recount(going))
    }

    /// Load the skills a line names and send them with it.
    async fn send_skills(&mut self, line: String, skills: Vec<String>, steer: bool) -> Result<()> {
        // The line is what was typed, with any files it named
        // shown beside it, and what the session receives is the
        // loaded skills with the line as their arguments.
        let wired = self.shared.app().wire(&line);
        let suffix = wired.strip_prefix(&line).unwrap_or_default().to_owned();
        let files = crate::mention::split(&wired)
            .map(|(_, files)| files)
            .unwrap_or_default();
        self.shared.app().slashed_with(&line, files.clone());
        let loaded = inline_skills_loaded(&self.shared, self.session, &skills).await;
        let sent = match loaded {
            Some(turns) if !turns.is_empty() => {
                let turn = format!("{}{suffix}", crate::app::inline_skill_turn(&turns, &line));
                send_inline_skill_turn(
                    &self.shared,
                    self.session,
                    &self.caps,
                    &mut self.monitor,
                    InlineSkillTurn {
                        turn,
                        line: &line,
                        files,
                        steer,
                    },
                )
                .await?
            }
            _ => {
                let mut app = self.shared.app();
                app.discard_mention_notes(&line);
                app.give_back_because(None, ERROR_ABOVE);
                None
            }
        };
        if let Some(next) = sent {
            self.stream = next;
        }
        self.dirty = true;
        Ok(())
    }

    /// Run a slash command, and send what it asked to send.
    async fn run_slash(&mut self, line: String) -> Result<()> {
        echo(&self.shared, &line);
        // A command can want back what a session put away holds until it is closed: its log,
        // or the worktree it works in.
        if !commands::leaves(&line) {
            self.until_closed().await;
        }
        let ran = if self.signals.shutdown_requested() {
            None
        } else if slash_is_cancellable(&self.shared, &line) {
            slash_cancellable(&self.shared, self.session, &line, &self.signals).await
        } else {
            slash_while_running(&self.shared, self.session, &line).await
        };
        if self.signals.shutdown_requested() {
            self.shared.app().quit = true;
            self.dirty = true;
            return Ok(());
        }
        if let Some((next, said)) = ran {
            self.stream = switch(
                &self.shared,
                &mut *self.session,
                next,
                said,
                &self.caps,
                &mut self.monitor,
            )
            .await?;
        } else {
            self.refresh_permissions();
        }
        // A `/reload` can change what the sandbox protects, and a
        // mention is kept from what it protects.
        self.shared.app().protected = protected(&**self.session);
        // What the command asked to send goes to the session
        // now on screen, the way a typed line would, placement
        // included: a skill submitted as the first thing typed
        // must settle where the session belongs too, or the
        // next typed prompt would ask again and could move the
        // session out from under the turn just sent.
        let submitted = self.shared.take_submitted();
        if let Some(next) = send_command_turns(
            &self.shared,
            self.session,
            &self.caps,
            &mut self.monitor,
            submitted,
            &line,
        )
        .await?
        {
            self.stream = next;
        }
        self.dirty = true;
        Ok(())
    }

    /// Wait for every session that was put away to be closed, or for a signal.
    async fn until_closed(&mut self) {
        while self.monitor.calls.closing().is_some() {
            let next = attending(&self.shared, CLOSING, self.monitor.calls.next());
            let landed = tokio::select! {
                biased;
                () = self.signals.shutdown() => return,
                landed = next => landed,
            };
            if let Some(landed) = landed {
                self.land(landed);
            }
        }
    }

    /// Run a `!` line the person typed.
    async fn run_line(&mut self, command: String) -> Result<()> {
        // Where the session belongs is settled first, as a
        // first prompt would: a command run in the checkout
        // the surface started in, before a first prompt moved
        // the session into a worktree, would leave its output
        // in a session the prompt is not sent to.
        let settled = settle_placement(&self.shared, self.session, &self.caps, &mut self.monitor);
        let placed = match settled.await? {
            Settled::Held { problem, hint } => {
                self.shared
                    .app()
                    .unsent(format!("!{command}"), problem, hint);
                false
            }
            Settled::Moved(next) => {
                self.stream = next;
                true
            }
            Settled::Kept | Settled::AlreadyPlaced => true,
        };
        if placed {
            self.call(Kind::Shell, |session| async move {
                Came::Shell(session.run_shell(&command).await.map(drop))
            });
        }
        self.dirty = true;
        Ok(())
    }

    /// Give the terminal back, take in what is still owed, and close every session.
    async fn leave(mut self, failure: Option<Error>) -> Result<u8> {
        // The terminal is the user's again before anything is waited for, and before
        // anything is said: what is said is printed under the surface rather than into it,
        // where it would be drawn over and then wiped.
        self.shared.give_back().await;
        // A turn that ended while the loop was busy elsewhere — a command being
        // awaited, a `/resume` picker open — landed in the stream and not in the
        // app, because nothing was reading. Folded before the close reason is
        // chosen: `/quit` straight after such a turn must not close the turn
        // before it, and a turn that failed must not exit 0.
        for item in drain(&mut self.stream) {
            self.shared.app().apply(item);
        }
        // Nor is a turn that has ended still settling once nobody watches it.
        if let Some(settling) = self.monitor.settling.take() {
            settling.show(&mut self.shared.app());
        }

        // Only a turn still running has an outcome to wait for; waiting on an idle
        // session would wait for a turn that nobody is going to start. Leaving on
        // `/quit` mid-turn waits for nothing either: closing the session cancels the
        // turn, so waiting here would hold the process for as long as the reply takes.
        //
        // A session that cannot be asked leaves the turn unreported rather than
        // reading as one that went well: the surface is about to exit on that answer.
        let signalled = self.signals.shutdown_requested();
        let left = self.shared.app().quit;
        // Asked of the session rather than of the screen: the display is a fold of
        // the events drawn so far, so a turn that ended a moment ago still reads as
        // running and a turn whose hooks are still running reads as idle. Either
        // way the exit status would be the wrong one, and `/quit` during a startup
        // hook turn would close it as completed. The answer is kept when it is
        // ready: an idle session that says how its turn ended has said the same
        // thing the stream would have, and it is the last word either way. A wait
        // that fails has nothing to report rather than something bad to report —
        // a session that has run no turn is the ordinary case — so the turn the
        // surface saw folded stands.
        let drawn_busy = self.shared.app().status.busy();
        let busy = failure.is_none()
            && match outcome_on_leaving(&**self.session, drawn_busy).await {
                Some(Ok(outcome)) => {
                    self.shared.app().finished(&outcome);
                    false
                }
                Some(Err(_)) => false,
                None => true,
            };
        if !left && busy {
            let outcome = match self.monitor.watching.take() {
                Some(watching) => watching.await,
                None => self.session.wait_idle().await,
            };
            match outcome {
                Ok(outcome) => {
                    absorb(&mut self.stream, &self.shared, Some(&outcome.turn_id)).await;
                    refresh_reasoning(&self.shared, &**self.session);
                    self.shared.app().finished(&outcome);
                }
                Err(_) => {
                    absorb(&mut self.stream, &self.shared, None).await;
                    refresh_reasoning(&self.shared, &**self.session);
                    self.shared.app().unreported();
                }
            }
        }
        // The prompt a locked send left owed is stored now if it can be: this is
        // the last moment the session exists to recall it.
        self.shared.app().history.flush();
        // A surface that failed has no turn it can report as well run, whatever the
        // fold thought of the last one before it went.
        let reason = match failure {
            Some(_) => TurnReason::Error,
            None if signalled => TurnReason::Interrupted,
            None => last_turn(left, busy, self.shared.app().last),
        };
        let id = self.session.id();
        let sessions = Arc::clone(&self.caps.sessions);
        let ended = std::future::ready(end_reason(reason));
        let calls = &mut self.monitor.calls;
        calls.close(Arc::clone(self.session), sessions, ended);
        // Nothing else closes a session that was put away, so those are waited for too. What
        // else was asked of one has nobody left to hear what it comes to.
        let mut closed = None;
        let mut unclosed_before = Vec::new();
        while calls.closing().is_some() {
            if let Some(Landed {
                session,
                came: Came::Closed(Err(error)),
            }) = calls.next().await
            {
                match Arc::ptr_eq(&session, self.session) {
                    true => closed = Some(error),
                    false => unclosed_before.push(error),
                }
            }
        }
        // Closing can write the record the run was waiting on: a send followed
        // straight by `/quit` reaches the close before the surface has folded
        // `session.created`, and a run that kept a session has to say where it is.
        for item in drain(&mut self.stream) {
            self.shared.app().apply(item);
        }
        let committed = self.shared.app().committed();
        let palette = self.shared.app().palette.clone();
        if let Some(error) = &failure {
            eprintln!("{}", notice::error(&palette, error));
        }
        for error in &unclosed_before {
            say_unclosed(&palette, unclosed(error));
        }
        Ok(finish(&id, committed, reason, closed.as_ref(), &palette))
    }
}

/// How the session's last turn ended as the surface leaves it, or `None` while it
/// still has one going.
///
/// A turn's finish is on the stream before the session counts itself idle, and the
/// surface runs on another thread than the session, so it can fold the finish and
/// leave inside that gap, reporting a completed turn as interrupted. With nothing
/// in flight on screen the session is given [`QUIET`] to agree. With a turn in
/// flight it is asked once: the person is leaving mid-turn.
async fn outcome_on_leaving(
    session: &dyn SessionHandle,
    drawn_busy: bool,
) -> Option<Result<TurnOutcome>> {
    if drawn_busy {
        return session.wait_idle().now_or_never();
    }
    tokio::time::timeout(QUIET, session.wait_idle()).await.ok()
}

/// Print that a session did not close properly, on a terminal that has been given back.
fn say_unclosed(palette: &Palette, problem: impl std::fmt::Display) {
    eprintln!("{}", notice::error(palette, problem));
    eprintln!(
        "{}",
        notice::hint(
            palette,
            "check that the session directory is writable, then run it again"
        )
    );
}

/// What a surface that has stopped drawing reports, and what the build exits with.
///
/// A close that failed left the log without the `session.ended` a resume reads, so
/// this run's record is short. That is a failure of this run, not of the process
/// starting, so it is said and counted rather than raised: an error out of here
/// reads as a surface that never appeared, and drops the resume line that is the
/// only pointer to what the session did keep.
pub(crate) fn finish(
    id: &SessionId,
    committed: bool,
    reason: TurnReason,
    closed: Option<&Error>,
    palette: &Palette,
) -> u8 {
    if let Some(error) = closed {
        say_unclosed(
            palette,
            format_args!("the session could not be closed: {error}"),
        );
    }
    // A session that committed nothing is one the store discards as it closes, so
    // the command that would bring it back names a directory that is already gone:
    // a parting line that cannot be followed is worse than none.
    if committed {
        eprintln!("{}", notice::resume(palette, id));
    }
    match closed {
        Some(_) => exit_code(reason).max(1),
        None => exit_code(reason),
    }
}

/// The probe that says a turn is over when the transcript does not.
///
/// A turn's finish event is the transcript's only evidence that it ended, so a log
/// write that fails — which latches — leaves a surface waiting on a prompt that
/// will never move. The session's own idle state is the second source, and it is
/// polled here rather than awaited so the fold keeps draining while the turn runs.
#[derive(Default)]
struct Monitor {
    watching: Option<Pin<Box<dyn Future<Output = Result<TurnOutcome>> + Send>>>,
    /// The turn that has ended and may not have said everything yet.
    settling: Option<Settling>,
    /// How long the session is still given to say how the line that was let go ended.
    hearing: Option<Patience>,
    /// What was asked of the session, and of the ones shown before it.
    calls: Calls,
    /// Whose turn it is to ask about the permission mode ([`Attended::next_mode`]).
    modes: Arc<tokio::sync::Mutex<()>>,
}

impl Monitor {
    /// Forget the session that was watched, which another has taken the place of. What it
    /// was asked goes on: an answer it is still owed has to reach it.
    fn put_away(&mut self) {
        self.watching = None;
        self.settling = None;
        self.hearing = None;
        self.modes = Arc::default();
    }

    /// The session said something, so it may have more to say.
    fn heard(&mut self) {
        let settling = self
            .settling
            .as_mut()
            .map(|settling| &mut settling.patience);
        for patience in settling.into_iter().chain(&mut self.hearing) {
            patience.heard();
        }
    }

    /// Start watching `session` for the turn that is running now.
    ///
    /// The probe holds its own handle rather than borrowing the one the loop
    /// switches from session to session, so what is being watched cannot be read
    /// as a borrow of what the loop is about to replace.
    fn watch(&mut self, session: Arc<dyn SessionHandle>) {
        self.watching = Some(Box::pin(async move { session.wait_idle().await }));
    }

    /// Hand `turn`, shown as `line`, to `session` without waiting for it to start.
    ///
    /// The session answers a send once the turn's start is in its log, and what a
    /// turn needs first can take minutes: a keychain-backed key waits for the person
    /// to unlock the keychain. The loop draws that wait and reads the key that stops
    /// it, so it is the loop that hears the answer.
    ///
    /// The send is polled once here, which puts it in the session's mailbox and
    /// counts the session as busy before anything after it asks either. A refusal
    /// already in hand is returned.
    fn send(&mut self, session: &Arc<dyn SessionHandle>, turn: String, line: &str) -> Result<()> {
        let line = line.to_owned();
        let sent = self.calls.make(session, Kind::Ask, |session| async move {
            let sent = session.send(servo_agent_sdk::Input::new(turn)).await;
            let taken = sent.map(drop);
            Came::Sent { line, taken }
        });
        match sent {
            Some(Landed {
                came: Came::Sent { taken, .. },
                ..
            }) => taken,
            _ => Ok(()),
        }
    }

    /// Hand `turn`, shown as `line`, to the turn that is running in `session`, and go on.
    fn steer(
        &mut self,
        shared: &Shared,
        session: &Arc<dyn SessionHandle>,
        turn: String,
        line: &str,
    ) {
        let line = line.to_owned();
        let steered_at_once = self.calls.make(session, Kind::Ask, |session| async move {
            let taken = session.steer(servo_agent_sdk::Input::new(turn)).await;
            Came::Steered { line, taken }
        });
        if let Some(Landed {
            came: Came::Steered { line, taken },
            ..
        }) = steered_at_once
        {
            steered(shared, session, self, line, taken);
        }
    }

    /// The turn's outcome if it is in hand, and the probe let go of either way: a
    /// turn that has ended has nothing left to watch.
    fn settled(&mut self) -> Option<Result<TurnOutcome>> {
        let outcome = self.watching.as_mut()?.as_mut().now_or_never();
        if outcome.is_some() {
            self.watching = None;
        }
        outcome
    }
}

/// A turn that has ended, while its last events are still on their way.
///
/// The outcome waits for them: a turn that finishes before they are folded leaves a
/// `TurnStarted` behind the outcome, and taking the outcome in first would have that event
/// make the surface busy again for a turn that is over.
///
/// It is settled by the event that closes the turn, which is written after everything the
/// turn did: folding only what a stream happens to answer with would leave a
/// `ToolFinished` behind, and the outcome settles that command as stopped though it
/// succeeded. A turn whose closing event never arrives, since a latched log write drops
/// the rest of its events, settles when its [`Patience`] is over.
struct Settling {
    /// How it ended, or none when the session could not say.
    outcome: Option<TurnOutcome>,
    patience: Patience,
}

impl Settling {
    /// Show how the turn ended. A line sent since goes only when it went well.
    fn show(self, app: &mut App) {
        match &self.outcome {
            Some(outcome) => app.finished(outcome),
            None => app.unreported(),
        }
    }
}

/// How long a session at rest is still listened to.
///
/// One read is not enough to say that it said everything it will: a stream answers that
/// nothing is ready while its queue is not empty. It is quiet once it has said nothing for
/// [`QUIET`], and [`SETTLE`] is as long as it is given however much it goes on saying.
struct Patience {
    quiet: Instant,
    until: Instant,
}

impl Patience {
    fn new() -> Self {
        let now = Instant::now();
        Self {
            quiet: now + QUIET,
            until: now + SETTLE,
        }
    }

    fn heard(&mut self) {
        self.quiet = Instant::now() + QUIET;
    }

    fn over(&self) -> bool {
        Instant::now() >= self.quiet.min(self.until)
    }
}

/// The reply a floated box is waiting on, owned by the loop.
///
/// A command floats the box and returns; the reply it handed over is parked on the
/// surface, and the loop takes it from there so that it is polled beside the
/// session's stream, the keys and the tick rather than inside the command's own
/// wait. Whoever holds it decides whether the work behind it is still wanted:
/// dropping it is how a box that was closed cancels what it was waiting for.
#[derive(Default)]
struct Reply {
    waiting: Option<futures::future::BoxFuture<'static, Result<String>>>,
}

impl Reply {
    /// Take what a command parked, and let go of what no box is waiting for.
    ///
    /// Asked of the app rather than told by whatever closed the box: a key, a
    /// session switch and a second box each end one in a different place, and a
    /// reply kept for a box that is gone would go on spending what it was asked to.
    /// A reply that replaces another drops it as it is put in its place.
    fn follow(&mut self, shared: &Shared) {
        if let Some(parked) = shared.take_aside() {
            self.waiting = Some(parked);
        }
        if !shared.app().aside_open() {
            self.waiting = None;
        }
    }

    /// Whether a reply is out.
    fn is_waiting(&self) -> bool {
        self.waiting.is_some()
    }

    /// What the reply came to, once it has. With none out this never resolves, so
    /// an arm that polls it asks nothing of the loop until there is something to
    /// wait for.
    async fn landed(&mut self) -> Result<String> {
        let Some(waiting) = self.waiting.as_mut() else {
            return std::future::pending().await;
        };
        // Held in `self` while it is polled, so a `select` that drops this call for
        // another arm leaves the reply where it was rather than losing it.
        let landed = waiting.await;
        self.waiting = None;
        landed
    }
}

/// Hand the draft to the editor, and take back what it saved.
pub(crate) async fn edit_line(shared: &Shared) {
    let draft = shared.app().input.draft().text;
    match shared.edit(&draft).await {
        Ok(Edited::Saved(text)) => shared.app().edited(text),
        // The draft is as it was, and the person is told
        // why, because the editor closing would otherwise
        // look like the keypress did nothing.
        Ok(Edited::Failed(why)) => shared.app().warning(
            format!("{why}, so the line is as it was"),
            "check $VISUAL/$EDITOR exits 0 and can save the draft, then try again",
        ),
        Err((problem, hint)) => shared.app().report(problem, hint),
    }
}

/// What a keypress asks for, with the app let go of before anything is awaited.
///
/// The lock is taken and released inside this call: a guard that outlived it would
/// be held across the `await` a send or an interrupt does, and the surface would
/// deadlock itself on the next draw.
pub(crate) fn pressed(shared: &Shared, key: KeyEvent) -> Action {
    shared.app().key(key)
}

/// What to do about a steer the session did not take.
const STEER_AGAIN: &str =
    "retry the steer once the turn is running, or send the message after it finishes";

/// Take in where a line steered into the running turn went.
///
/// It is booked after the answer, which says which dock the line waits in: a turn that had
/// already decided its last reply cannot take it.
fn steered(
    shared: &Shared,
    session: &Arc<dyn SessionHandle>,
    monitor: &mut Monitor,
    line: String,
    taken: Result<Delivery>,
) {
    match taken {
        Ok(delivery) => {
            let mut app = shared.app();
            app.answered_for(&line);
            app.delivered(line, &delivery);
            drop(app);
            monitor.watch(Arc::clone(session));
        }
        Err(error) => {
            let hint = crate::error_hint::hint(&error, STEER_AGAIN);
            shared.app().refused(line, error.to_string(), hint);
        }
    }
}

/// Report a session or provider failure with the hint for its cause.
fn failed(shared: &Shared, error: &Error, fallback: &str) {
    let hint = crate::error_hint::hint(error, fallback);
    let mut app = shared.app();
    app.failed(error.to_string(), hint);
    app.ended(Work::Turn, Ending::Failed);
}

/// What asking the manager where a session belongs settled on, the one time a
/// session's first send does it: a typed prompt (`deliver`) or a turn a
/// command submitted on the model's behalf (such as a skill loaded as the
/// very first thing typed). Both must run this before sending anything, or
/// whichever one skips it leaves `app.placed` false for the other to find:
/// the next typed prompt would then ask the manager again and could move the
/// session out from under a turn this one already sent.
enum Settled {
    /// Already placed before this call; nothing to do.
    AlreadyPlaced,
    /// Placed now, staying in the session shown.
    Kept,
    /// Placed now, moved to a replacement session, whose stream the loop must
    /// read from here on.
    Moved(EventStream),
    /// Could not be settled; nothing was sent, and the next send asks again.
    Held { problem: String, hint: String },
}

/// Ask the manager where the session belongs, the one time a session's first
/// send must: switches `*session` in place on a move, and marks the app
/// placed either way except when it could not be settled, so a held send is
/// retried rather than silently abandoned.
async fn settle_placement(
    shared: &Shared,
    session: &mut Arc<dyn SessionHandle>,
    caps: &Capabilities,
    monitor: &mut Monitor,
) -> Result<Settled> {
    if shared.app().placed {
        return Ok(Settled::AlreadyPlaced);
    }
    let Some(control) = caps.control.as_deref() else {
        shared.app().placed = true;
        return Ok(Settled::Kept);
    };
    let placing = control.before_first_send(session);
    let settled = match attending(shared, "Preparing the session", placing).await {
        Err(error) => {
            let hint = crate::error_hint::hint(
                &error,
                "nothing was sent; press Enter to try placing the session again",
            );
            return Ok(Settled::Held {
                problem: error.to_string(),
                hint,
            });
        }
        Ok(Placed::Kept { note }) => {
            if let Some(note) = note {
                shared.app().feedback(note);
            }
            Settled::Kept
        }
        Ok(Placed::Moved { opened, note }) => {
            // Said, as `/new` says what the manager had to say about opening a
            // session.
            let mut said = vec![Block::Note {
                kind: NoteKind::Feedback,
                text: note,
            }];
            said.extend(opened.warnings.into_iter().map(|warning| Block::Warning {
                message: warning.message,
                hint: warning.hint,
            }));
            Settled::Moved(switch(shared, session, opened.session, said, caps, monitor).await?)
        }
        Ok(_) => Settled::Kept,
    };
    shared.app().placed = true;
    Ok(settled)
}

/// Send a typed prompt to the session being shown, asking the manager first
/// where the session belongs when it is the first prompt that session is sent.
/// Returns the stream when placement moved the session.
async fn deliver(
    shared: &Shared,
    session: &mut Arc<dyn SessionHandle>,
    caps: &Capabilities,
    monitor: &mut Monitor,
    line: String,
) -> Result<Option<EventStream>> {
    let moved = match settle_placement(shared, session, caps, monitor).await? {
        Settled::Held { problem, hint } => {
            shared.app().unsent(line, problem, hint);
            return Ok(None);
        }
        Settled::Moved(stream) => Some(stream),
        Settled::Kept | Settled::AlreadyPlaced => None,
    };
    // Recorded on the app the prompt is shown in, which a move has just replaced.
    shared.app().sent(line.clone());
    let wire = shared.app().wire(&line);
    match monitor.send(session, wire, &line) {
        Ok(()) => monitor.watch(Arc::clone(session)),
        Err(error) => failed(
            shared,
            &error,
            "check the session is still running, then send the prompt again",
        ),
    }
    Ok(moved)
}

/// Load each skill named mid-prompt and give back the turns its command sent.
///
/// One that cannot be loaded sends nothing: what an earlier skill loaded is
/// dropped with it, rather than sending half a prompt under a line that failed.
async fn inline_skills_loaded(
    shared: &Shared,
    session: &Arc<dyn SessionHandle>,
    skills: &[String],
) -> Option<Vec<String>> {
    let mut turns = Vec::new();
    for name in skills {
        let Some(command) = shared.find(name) else {
            shared.app().failed(
                format!("there is no /{name}"),
                "/help lists what this build has",
            );
            let _ = shared.draw();
            return None;
        };
        if let Some(said) = caught(name, command.run("", shared, Arc::clone(session))).await {
            shared.app().failed(said.problem, said.hint);
            shared.take_submitted();
            let _ = shared.draw();
            return None;
        }
        let submitted = shared.take_submitted();
        if submitted.is_empty() {
            shared.app().failed(
                format!("/{name} loaded but sent nothing to answer"),
                "check the skill sends a turn when loaded, or type the prompt yourself",
            );
            let _ = shared.draw();
            return None;
        }
        turns.extend(submitted);
    }
    if turns.is_empty() {
        shared.app().failed(
            "the skills loaded sent nothing to answer",
            "check the skills send a turn when loaded, or type the prompt yourself",
        );
        let _ = shared.draw();
        return None;
    }
    Some(turns)
}

/// Place the session and send the turns a command submitted, the way a typed
/// line is placed and sent. Returns the stream when placement moved the session.
async fn send_command_turns(
    shared: &Shared,
    session: &mut Arc<dyn SessionHandle>,
    caps: &Capabilities,
    monitor: &mut Monitor,
    submitted: Vec<String>,
    line: &str,
) -> Result<Option<EventStream>> {
    if submitted.is_empty() {
        return Ok(None);
    }
    shared.app().waiting.sends_a_turn();
    let moved = match settle_placement(shared, session, caps, monitor).await {
        Ok(Settled::Moved(next)) => Some(next),
        Ok(Settled::Held { problem, hint }) => {
            shared.app().unsent(line.to_owned(), problem, hint);
            return Ok(None);
        }
        Ok(Settled::Kept | Settled::AlreadyPlaced) => None,
        Err(error) => {
            shared.app().discard_mention_notes(line);
            return Err(error);
        }
    };
    for turn in submitted {
        shared.app().sent_by_command(line.to_owned());
        if let Err(error) = monitor.send(session, turn, line) {
            shared.app().discard_mention_notes(line);
            failed(
                shared,
                &error,
                "check the session is still running, then send the turn again",
            );
            break;
        }
        monitor.watch(Arc::clone(session));
    }
    Ok(moved)
}

/// The turn an inline skill loaded, with what the typed line showed for it.
struct InlineSkillTurn<'a> {
    turn: String,
    line: &'a str,
    files: Vec<crate::mention::Mentioned>,
    steer: bool,
}

/// Send the turn an inline skill loaded in place of the typed line, settling
/// placement and keeping the line, its files, and what was said about its
/// mentions with the app that ends up showing it.
async fn send_inline_skill_turn(
    shared: &Shared,
    session: &mut Arc<dyn SessionHandle>,
    caps: &Capabilities,
    monitor: &mut Monitor,
    inline: InlineSkillTurn<'_>,
) -> Result<Option<EventStream>> {
    let InlineSkillTurn {
        turn,
        line,
        files,
        steer,
    } = inline;
    let notes = shared.app().take_mention_notes(line);
    let moved = match settle_placement(shared, session, caps, monitor).await {
        Ok(Settled::Moved(next)) => {
            // A move shows a fresh app, which never saw the line: show it and
            // what it named there, as the app it came from did.
            shared.app().slashed_with(line, files);
            shared.app().restore_mention_notes(line, notes);
            Some(next)
        }
        Ok(Settled::Kept | Settled::AlreadyPlaced) => {
            shared.app().restore_mention_notes(line, notes);
            None
        }
        Ok(Settled::Held { problem, hint }) => {
            shared.app().unsent(line.to_owned(), problem, hint);
            return Ok(None);
        }
        Err(error) => {
            shared.app().discard_mention_notes(line);
            return Err(error);
        }
    };
    if steer {
        shared.app().handing();
        monitor.steer(shared, session, turn, line);
        return Ok(moved);
    }
    shared.app().clear_startup_warnings();
    shared.app().sent_by_command(line.to_owned());
    match monitor.send(session, turn, line) {
        Ok(()) => monitor.watch(Arc::clone(session)),
        Err(error) => {
            shared.app().discard_mention_notes(line);
            failed(
                shared,
                &error,
                "check the session is still running, then send the turn again",
            );
        }
    }
    Ok(moved)
}

/// Run the command a `/name` line names, and give back the session it asked to be
/// shown instead, with what it said on the way.
async fn slash(
    shared: &Shared,
    session: &Arc<dyn SessionHandle>,
    line: &str,
) -> Option<(Arc<dyn SessionHandle>, Vec<Block>)> {
    let (name, args) = route(line);
    // The agents of a session are its own, with or without the plugin that starts
    // them, so the screen that shows them does not wait on its command. It is up when
    // this returns, and the loop keeps it.
    if name == commands::AGENTS && args.is_empty() {
        let mut app = shared.app();
        app.agents = Some(crate::agents::Screen::new(&app));
        app.ended(Work::Command, Ending::Done);
        return None;
    }
    let Some(command) = shared.find(&name) else {
        {
            let mut app = shared.app();
            app.failed(
                format!("there is no /{name}"),
                "/help lists what this build has",
            );
            app.give_back_after(Work::Command, Ending::Failed);
        }
        let _ = shared.draw();
        return None;
    };
    let docs = shared.slash_docs();
    if let Some(path) = commands::help_path(&docs, &name, args) {
        shared.print(&commands::help_page(&docs, &path));
        shared.app().ended(Work::Command, Ending::Done);
        return None;
    }
    // The keybinds screen is the surface's own, so the surface runs it: a command
    // reaches the terminal only through `FrontendServices`, which has no screen to
    // open, and adding one would put this surface's view in the plugin contract.
    if name == commands::KEYBINDS {
        match shared.keybinds(args).await {
            Ok(()) => shared.app().ended(Work::Command, Ending::Done),
            Err(error) => {
                failed(
                    shared,
                    &error,
                    "check the keybindings file it names, fix the reported entry, then run /reload",
                );
                shared.app().give_back_after(Work::Command, Ending::Failed);
            }
        }
        let _ = shared.draw();
        return None;
    }
    let before = shared.app().blocks.len();
    shared.take_warned();
    let (failure, saw) = seen::watch(caught(
        &name,
        command.run(args, shared, Arc::clone(session)),
    ))
    .await;
    shared.app().compaction_abandoned();
    // A command that can be cancelled does work of its own, as a compaction does, and
    // says as a warning that the work failed.
    let warned = shared.take_warned() && command.cancellable();
    let failed = failure.is_some() || warned;
    if let Some(said) = failure {
        shared.app().failed(said.problem, said.hint);
        // A command that failed has sent nothing, whatever it asked for first.
        shared.take_submitted();
    }
    if failed {
        shared.app().give_back_after(Work::Command, Ending::Failed);
    } else if !saw.waits_for_an_answer() {
        let ending = match saw.did_its_work() {
            true => Ending::Done,
            false => Ending::Unsaid,
        };
        shared.app().ended(Work::Command, ending);
    }
    // A command can be the thing that changed the model, and the session is asked
    // rather than the log: a switch made before the first turn commits no
    // `model.changed`, and the row and `/model` must not disagree with the model
    // the next turn will ask. A handle that cannot say leaves what is shown alone.
    let model = asked(&**session, None);
    if !model.is_empty() {
        shared.app().model = model;
    }
    refresh_reasoning(shared, &**session);
    refresh_branch(shared, &**session);
    let switched = shared.take_switch();
    // The app is about to be replaced, so what the command said in it goes with
    // it unless it is taken off here and put up again in the new one.
    let said = switched.map(|next| (next, shared.take_since(before)));
    let _ = shared.draw();
    said
}

/// Put a `/name` line where a typed line goes, unless its command keeps it off the
/// screen. Either way it is there to recall.
fn echo(shared: &Shared, line: &str) {
    let (name, args) = route(line);
    // A line that names no command is shown, so the refusal under it has
    // something to refer to, and so is one that asks for a help page.
    let shown = shared.find(&name).is_none_or(|command| command.echoed())
        || commands::help_path(&shared.slash_docs(), &name, args).is_some();
    let mut app = shared.app();
    if shown {
        app.slashed(line);
    } else {
        app.recall(line);
    }
}

/// Whether the command a `/name` line names says a person may cancel it.
fn slash_is_cancellable(shared: &Shared, line: &str) -> bool {
    let (name, _) = route(line);
    shared
        .find(&name)
        .is_some_and(|command| command.cancellable())
}

/// Whether an input asks to cancel a command that is running: Esc or Ctrl-C pressed,
/// and nothing else. A key going back up, a paste, and a resize are not asks.
fn cancels(input: &Input) -> bool {
    let Input::Key(key) = input else {
        return false;
    };
    if key.kind == KeyEventKind::Release {
        return false;
    }
    match key.code {
        KeyCode::Esc => key.modifiers.is_empty(),
        KeyCode::Char('c') => key.modifiers == KeyModifiers::CONTROL,
        _ => false,
    }
}

/// `running` until it finishes or `cancel` does, whichever is first: the loser is
/// dropped where it stands, so a command that is cancelled stops at its `await` and
/// lets go of whatever it held.
async fn race<T>(running: impl Future<Output = T>, cancel: impl Future<Output = ()>) -> Option<T> {
    tokio::select! {
        biased;
        out = running => Some(out),
        () = cancel => None,
    }
}

/// Await `work` while the surface keeps its clock and redraws, saying `label`
/// once the wait is long enough to notice. Keys are left alone: a command that
/// asks reads them through the surface itself.
///
/// The session's [`Status`](crate::app::Status) is not touched, because it
/// decides what a key does, and nothing here is a turn.
async fn attending<T>(shared: &Shared, label: &str, work: impl Future<Output = T>) -> T {
    let ticking = async {
        let began = Instant::now();
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            {
                let mut app = shared.app();
                if began.elapsed() >= NOTICE && !shared.asking() {
                    app.activity = Some(label.to_owned());
                }
                app.spin();
            }
            let _ = shared.draw();
        }
    };
    let done = race(work, ticking).await.expect("the tick loop never ends");
    if shared.app().activity.take().is_some() {
        let _ = shared.draw();
    }
    done
}

/// [`slash`] for a command that cannot be cancelled. The screen redraws while the
/// command runs, so a command blocked on the keychain shows that wait and keeps
/// its mark turning.
async fn slash_while_running(
    shared: &Shared,
    session: &Arc<dyn SessionHandle>,
    line: &str,
) -> Option<(Arc<dyn SessionHandle>, Vec<Block>)> {
    let (name, _) = route(line);
    attending(
        shared,
        &format!("Running /{name}"),
        slash(shared, session, line),
    )
    .await
}

/// [`slash`] for a command that says it can be cancelled.
///
/// The command is not the only thing the surface waits on any more: the loop that
/// would read keys is not running while it is awaited, so this one does, and redraws
/// on the tick so the screen does not freeze. Esc or Ctrl-C (or a termination
/// signal the process was sent) drops the command and says nothing changed. Every other key typed
/// meanwhile is ignored, not queued and not applied: the prompt is not being edited,
/// and replaying keys afterwards would act on a line the person typed blind. A cancellable
/// command does not read keys of its own, so nothing competes for them.
async fn slash_cancellable(
    shared: &Shared,
    session: &Arc<dyn SessionHandle>,
    line: &str,
    signals: &Signals,
) -> Option<(Arc<dyn SessionHandle>, Vec<Block>)> {
    let (name, _) = route(line);
    shared.app().cancellable = true;
    let _ = shared.draw();
    let before = shared.app().blocks.len();
    let waiting = async {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut resized = false;
        loop {
            tokio::select! {
                // A signal already raised is answered without opening the
                // keyboard, which there may be none of.
                biased;
                _ = signals.shutdown() => return,
                event = shared.next_key() => match event {
                    Some(input) if cancels(&input) && !shared.opening() => return,
                    Some(Input::Resize(_, _)) => resized = true,
                    Some(_) => {}
                    // The terminal is gone: nothing will ever answer, so stop waiting.
                    None => return,
                },
                _ = tick.tick() => {
                    if shared.app().spin()
                        || resized
                        || shared.plugin_adornments()
                        || shared.plugin_status_changed()
                    {
                        resized = false;
                        let _ = shared.draw();
                    }
                }
            }
        }
    };
    let ran = race(slash(shared, session, line), waiting).await;
    shared.app().cancellable = false;
    if let Some(ran) = ran {
        let _ = shared.draw();
        return ran;
    }
    cancelled(shared, &name, before, signals.shutdown_requested()).await
}

/// Say a command was cancelled, and settle what it had already opened.
///
/// A session it opened is shown: it is stored, and may hold a new worktree that
/// closing it would leave behind with nothing pointing at it. A surface that is
/// leaving shows nothing, so it closes the session instead.
async fn cancelled(
    shared: &Shared,
    name: &str,
    before: usize,
    leaving: bool,
) -> Option<(Arc<dyn SessionHandle>, Vec<Block>)> {
    let opened = shared.take_switch();
    {
        let mut app = shared.app();
        if !app.compaction_cancelled(Compactor::Command) {
            let outcome = match (&opened, leaving) {
                (Some(_), false) => "the session it had opened is shown",
                // It said what it did and was waiting on something after that.
                _ if app.blocks.len() > before => "what it had already said stands",
                _ => "nothing was changed",
            };
            app.feedback(format!("/{name} was cancelled; {outcome}"));
        }
        app.give_back_after(Work::Command, Ending::Cancelled);
    }
    let moved = match opened {
        Some(unshown) if leaving => {
            shared.discard(unshown).await;
            None
        }
        Some(next) => Some((next, shared.take_since(before))),
        None => None,
    };
    let _ = shared.draw();
    moved
}

/// A command a plugin supplied, run with a panic caught rather than unwound.
///
/// A panic would unwind through the surface's own loop, which is where the session
/// is closed and its end hooks awaited: it is caught here and answered with what it
/// said, so the transcript carries the failure and the surface carries on. The
/// frame after it takes the terminal back from the hook that gave it away.
async fn caught(
    name: &str,
    ran: impl std::future::Future<Output = servo_agent_sdk::Result<()>>,
) -> Option<Refused> {
    match std::panic::AssertUnwindSafe(ran).catch_unwind().await {
        Ok(Ok(())) => None,
        Ok(Err(error)) => Some(Refused {
            problem: error.to_string(),
            hint: crate::error_hint::hint(&error, "reload the plugin or try the command again"),
        }),
        Err(payload) => Some(Refused {
            problem: format!("/{name} panicked: {}", panicked(&*payload)),
            hint: crate::error_hint::panic_hint(name),
        }),
    }
}

/// A command that failed, with the specific next step for its cause.
#[derive(Debug, PartialEq, Eq)]
struct Refused {
    problem: String,
    hint: String,
}

/// What a panic payload said, for the line the surface shows in place of
/// unwinding with the plugin that panicked.
pub(crate) fn panicked(payload: &(dyn std::any::Any + Send)) -> &str {
    payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("it gave no reason")
}

/// Read how many background jobs and agents the session has at work and show it.
/// Says whether a count shown changed.
fn refresh_background(shared: &Shared, session: &dyn SessionHandle) -> bool {
    let (jobs, agents) = beside(session);
    let mut app = shared.app();
    app.set_background_jobs(jobs) | app.set_live_agents(agents)
}

/// How many jobs run beside the session and how many agents work below it, the ones
/// waiting for a slot included.
pub(crate) fn beside(session: &dyn SessionHandle) -> (usize, usize) {
    let jobs = session
        .background()
        .map_or(0, |background| background.active_ids().len());
    let load = session.agent_load();
    (jobs, load.running + load.queued)
}

/// Put `next` up in place of the session the surface was showing, and give back
/// the stream that continues where its log already got to.
async fn switch(
    shared: &Shared,
    session: &mut Arc<dyn SessionHandle>,
    next: Arc<dyn SessionHandle>,
    said: Vec<Block>,
    caps: &Capabilities,
    monitor: &mut Monitor,
) -> Result<EventStream> {
    let model = asked(&*next, None);
    let mut stream = next.subscribe(Some(0)).await?;
    let mut app = App::new(model, History::at(None));
    // The theme is the person's and the process's, not the workspace's: a `/theme`
    // typed in this session is still in force in the one that replaces it.
    app.palette = shared.app().palette.clone();
    app.replay(drain(&mut stream), &[]);
    // A session that has run no turn has no log to say where it works, and one
    // made in a new worktree does not work where the surface was started.
    let cwd = app
        .canonical
        .session()
        .map(|info| info.cwd.clone())
        .or_else(|| next.cwd().map(|dir| dir.display().to_string()));
    match &cwd {
        Some(cwd) => app.opened(cwd),
        None => app.rooted(),
    }
    app.protected = protected(&*next);
    apply_presentation(&mut app, caps.surfaces.as_deref(), cwd.as_deref());
    app.effort = next.reasoning().effort;
    if let Ok(report) = next.permissions().await {
        app.permitted(&report);
    }
    let (jobs, agents) = beside(&*next);
    app.set_background_jobs(jobs);
    app.set_live_agents(agents);
    app.blocks.extend(said);
    // Installed before the app goes up, which takes its completion list from
    // whatever is installed.
    if let Some(surfaces) = caps.surfaces.as_deref() {
        install_surfaces(shared, surfaces, &next);
    }
    let old = std::mem::replace(session, next);
    let logged = shared
        .app()
        .canonical
        .turns()
        .last()
        .and_then(|turn| turn.reason);
    {
        // Read again rather than loaded new, for the app that takes it over: a prompt
        // typed into this session and not yet written to the file is recall the person
        // keeps, and a fresh `History::load()` would drop it.
        let mut shown = shared.app();
        let history = std::mem::replace(&mut shown.history, History::at(None));
        shown.history = history.carried();
    }
    shared.replace(app);
    monitor.put_away();
    // Closed once the replacement is up, so nothing running is lost to a switch that served
    // nothing, and the way it ended: a `/new` typed after a turn failed is not that session
    // completing, and its `session.end` hooks are told what happened. A switch that served
    // something is not undone by failing to close what it left.
    let left = Arc::clone(&old);
    let ended = async move { ended_as(&*left, logged).await };
    monitor.calls.close(old, Arc::clone(&caps.sessions), ended);
    Ok(stream)
}

/// What is said of a session put away that did not close properly.
fn unclosed(error: &Error) -> String {
    format!("the previous session could not be closed: {error}")
}

/// What the session's sandbox keeps from commands, which the surface keeps from
/// a mention as well.
pub(crate) fn protected(session: &dyn SessionHandle) -> Vec<std::path::PathBuf> {
    session
        .sandbox()
        .map(|posture| posture.protected_paths)
        .unwrap_or_default()
}

/// Put what `session`'s plugins contribute on the surface, leaving in place
/// whatever the host cannot say.
pub(crate) fn install_surfaces(
    services: &dyn FrontendServices,
    surfaces: &dyn SessionSurfaces,
    session: &Arc<dyn SessionHandle>,
) {
    if let Some(commands) = surfaces.slash_commands(session) {
        services.replace_slash_commands(commands);
    }
    if let Some(adornments) = surfaces.prompt_adornments(session) {
        services.replace_prompt_adornments(adornments);
    }
    if let Some(statuses) = surfaces.statuses(session) {
        services.replace_statuses(statuses);
    }
}

/// Apply the destination workspace's presentation settings to a switched session.
fn apply_presentation(app: &mut App, surfaces: Option<&dyn SessionSurfaces>, cwd: Option<&str>) {
    let presentation = cwd.map_or_else(Default::default, |cwd| {
        surfaces.map_or_else(Default::default, |surfaces| {
            surfaces.presentation(Path::new(cwd))
        })
    });
    app.commands = presentation.commands;
    app.transcript = presentation.transcript;
    app.submit_while_running = presentation.submit_while_running;
}

/// The name and the arguments of a `/name args` line.
fn route(line: &str) -> (String, &str) {
    let rest = line.trim_start().trim_start_matches('/');
    match rest.split_once(char::is_whitespace) {
        Some((name, args)) => (name.to_lowercase(), args.trim()),
        None => (rest.to_lowercase(), ""),
    }
}

/// Fold the events of the turn that just ended, without drawing.
///
/// The turn's own events are still on their way when the outcome arrives: a turn
/// that finishes before they are folded leaves a `TurnStarted` behind the outcome,
/// and applying the outcome first would have that event make the surface busy
/// again for a turn that is over — the probe re-arms and the surface settles once
/// per outcome instead of once per tick.
///
/// The drain ends at the event that closes the turn, which is written after
/// everything the turn did: folding only what a stream happens to answer with
/// would leave a `ToolFinished` behind, and the outcome settles that command as
/// stopped though it succeeded. A turn whose closing event never arrives — a
/// latched log write drops the rest of its events — is bounded by [`SETTLE`], so
/// the surface still leaves.
async fn absorb(stream: &mut EventStream, shared: &Shared, turn: Option<&TurnId>) {
    let deadline = Instant::now() + SETTLE;
    while let Some(item) = next_before(stream, deadline).await {
        let closes = closes_turn(&item, turn);
        shared.app().apply(item);
        if closes {
            break;
        }
    }
}

/// The next event of a turn that is over, or nothing once they stop arriving.
///
/// One read is not enough to say the turn said everything it will: a stream
/// answers that nothing is ready while its queue is not empty, so the wait is per
/// read and the turn is only quiet when a read waited [`QUIET`] and got nothing,
/// or [`SETTLE`] ran out.
async fn next_before(stream: &mut EventStream, deadline: Instant) -> Option<StreamItem> {
    let left = deadline.saturating_duration_since(Instant::now());
    match tokio::time::timeout(left.min(QUIET), stream.next()).await {
        Ok(Some(item)) => Some(item),
        _ => None,
    }
}

/// Whether `item` is the event that closes the turn being drained.
fn closes_turn(item: &StreamItem, turn: Option<&TurnId>) -> bool {
    let StreamItem::Event { event, .. } = item else {
        return false;
    };
    let EventPayload::TurnFinished { turn_id, .. } = &event.payload else {
        return false;
    };
    turn.is_some_and(|turn| *turn == *turn_id)
}

/// What a fresh subscription already has in hand.
pub(crate) fn drain(stream: &mut EventStream) -> Vec<StreamItem> {
    let mut items = Vec::new();
    while let Some(item) = stream.next().now_or_never().flatten() {
        items.push(item);
    }
    items
}

/// The model a session would ask, for the row that shows it.
///
/// The session answers for itself rather than the log: a session that has been
/// opened and has not sent a turn has committed no `session.created`, and the
/// model it is about to run with is exactly what a person opening that session
/// wants to see. A handle that cannot say falls back to the one the command line
/// named, and to nothing when neither knows.
pub(crate) fn asked(session: &dyn SessionHandle, named: Option<&str>) -> String {
    let said = session.model();
    match said.is_empty() {
        true => named.unwrap_or_default().to_owned(),
        false => said,
    }
}

/// Keep the status row's reasoning effort in step with the session.
///
/// The event carries an override and not the default it falls back to, so the
/// session is asked what the next turn will actually ask for.
fn refresh_reasoning(shared: &Shared, session: &dyn SessionHandle) {
    shared.app().effort = session.reasoning().effort;
}

/// Keep the title row's branch in step with the checkout the session works in.
///
/// The session names its directory rather than the title: a session moved into a
/// worktree before its first turn has no log to say so, and the branch the main
/// checkout is on is not the one it works on.
fn refresh_branch(shared: &Shared, session: &dyn SessionHandle) {
    shared.app().read_branch(session.cwd().as_deref());
}

/// Whether folding `item` can change the effective reasoning effort, even when
/// the event itself only carries a cleared override or a new model default.
fn touches_reasoning(item: &StreamItem) -> bool {
    matches!(
        item,
        StreamItem::Event { event, .. }
            if matches!(
                &event.payload,
                EventPayload::ReasoningChanged { .. }
                    | EventPayload::ModelChanged { .. }
                    | EventPayload::SessionCreated { .. }
                    | EventPayload::SessionResumed { .. }
                    | EventPayload::SessionReloaded { .. }
            )
    )
}

/// The turn the surface exits on: the last one it saw, or the one it left running.
///
/// A `/quit` landing mid-turn abandons that turn, and the session is closed as
/// interrupted rather than as completed, so the log does not claim a reply that
/// never finished.
fn last_turn(left: bool, busy: bool, last: Option<TurnReason>) -> TurnReason {
    // A turn left running is interrupted whatever the turn before it ended as:
    // the last outcome belongs to a finished turn, not to this one.
    if left && busy {
        return TurnReason::Interrupted;
    }
    last.unwrap_or(TurnReason::Completed)
}

/// How a session being left ended, for the hooks it still has to run. `logged`
/// is the reason of the last turn its log records, as the surface replayed it.
async fn ended_as(session: &dyn SessionHandle, logged: Option<TurnReason>) -> EndReason {
    if commands::running(session).await {
        // A turn still going is abandoned by the switch, so it is not a completion.
        return EndReason::Interrupted;
    }
    // The turn that last ended is reported by the session that ran it, and that
    // answer is the one to close on: a turn whose finish never reached the log (a
    // write that failed) is still ended here, so closing on the folded log would
    // call it a completion. The log answers only when the session has ended no
    // turn yet, which is a resume that has not run one: its last turn is the one
    // the log already had.
    match session.wait_idle().await {
        Ok(outcome) => end_reason(outcome.reason),
        Err(_) => logged.map_or(EndReason::Completed, end_reason),
    }
}

/// How a turn ended, as the session it ended is closed.
pub(crate) fn end_reason(reason: TurnReason) -> EndReason {
    match reason {
        TurnReason::Completed | TurnReason::Stopped => EndReason::Completed,
        TurnReason::Interrupted => EndReason::Interrupted,
        TurnReason::Error => EndReason::Error,
        _ => EndReason::Error,
    }
}

/// What the build exits with: `servo run`'s answer for the same reason, except for
/// a stopped turn.
///
/// `Stopped` is `0` here and `4` for a budget stop in `servo run`, on purpose: the
/// person watched the stop note go by in the transcript, and an interactive session
/// is not a script that needs the code to tell a limit from a clean finish.
pub(crate) fn exit_code(reason: TurnReason) -> u8 {
    match reason {
        TurnReason::Completed | TurnReason::Stopped => 0,
        TurnReason::Interrupted => 3,
        TurnReason::Error => 1,
        _ => 1,
    }
}

/// Open the session the start describes, resuming when it named one.
pub(crate) async fn open(
    sessions: &dyn Sessions,
    start: &FrontendStart,
    here: &Path,
) -> Result<Opened> {
    match &start.resume {
        Some(target) => {
            // The model goes in the resume rather than after it: it is applied
            // before the stored provider is set up, so a session whose provider
            // was removed still opens on the model that was named.
            let mut opts = ResumeOpts::new(target.clone(), here);
            if let Some(model) = start.model.clone() {
                opts = opts.with_model(model);
            }
            // The manager's own answer goes on unchanged: a resume that found
            // nothing says so, and a session another process holds or a stored
            // provider that will not load is a different problem that calling
            // either of them "no session to resume" would point away from. The
            // phrase itself lives in the manager, which this crate cannot name
            // across the plugin boundary, so nothing here may reword it.
            sessions.resume(opts).await
        }
        None => {
            let mut opts = CreateOpts::none().with_cwd(here);
            if let Some(model) = start.model.clone() {
                opts = opts.with_model(model);
            }
            sessions.create(opts).await
        }
    }
}

/// The directory a session is opened in, which is the one the process runs in.
pub(crate) fn here() -> Result<PathBuf> {
    std::env::current_dir()
        .map_err(|error| Error::Other(format!("the working directory is unreadable: {error}")))
}

mod permission;

#[cfg(test)]
mod slow;
#[cfg(test)]
pub(crate) mod tests;
