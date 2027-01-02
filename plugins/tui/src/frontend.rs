//! The interactive surface: a session, a transcript, and a prompt.
//!
//! The loop is one `select` over what can happen (the session wrote an event, a key was
//! pressed, something asked for came to an end, time passed) and one draw after each. It is
//! the only reader of keys and the only thing that draws. Drawing on a
//! timer rather than on every delta is what keeps a fast reply from spending the
//! turn redrawing: the deltas fold in as they arrive, and the screen catches up at
//! the next tick or at the next keystroke.
//!
//! A line that opens with `/` does not reach the session. It names a slash command
//! the build registered, which runs beside the loop ([`command`]) and talks to the person
//! instead: what it says is a block in the transcript, and none of it is logged.

use std::fmt;
use std::future::Future;
use std::io;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::sync::OnceLock;
use std::time::Duration;

use async_trait::async_trait;
use crossterm::event::{Event as Input, KeyEvent};
use futures::{FutureExt, StreamExt};
use servo_agent_plugin_sdk::palette::Palette;
use servo_agent_plugin_sdk::protocol::RunningWorkflow;
use servo_agent_plugin_sdk::{
    CreateOpts, Delivery, Dictation, EndReason, Error, EventStream, Frontend, FrontendHost,
    FrontendServices, FrontendStart, Machine, OpenOptions, Opened, OwnerNotices, PromptAdornment,
    ProviderAdmin, Result, ResumeOpts, SessionControl, SessionHandle, SessionSurfaces, Sessions,
    SlashCommandEntry, SnippetReader, StatusContribution, StreamItem, TurnOutcome, Warning,
    display_safe,
};
use servo_agent_plugin_sdk::{EventPayload, SessionId, TurnId, TurnReason};
use tokio::time::Instant;

use crate::app::{Action, App};
use crate::calls::{Calls, Came, Kind, Landed};
use crate::commands;
use crate::daylight;
use crate::editor::Edited;
use crate::elsewhere::Elsewhere;
use crate::files::Asking;
use crate::held::{Ahead, Ending, Position, Work};
use crate::history::{self, History};
use crate::keymap_file;
use crate::leaving::{Going, Leaving, Parting, goes_on_unseen};
use crate::notice;
use crate::notify::Known;
use crate::offers::Offers;
use crate::opening::{self, Again, Ended, Ready, Taken};
use crate::pictures;
use crate::queue::Ticket;
use crate::surface::{Editing, Shared, Signals, terminal_error};
use crate::tips::Tips;
use crate::trace;
use attaching::Reading;
use command::{JobId, Running};
use contributed::Contributed;
use dictation::Listening;
use moving_on::MovingOn;
use notifying::Telling;
use placing::Outgoing;
use reaching::Reaching;

/// How often the screen catches up with what arrived. A delta is not a reason to
/// draw: a fast reply sends hundreds of them and the eye sees none of them.
///
/// 33 ms rather than 60 ms so the oldest undrawn delta waits at most about one
/// tick, plus the frame, against the 50 ms p95 target. A spinner has
/// a frame for each tick.
pub(crate) const TICK: Duration = Duration::from_millis(33);

/// How long a command or a switch runs before the surface says it is busy: long
/// enough that one which answers at once does not flash a row.
pub(crate) const NOTICE: Duration = Duration::from_millis(200);

/// How old the branch in the title row gets while nothing runs.
const BRANCH: Duration = Duration::from_secs(1);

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

/// How long a session that a person leaves running has to take what they sent it. One that
/// hangs must not hold them up.
const TAKES: Duration = Duration::from_secs(5);

/// The terminal frontend.
#[derive(Default)]
pub(crate) struct Interactive {
    /// The commands the build registered, set once before the surface runs.
    commands: OnceLock<Vec<Arc<SlashCommandEntry>>>,
    adornments: OnceLock<Vec<Arc<dyn PromptAdornment>>>,
    /// The build's live statuses, set once before the surface runs.
    statuses: OnceLock<Vec<Arc<dyn StatusContribution>>>,
    /// The build's source of spoken text, set once before the surface runs.
    dictations: OnceLock<Vec<Arc<dyn Dictation>>>,
}

impl fmt::Debug for Interactive {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Interactive")
            .field("commands", &self.commands.get().map(Vec::len))
            .field("adornments", &self.adornments.get().map(Vec::len))
            .field("statuses", &self.statuses.get().map(Vec::len))
            .field("dictations", &self.dictations.get().map(Vec::len))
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

    fn install_snippet_readers(&self, readers: Vec<Arc<dyn SnippetReader>>) {
        crate::snippets::install(readers);
    }

    fn install_statuses(&self, statuses: Vec<Arc<dyn StatusContribution>>) {
        let _ = self.statuses.set(statuses);
    }

    fn install_dictations(&self, dictations: Vec<Arc<dyn Dictation>>) {
        let _ = self.dictations.set(dictations);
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
        let mut blank = opening::blank(&start, keymap, History::load());
        blank.tips = Tips::at(history::home().map(|home| home.join("tips")));
        blank.logo = true;
        let shared = Arc::new(Shared::new(
            blank,
            screen,
            terminal,
            keys,
            self.commands.get().cloned().unwrap_or_default(),
            self.adornments.get().cloned().unwrap_or_default(),
            host,
        ));
        shared.is_in(Known::reached());
        if daylight::tells(|name| std::env::var(name).unwrap_or_default()) {
            shared.follow_page();
        }
        pictures::is_in(Known::here(), |name| std::env::var(name).ok());
        shared.set_statuses(self.statuses.get().cloned().unwrap_or_default());
        shared.replace_dictations(self.dictations.get().cloned().unwrap_or_default());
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
    let ended = match start.sessions {
        true => opening::choose(&shared, &signals, &caps, start, warnings).await?,
        false => opening::begin(&shared, &signals, &caps, start, warnings).await?,
    };
    let ready = match ended {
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
            let _ = caps.sessions.leave(kept, EndReason::Error).await;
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
    pub(crate) providers: Option<Arc<dyn ProviderAdmin>>,
}

impl Capabilities {
    fn of(host: &FrontendHost) -> Self {
        Self {
            sessions: host.sessions(),
            control: host.control(),
            surfaces: host.surfaces(),
            providers: host.providers(),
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
    shared.heeds_stops();
    // A task the command line named is the session's first turn, sent the way a
    // typed prompt is, so the surface opens on a turn already running rather than
    // on an empty transcript nobody asked it to wait for.
    let mut monitor = Monitor::default();
    if let Some(task) = task {
        let input = servo_agent_plugin_sdk::Input::new(task);
        let ticket = {
            // Sent without asking where the session belongs, so it is placed: a
            // session that has run a turn must not be moved to a worktree after it.
            let mut app = shared.app();
            app.placed = true;
            app.sent(&input)
        };
        if let Err(error) = monitor.send(&shared, session, ticket, input) {
            shared.give_back().await;
            return Err(error);
        }
    }
    let mut attended = Attended {
        shared,
        session,
        caps,
        signals,
        shown: OnScreen::saying(stream),
        reaching: Reaching::default(),
        said_of_it: None,
        gives_up: false,
        fell: None,
        chosen: None,
        monitor,
        running: None,
        jobs: JobId::default(),
        reply: Reply::default(),
        agents: crate::agents::Watch::default(),
        cost: crate::cost::Watch::default(),
        usage: crate::usage::Watch::default(),
        diff: crate::diff::Watch::default(),
        upkeep: Default::default(),
        choosing: crate::sessions::Watch::default(),
        reading: Reading::default(),
        resolving: None,
        elsewhere: Elsewhere::default(),
        contributed: Contributed::default(),
        branch: BranchRead::default(),
        leaving: None,
        parting: None,
        listening: Listening::default(),
        telling: Telling::default(),
        moving_on: MovingOn::default(),
        dirty: true,
        arrived: false,
        resized: false,
    };
    // A failure from here on is a failure of a surface that is up, not of the
    // start: the session is open and has a log, so this is held until the
    // session is closed and its id printed rather than returned as a session
    // that never began, which would drop the only pointer to what the run kept.
    attended.bring_draft();
    attended.go_to_place();
    let why = match attended.run().await {
        Ok(why) => why,
        Err(error) => Why::Failed(error),
    };
    attended.leave(why).await
}

/// Why the surface is left, which says what becomes of the session and how the process exits.
#[derive(Debug)]
enum Why {
    /// The person ends the session.
    Quits,
    /// The person leaves it to go on.
    Parts(Parting),
    /// The session is opened again in another version of Servo.
    MovesOn,
    /// The process was sent a signal.
    Signalled,
    /// The terminal has no more keys to read.
    Gone,
    /// The session said its last, or cannot be reached any more.
    Over,
    /// The surface itself failed.
    Failed(Error),
}

/// The surface while it is up: what the loop holds between one event and the next.
struct Attended<'a> {
    shared: Arc<Shared>,
    session: &'a mut Arc<dyn SessionHandle>,
    caps: Capabilities,
    signals: Arc<Signals>,
    /// What is kept of the session on screen alone.
    shown: OnScreen,
    /// The try to reach the machine of a session that is cut off.
    reaching: Reaching,
    /// What the screen says of that.
    said_of_it: Option<[String; 2]>,
    /// Whether there is no use in trying again.
    gives_up: bool,
    /// Why the last command failed, for whoever finds that the session went with it.
    fell: Option<command::Fell>,
    /// The mode chosen while a command, or what puts another session up, was at work.
    chosen: Option<permission::Chosen>,
    /// Watching the session go idle is what lets the surface leave a turn whose
    /// finish event it will never see: a log write that fails once is latched,
    /// and the actor stays silent about the turn it could not record. The probe
    /// is polled rather than awaited so the fold keeps draining while a turn runs.
    monitor: Monitor,
    /// The command that is at work, or has ended and not been acted on yet.
    running: Option<Running>,
    /// The job that began last.
    jobs: JobId,
    /// The answer a floated box is waiting on, polled by the loop rather than
    /// inside the command that floated it, which would hold every line sent for as long
    /// as the answer took.
    reply: Reply,
    /// What the open `/agents` screen is waiting on.
    agents: crate::agents::Watch,
    /// What the open `/cost` screen is waiting on.
    cost: crate::cost::Watch,
    /// What the open `/usage` screen is waiting on.
    usage: crate::usage::Watch,
    /// What the open `/diff` screen is waiting on.
    diff: crate::diff::Watch,
    /// What the screen shows of the session that no event says.
    upkeep: crate::upkeep::Upkeep,
    /// What the open `/sessions` screen is waiting on.
    choosing: crate::sessions::Watch,
    /// What is being read for the field.
    reading: Reading,
    /// What the session looks up for the next turn, and since when.
    resolving: Option<(String, Instant)>,
    /// What the sessions that no terminal shows are being asked for.
    elsewhere: Elsewhere,
    contributed: Contributed,
    /// When the branch in the title row was last read, and what may change it since.
    branch: BranchRead,
    /// The person asked to leave, and the session may be about to come to rest.
    leaving: Option<Asked>,
    /// Since when they are leaving a session that goes on.
    parting: Option<Instant>,
    /// The recording that fills the prompt field.
    listening: Listening,
    telling: Telling,
    moving_on: MovingOn,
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

/// What the loop holds of the session on screen and of no other. It is replaced whole when
/// another session takes the place of that one ([`Attended::shows`]), so whatever is asked of
/// a session, or told to it, belongs here.
struct OnScreen {
    stream: EventStream,
    /// Whether the session said the last it will. A command can close it before it shows
    /// the next one, as removing the worktree it works in does.
    over: bool,
    /// Whether it was asked where the session went, once that said the last it will.
    followed: bool,
    /// What the command on the line is being asked about its arguments.
    offers: Offers,
    /// What the session is being asked about the file that is being named.
    files: Asking,
    /// What it is being asked about the issue that is being named.
    numbers: Asking,
    /// What is asked of the session about the others.
    sessions: Asking,
    /// The key that was pressed for a message that waits, until it is done.
    pressed: Option<queue::Pressed>,
    /// Lines that the session did not take, until they are given back.
    refused: Option<refused::Refused>,
    /// The person stopped the session while it had lines from here that it had not taken,
    /// which is why it takes none of them.
    stopped: bool,
    /// Whether the message that is open can be sent now, as `Enter` asked for before.
    enter_again: bool,
    /// What it wants the person to know who is elsewhere.
    notices: OwnerNotices,
    /// Whether the session was told that nobody looks at it here. One that was told nothing
    /// takes it that somebody does.
    told_away: bool,
}

impl OnScreen {
    /// A session that says what `stream` does, and was asked and told nothing yet.
    fn saying(stream: EventStream) -> Self {
        Self {
            stream,
            over: false,
            followed: false,
            offers: Offers::default(),
            files: Asking::default(),
            numbers: Asking::default(),
            sessions: Asking::default(),
            pressed: None,
            refused: None,
            stopped: false,
            enter_again: false,
            notices: OwnerNotices::default(),
            told_away: false,
        }
    }
}

/// When the branch in the title row was read last.
struct BranchRead {
    at: Instant,
    /// Whether a `!` line of the person's was running then or since.
    shell: bool,
}

impl Default for BranchRead {
    fn default() -> Self {
        Self {
            at: Instant::now(),
            shell: false,
        }
    }
}

impl BranchRead {
    /// Whether to read it now, given what runs. One that is due counts as read.
    fn is_due(&mut self, shell: bool, busy: bool) -> bool {
        let ended = std::mem::replace(&mut self.shell, shell) && !shell;
        let due = ended || (!busy && self.at.elapsed() >= BRANCH);
        if due {
            self.at = Instant::now();
        }
        due
    }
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
    async fn run(&mut self) -> Result<Why> {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            // First, so that a line that waited for a command is let go by how it ended.
            self.finish()?;
            if self.shown.over && self.running.is_none() {
                let goes_on = match self.is_cut_off() {
                    true => !self.gives_up && self.reaches(),
                    false => self.follows(),
                };
                if !goes_on {
                    return Ok(Why::Over);
                }
            }
            self.parts_cut_off();
            self.answer_leaving();
            self.follow_files();
            self.follow_numbers();
            self.follow_sessions();
            self.follow_reads();
            if self.dirty {
                self.shared.app().choose_tip();
                self.shared.draw()?;
                self.dirty = false;
                self.resized = false;
                self.load_older();
            }
            let selected = self.shared.app().copies_selection();
            if let Some(copies) = selected {
                self.act(copies).await?;
                continue;
            }
            if let Some(why) = self.quits().or_else(|| self.moves_on()) {
                return Ok(why);
            }
            if self.catch_up().await? {
                continue;
            }
            self.agents.follow(
                &self.shared.app(),
                self.session,
                self.caps.surfaces.as_ref(),
            );
            self.diff.follow(&mut self.shared.app(), self.session);
            self.upkeep.follow(
                &mut self.shared.app(),
                self.session,
                self.caps.surfaces.as_ref(),
            );
            self.cost.follow(&self.shared.app(), self.session);
            let library = self.shared.library();
            self.usage
                .follow(&self.shared.app(), self.session, library.as_ref());
            self.arrived |= self
                .choosing
                .follow(self.shared.app().sessions.as_mut(), library.as_ref());
            self.follow_offers();
            self.follow_dictation();
            let holds = self.reading.holds_the_keys(&self.shared.app());
            tokio::select! {
                // Folded without a draw: a burst of deltas is one redraw on the
                // next tick, not one redraw each.
                item = self.shown.stream.next(), if !self.shown.over => match item {
                    Some(item) => self.take_in(item),
                    None => {
                        // One that has ended must not be read again, and leaving reads it.
                        self.shown.stream = futures::stream::empty().boxed();
                        self.shown.over = true;
                        // One that ended since did not go with that command.
                        self.fell.take_if(|fell| !fell.explains_an_end());
                    }
                },
                event = self.shared.next_key(), if !holds => match self.moving_on.sees(event) {
                    Some(Input::Key(key)) if self.hurried_by(&key).await => {}
                    Some(Input::Key(key)) => {
                        let copies = self.shared.app().key_on_selection(&key);
                        let action = copies.unwrap_or_else(|| pressed(&self.shared, key));
                        self.act(action).await?;
                    }
                    Some(Input::Paste(text)) => {
                        let mut app = self.shared.app();
                        app.unselects();
                        app.paste(&text);
                        drop(app);
                        self.dirty = true;
                    }
                    // One that changed nothing asks for no frame.
                    Some(Input::Mouse(mouse)) => {
                        let done = self.shared.app().mouse_selects(&mouse);
                        if let Some(action) = done {
                            self.act(action).await?;
                        }
                    }
                    // A different size is a different transcript: the terminal
                    // keeps nothing and the next draw lays it out again. The
                    // tick schedules that draw so a drag's resize reports
                    // become one frame.
                    Some(Input::Resize(_, height)) => {
                        let mut app = self.shared.app();
                        app.unselects();
                        app.resize_modal(height);
                        app.screen_height = height;
                        drop(app);
                        self.resized = true;
                    }
                    // The stream is over: there is no key left to route, and a
                    // redraw on a stream that stays ready would spin.
                    None => return Ok(Why::Gone),
                    // Nobody reports a key that is let go in another window.
                    Some(Input::FocusLost) => {
                        let mut app = self.shared.app();
                        app.dictation_focus_lost();
                        app.looks_away();
                        drop(app);
                        self.dirty = true;
                    }
                    Some(Input::FocusGained) => self.shared.app().looks_back(),
                },
                // The answer to a box a command floated. The turn behind it is
                // still being read and drawn by the arms around this one.
                landed = self.reply.landed(), if self.reply.is_waiting() => {
                    self.shared.app().landed(landed);
                    self.dirty = true;
                }
                heard = self.listening.next(), if self.listening.is_on() => {
                    self.shared.app().dictated(heard);
                    self.arrived = true;
                }
                offered = self.shown.offers.landed(), if self.shown.offers.is_waiting() => {
                    self.shared.app().offered = offered;
                    self.dirty = true;
                }
                (read, came) = self.reading.landed(), if self.reading.is_waiting() => {
                    self.dirty = true;
                    if let Some(came) = came {
                        let action = self.shared.app().read_came(read, came);
                        self.act(action).await?;
                    }
                }
                offered = self.shown.files.landed(), if self.shown.files.is_waiting() => {
                    self.dirty |= self.shared.app().files.offer(self.shown.files.typed(), offered);
                }
                offered = self.shown.sessions.landed(), if self.shown.sessions.is_waiting() => {
                    self.dirty |= self.shared.app().others.offer(self.shown.sessions.typed(), offered);
                }
                offered = self.shown.numbers.landed(), if self.shown.numbers.is_waiting() => {
                    self.dirty |= self.shared.app().numbers.offer(self.shown.numbers.typed(), offered);
                }
                told = self.elsewhere.landed(), if self.elsewhere.is_waiting() => {
                    let mut app = self.shared.app();
                    self.dirty |= std::mem::replace(&mut app.sessions_waiting, told.waiting)
                        != told.waiting;
                    // The answer may be about a session that was left since.
                    let is_shown = told.shown == Some(self.session.id());
                    self.moving_on.told(is_shown && told.moves_on);
                    if is_shown && app.waits != told.waits {
                        app.waits = told.waits;
                        self.dirty = true;
                    }
                    for line in told.lines {
                        app.feedback(line);
                        self.dirty = true;
                    }
                }
                // Heard here because waiting for it where it was made would hold the
                // frame and the keys: a turn can take as long to start as an OS
                // keychain prompt stays up.
                Some(landed) = self.monitor.calls.next() => self.land(landed),
                // Drawn at the next tick, for the reason a delta is.
                () = self.shared.frame_asked() => self.arrived = true,
                () = self.shared.stop_asked() => {
                    self.shared.stops().await;
                    self.dirty = true;
                }
                asked = self.shared.edit_asked() => {
                    edit_page(&self.shared, asked).await;
                    self.dirty = true;
                }
                news = self.agents.next() => {
                    self.arrived |= self.agents.heard(&mut self.shared.app(), news);
                }
                news = self.diff.next() => {
                    self.arrived |= crate::diff::heard(&mut self.shared.app(), news);
                }
                news = self.upkeep.next() => {
                    self.arrived |= self.upkeep.heard(&mut self.shared.app(), news);
                }
                news = self.cost.next() => {
                    self.arrived |= crate::cost::heard(&mut self.shared.app(), news);
                }
                news = self.usage.next() => {
                    self.arrived |= crate::usage::heard(&mut self.shared.app(), news);
                }
                news = self.choosing.next() => {
                    let mut app = self.shared.app();
                    let deleted = news.has_deleted_one();
                    let heard = self.choosing.heard(
                        app.sessions.as_mut(),
                        &self.shared.drafts(),
                        news,
                    );
                    if let Some(refused) = heard.refused {
                        app.report(refused, "open /sessions to see how it stands");
                    }
                    if let Some(said) = heard.said {
                        app.feedback(said);
                    }
                    if deleted {
                        // Its prompts went with it.
                        app.history.reload();
                    }
                    drop(app);
                    self.arrived |= heard.changed;
                    if let Some(chosen) = heard.open {
                        self.ask_of_a_session(crate::sessions::Ask::Open(chosen));
                    }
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
    }

    /// Why the surface is to be left, if somebody asked for that. What a person said of the
    /// session holds, also when a signal came after it.
    fn quits(&self) -> Option<Why> {
        let app = self.shared.app();
        app.quit.then_some(match app.parting {
            Parting::Ends if self.signals.shutdown_requested() => Why::Signalled,
            Parting::Ends => Why::Quits,
            parting => Why::Parts(parting),
        })
    }

    /// Send the next line that was held, once it can go, and say whether anything was
    /// done about the lines that wait.
    async fn release(&mut self) -> Result<bool> {
        // It would be refused, and it can wait. What goes on meanwhile is still waited for by
        // a line that is for the terminal itself.
        if self.shared.app().cut_off.is_some() {
            let ahead = self.running.as_ref().map(Running::ahead);
            self.shared.app().waiting.bar_with(ahead);
            return Ok(false);
        }
        let idle = self.at_rest();
        let unsaid = self.is_owed_an_ending(idle);
        let ahead = self.ahead();
        let action = {
            let mut app = self.shared.app();
            app.waiting.bar_with(ahead);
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
        if let Some(running) = &self.running {
            return Some(running.ahead());
        }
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
            // One that was closed goes on without holding what is sent after it.
            && !(self.reply.is_waiting() && self.shared.app().aside_holds())
            && self.session.wait_idle().now_or_never().is_some()
    }

    /// Whether the session may still be about to say how the line that was let go ended.
    /// A session is at rest as soon as it has committed an ending, and a stream can answer
    /// that nothing is ready while it holds it, so a line is not judged on what has been
    /// read by chance.
    fn is_owed_an_ending(&mut self, idle: bool) -> bool {
        let owed = {
            let app = self.shared.app();
            // Nothing is released while the person is leaving, a grant request or a
            // permission question is up, so there is nothing to judge.
            idle && app.leaving.is_none()
                && app.grants.is_empty()
                && app.permissions.is_empty()
                && app.waiting.unsaid()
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
        self.shown.offers.follow(line, |name, args| {
            if name == crate::commands::HANDOFF {
                // Who there is, is for the commands that start them to say.
                let rows = self.shared.handoff_rows(args);
                return Some(std::future::ready(rows).boxed());
            }
            let command = self.shared.find(name)?;
            Some(crate::offers::ask(
                command,
                args.to_owned(),
                self.shared.reading(),
                Arc::clone(self.session),
            ))
        });
    }

    /// Ask the session what finishes the name of the file that is being typed. Before a
    /// frame, so that a session which answers at once is drawn with its answer.
    fn follow_files(&mut self) {
        let typed = self.shared.app().wants_names();
        let session = &*self.session;
        let offered = self.shown.files.follow(typed.as_deref(), |typed| {
            let session = Arc::clone(session);
            // One that cannot say has none to offer.
            async move { session.complete(&typed).await.unwrap_or_default() }.boxed()
        });
        let files = &mut self.shared.app().files;
        self.dirty |= match offered {
            Some(offered) => files.offer(self.shown.files.typed(), offered),
            None => self.shown.files.is_waiting() && files.asked(),
        };
    }

    /// Ask the session what finishes the number of the issue that is being typed.
    fn follow_numbers(&mut self) {
        let typed = self.shared.app().wants_numbers();
        let session = &self.session;
        let ask = |typed| crate::numbers::ask(session, typed);
        if let Some(offered) = self.shown.numbers.follow(typed.as_deref(), ask) {
            self.dirty |= self
                .shared
                .app()
                .numbers
                .offer(self.shown.numbers.typed(), offered);
        }
    }

    /// Ask the session which others finish the name that is being typed.
    fn follow_sessions(&mut self) {
        let question = self.shared.app().wants_sessions();
        let session = &self.session;
        let ask = |question| crate::naming::ask(session, question);
        if let Some(offered) = self.shown.sessions.follow(question.as_deref(), ask) {
            let asked = self.shown.sessions.typed();
            self.dirty |= self.shared.app().others.offer(asked, offered);
        }
    }

    /// Ask for the page before what is loaded, once what was drawn is close to it.
    fn load_older(&mut self) {
        let wanted = {
            let mut app = self.shared.app();
            let wanted = app.older_wanted();
            if let Some((before, _)) = wanted {
                app.older_asked(before);
            }
            wanted
        };
        let Some((before, limit)) = wanted else {
            return;
        };
        self.call(Kind::Refresh, |session| async move {
            // On a task of its own: a session in this process reads the page on the spot.
            let page = tokio::spawn(async move { session.history(before, limit).await }).await;
            Came::Older {
                before,
                page: page.unwrap_or_else(|died| Err(Error::Other(died.to_string()))),
            }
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
    fn fold(&mut self, item: servo_agent_plugin_sdk::StreamItem) {
        let refresh = touches_reasoning(&item);
        let mode = permission::touches_mode(&item);
        let reloaded = matches!(
            &item,
            StreamItem::Event { event, .. }
                if matches!(event.payload, EventPayload::SessionReloaded { .. })
        );
        self.notify_of(&item);
        let changed = self.shared.fold(item);
        if refresh {
            refresh_reasoning(&self.shared, &**self.session);
        }
        if mode {
            self.refresh_permissions();
        }
        if reloaded {
            if let Some(surfaces) = self.caps.surfaces.as_deref() {
                surfaces.reloaded(self.session);
            }
            let mut app = self.shared.app();
            let workspace = app.workspace.clone();
            apply_presentation(&mut app, self.caps.surfaces.as_deref(), &workspace);
        }
        self.arrived |= changed || refresh || mode;
    }

    /// Take in what ended and send what waited for that. Says whether that is to be acted on
    /// before the next key.
    async fn catch_up(&mut self) -> Result<bool> {
        self.follow_turn();
        // Ahead of the release, which waits for the answer a box was floated for.
        self.reply.follow(&self.shared);
        self.follow_queue();
        self.follow_refused();
        if std::mem::take(&mut self.shown.enter_again) {
            let action = self.shared.app().submit_edit(false);
            self.act(action).await?;
            return Ok(true);
        }
        if self.release().await? {
            return Ok(true);
        }
        // Answered on the way here.
        Ok(self.running.as_ref().is_some_and(Running::is_over))
    }

    /// Move the clocks, and draw when something on screen changed.
    fn tick(&mut self) {
        self.shown.files.again();
        self.shown.numbers.again();
        self.elsewhere
            .follow(self.caps.control.as_ref(), self.session.id());
        self.follow_notices();
        self.follow_tab();
        let background =
            refresh_background(&self.shared, &**self.session) | self.recount_before_leaving();
        let noted = self.say_what_is_going_on();
        let contributed = self.refresh_contributed() | self.follow_settings();
        let switched = self.follow_branch();
        let shown = self.session.widgets();
        let widgets = self.shared.app().widgets_show(shown);
        let spinned = self.shared.app().spin();
        if self.arrived
            || contributed
            || widgets
            || background
            || noted
            || spinned
            || switched
            || self.resized
            || self.shared.plugin_adornments()
            || self.shared.plugin_status_changed()
        {
            self.arrived = false;
            self.resized = false;
            self.dirty = true;
        }
    }

    /// Read the branch again once a `!` line has ended, and every [`BRANCH`] while nothing
    /// runs, since any other program may switch it. Says whether it changed.
    fn follow_branch(&mut self) -> bool {
        let (shell, busy) = {
            let app = self.shared.app();
            (app.person_running(), app.status.busy())
        };
        if !self.branch.is_due(shell, busy) {
            return false;
        }
        let before = self.shared.app().branch.clone();
        refresh_branch(&self.shared, &**self.session);
        self.shared.app().branch != before
    }

    /// Put up what the session's plugins contribute, where it changed. Says whether it did.
    fn refresh_contributed(&mut self) -> bool {
        let changed = self.caps.surfaces.as_deref().is_some_and(|surfaces| {
            self.contributed
                .put_up(&*self.shared, surfaces, self.session)
        });
        // What brings other commands, such as a reload, may bring other agents.
        if changed {
            let mut app = self.shared.app();
            app.files.forget_agents();
            app.numbers.forget();
            self.shown.numbers = Asking::default();
        }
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
        // A message that was refused before it had a turn has no end to wait for.
        let turnless = !self.shared.app().is_owed_a_turn();
        let settling = self.monitor.settling.as_ref();
        if settling.is_some_and(|settling| {
            settling.patience.over() || (turnless && settling.outcome.is_none())
        }) {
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
        // but that it did not close: this is where anyone would look for it. A command is the
        // person's and not the session's, and so is a message that was taken from it.
        let heard = matches!(
            landed.came,
            Came::Closed(_) | Came::Ran(..) | Came::Queue(_)
        );
        let shown = Arc::ptr_eq(&landed.session, self.session);
        if !heard && !shown {
            return;
        }
        match landed.came {
            Came::Done { done: Ok(()), .. } | Came::Closed(Ok(())) => return,
            Came::Closed(Err(error)) => {
                let mut app = self.shared.app();
                match &error {
                    // It runs in a process of its own, which hangs, and the error says that.
                    Error::Timeout(said) => {
                        let hint = ends_it(&landed.session.id(), app.machine.as_deref());
                        app.warning(said, hint);
                    }
                    _ => {
                        let hint = crate::error_hint::hint(
                            &error,
                            "the replacement session is running; check the session directory is writable and no other servo process holds the old session",
                        );
                        app.warning(unclosed(&error), hint);
                    }
                }
            }
            Came::Sent { ticket, taken } => {
                if let Err(error) = sent(&self.shared, ticket, taken) {
                    self.refuse(ticket, &error, SEND_AGAIN);
                }
            }
            Came::Steered { ticket, taken } => {
                let monitor = &mut self.monitor;
                let steered = steered(&self.shared, self.session, monitor, ticket, taken);
                if let Err(error) = steered {
                    self.refuse(ticket, &error, STEER_AGAIN);
                }
            }
            Came::Queue(answer) => self.decided(*answer, shown),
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
            Came::Copied(said, what) => {
                let of_selection = what == crate::selecting::SELECTION;
                self.shared.app().says_copied(said, of_selection);
            }
            Came::Widget { widget, answer } => {
                let mut app = self.shared.app();
                match answer {
                    Ok(answer) => app.widget_answered(&widget, answer),
                    Err(error) => app.warning(error.to_string(), "/widgets says how it runs"),
                }
            }
            Came::Saved(warnings) => {
                // Not through the services, which speak for the command that is running.
                let mut app = self.shared.app();
                for warning in warnings {
                    app.warning(warning.message, warning.hint);
                }
            }
            Came::Mode {
                changed,
                skipped,
                report,
                since,
            } => self.mode_settled(changed, skipped, report, since),
            // What went wrong is said where the page would have been.
            Came::Older { before, page } => self.shared.app().older_came(before, page.ok()),
            // Acted on by `finish`, which can wait for what is still awaited in the loop.
            Came::Ran(id, ran) => {
                if let Some(running) = &mut self.running {
                    running.came_to(id, ran);
                }
            }
        }
        self.dirty = true;
    }

    /// Do what a key asked for.
    async fn act(&mut self, action: Action) -> Result<()> {
        match action {
            Action::None => self.dirty = true,
            Action::Send(line) => {
                let (input, mentions) = self.shared.app().wire(&line);
                self.send_with(Outgoing::Prompt(input), mentions);
            }
            Action::Steer(line) => {
                let (input, mentions) = self.shared.app().wire(&line);
                self.send_with(Outgoing::Steer(input), mentions);
            }
            Action::Edit => {
                edit_line(&self.shared).await;
                self.dirty = true;
            }
            Action::Shell(command) => self.send_placed(Outgoing::Shell(command)),
            Action::Open(at) => {
                open_file(&self.shared, &at).await;
                self.dirty = true;
            }
            Action::OpenWaiting => match self.shared.waiting() {
                Some(waits) => self.run_slash(waits.opens),
                None => self.dirty = true,
            },
            Action::OpenPicture(path) => {
                let shared = Arc::clone(&self.shared);
                tokio::spawn(async move { open_picture(&shared, &path).await });
            }
            Action::Slash(line) => self.run_slash(line),
            Action::Inspect(call) => self.run_inspect(&call),
            Action::InlineSkills { line, steer } => {
                let (input, mentions) = self.shared.app().wire(&line);
                self.send_with(Outgoing::Skills { input, steer }, mentions);
            }
            Action::Interrupt => {
                self.shown.stopped = self.shared.app().is_undecided();
                self.call(Kind::Ask, |session| async move {
                    Came::Done {
                        done: session.interrupt().await,
                        hint: "try stopping the turn again; /quit closes the session if it will not stop",
                    }
                });
                self.dirty = true;
            }
            Action::Cancel => self.cancel(),
            Action::Dictate => self.dictate(true),
            Action::Quit => self.shared.app().leave = true,
            Action::Detach => self.detach(),
            Action::Agents(ask) => {
                match ask {
                    crate::agents::Ask::Start { name, line } => {
                        let (shared, session) =
                            (Arc::clone(&self.shared), Arc::clone(self.session));
                        let started = crate::agents::start::run(shared, session, line);
                        self.agents.starts(name, Box::pin(started));
                    }
                    ask => self
                        .agents
                        .ask(ask, self.session, self.caps.surfaces.as_ref()),
                }
                self.dirty = true;
            }
            Action::Copy(copying) => {
                let shared = Arc::clone(&self.shared);
                self.call(Kind::Refresh, |_| async move {
                    Came::Copied(shared.copy_words(&copying).await, copying.what)
                });
                self.dirty = true;
            }
            Action::PressWidget { widget, id } => {
                self.call(Kind::Refresh, |session| async move {
                    let answer = session.press_widget(&widget, &id).await;
                    Came::Widget { widget, answer }
                });
                self.dirty = true;
            }
            Action::ShowSessions => {
                if !self.show_sessions() {
                    self.shared.app().warning(
                        "There is no list of sessions here",
                        "/resume opens a stored session of this project",
                    );
                }
            }
            Action::Sessions(ask) => self.ask_of_a_session(ask),
            Action::Queue(ask) => self.decide(ask),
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
                let then = self.shared.app().after_answer.take();
                if let Some(line) = then {
                    self.run_slash(line);
                }
                self.dirty = true;
            }
            Action::ResolvePermission(id, answer) => {
                self.answer_permission(id, answer);
                self.dirty = true;
            }
            Action::ResolveGrant(id, decision) => {
                // Refused only when the request is no longer pending, which the
                // reader should know.
                self.call(Kind::Ask, |session| async move {
                    Came::Done {
                        done: session.resolve_grant(&id, decision).await,
                        hint: "the grant request is no longer pending; answer the prompt that is on screen",
                    }
                });
                self.dirty = true;
            }
            Action::Suspend => self.shared.suspends(),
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
    /// otherwise ask them what to do with what is. A session that another surface shows
    /// goes on, and nobody is asked.
    ///
    /// A signal and a terminal that is gone never ask: nobody is there to answer.
    fn answer_leaving(&mut self) {
        if self.signals.shutdown_requested() {
            self.shared.app().quit = true;
            return;
        }
        if self.shared.app().parting != Parting::Ends {
            let since = *self.parting.get_or_insert_with(Instant::now);
            // What they sent is the session's to go on with, so it has to get there.
            let sending = self.monitor.calls.asks(self.session)
                || self.running.as_ref().is_some_and(|it| it.sends().is_some());
            self.shared.app().quit |= !sending || since.elapsed() >= TAKES;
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
        let waits = Instant::now() < asked.until;
        // Looked at on every pass, and the clock makes one of those at every tick.
        if turn && !self.shared.app().status.busy() && waits {
            return;
        }
        let since = asked.since;
        refresh_background(&self.shared, &**self.session);
        let going = self.going(turn);
        let Some(more) = self.stays_for(&going) else {
            self.leaving = None;
            self.dirty = true;
            return;
        };
        // What it says of itself comes a moment after what it did.
        if more && !going.any() && waits {
            return;
        }
        self.leaving = None;
        let mut app = self.shared.app();
        let question = Leaving::new(going);
        app.leaving = Some(match app.surfaces {
            Some(_) => question.or_detach(app.machine.as_deref()),
            None => question,
        });
        app.give_back_since(since, "you asked to quit");
        self.dirty = true;
    }

    /// Leave a session that there is nothing to ask about, and answer `None`: because
    /// another surface shows it, or because `going` is all there is and that is nothing.
    /// Any other answer is whether the session has more to do than `going` can name.
    fn stays_for(&self, going: &Going) -> Option<bool> {
        let activity = self.session.activity();
        let goes_on = activity.surfaces.filter(|_| !activity.ended);
        if goes_on.is_some_and(|all| all > 1) {
            self.shared.app().parts(Parting::ShownElsewhere);
            return None;
        }
        let more = goes_on.is_some() && !self.session.standing().empty;
        if !going.any() && !more {
            let mut app = self.shared.app();
            app.leaving = None;
            app.quit = true;
            return None;
        }
        Some(more)
    }

    /// Whether the session has a turn to finish, by its own word or by what is on screen.
    fn at_work(&self) -> bool {
        self.shared.app().status.busy() || self.session.wait_idle().now_or_never().is_none()
    }

    /// What leaving now would end, `turn` being whether the session is at work.
    fn going(&self, turn: bool) -> Going {
        let app = self.shared.app();
        // What waits for the session to be placed is as good as sent.
        let sending = self.running.as_ref().and_then(Running::sends);
        let shell = app.person_running()
            || self.monitor.calls.start_a_command(self.session)
            || sending == Some(Work::Shell);
        let turn = turn || sending == Some(Work::Turn);
        let slash = self.running.as_ref().is_some_and(Running::ends_by_leaving);
        Going {
            turns: usize::from(turn && !shell),
            commands: usize::from(shell) + usize::from(slash),
            agents: app.live_agents,
            jobs: app.background_jobs,
            workflows: usize::from(app.workflow.is_some()),
        }
    }

    /// Count again what the question about leaving names, and leave once it is
    /// nothing: the person asked to, and there is nothing left to ask about. Says
    /// whether that changed anything.
    fn recount_before_leaving(&self) -> bool {
        if self.shared.app().leaving.is_none() {
            return false;
        }
        let going = self.going(self.at_work());
        if self.stays_for(&going).is_none() {
            return true;
        }
        let mut app = self.shared.app();
        app.leaving
            .as_mut()
            .is_some_and(|leaving| leaving.recount(going))
    }

    /// Give the terminal back, take in what is still owed, and close every session.
    async fn leave(mut self, mut why: Why) -> Result<u8> {
        // Before the terminal is given back, because from then on Ctrl+C is a signal.
        let mut again = Again::install(matches!(why, Why::Gone | Why::Failed(_)));
        // Nobody is left to read what is said, so nothing listens.
        self.listening = Listening::default();
        // The terminal is the user's again before anything is waited for, and before
        // anything is said: what is said is printed under the surface rather than into it,
        // where it would be drawn over and then wiped. Not left to whoever drops the
        // surface last, which can be a command that is still at work.
        self.shared.give_back().await;
        self.shared.app().hang_up();
        // First, for what its message was changed to is kept with the edit.
        self.keep_taken();
        self.shared.app().keep_edit();
        self.keep_refused();
        let mut unclosed = Vec::new();
        // A process of its own sees its commands out by itself. The terminal lets go of it
        // first, so that one that hangs holds nobody up.
        let hosted = self.session.activity().surfaces.is_some();
        let mut refused = match hosted {
            true => None,
            false => self.see_command_out(&mut again, &mut unclosed).await,
        };
        let parting = match why {
            Why::Parts(parting) => parting,
            _ => Parting::Ends,
        };
        // The session went with a command that failed, and nobody asked to leave.
        let fell = self.fell.take().filter(|_| self.shown.over);
        let fell = fell.map(|fell| fell.refused);
        let stays_behind = matches!(why, Why::Failed(_) | Why::Parts(_));
        let kept = (self.shown.over || stays_behind)
            .then(|| self.shared.app().keep_all())
            .flatten();
        // A turn that ended just now can be in the stream and not in the app, because
        // nothing was reading. Folded before the close reason is
        // chosen: `/quit` straight after such a turn must not close the turn
        // before it, and a turn that failed must not exit 0.
        for item in drain(&mut self.shown.stream) {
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
        if matches!(why, Why::Gone | Why::Over) && self.signals.shutdown_requested() {
            why = Why::Signalled;
        }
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
        let busy = !matches!(why, Why::Failed(_))
            && match outcome_on_leaving(&**self.session, drawn_busy).await {
                Some(Ok(outcome)) => {
                    self.shared.app().finished(&outcome);
                    false
                }
                Some(Err(_)) => false,
                None => true,
            };
        // One in a process of its own needs nobody to wait for its turn.
        if matches!(why, Why::Gone | Why::Over) && busy && !hosted {
            let watching = match self.monitor.watching.take() {
                Some(watching) => watching,
                None => self.session.wait_idle(),
            };
            let outcome = tokio::select! {
                biased;
                outcome = watching => Some(outcome),
                // The keys end a moment before the signal does when a terminal is
                // closed, and nobody is left to see how the turn ends.
                () = self.signals.shutdown() => None,
            };
            match outcome {
                None => {
                    why = Why::Signalled;
                    // It heard this signal too, and only another one is not to wait.
                    again = Again::install(false);
                }
                Some(Ok(outcome)) => {
                    absorb(&mut self.shown.stream, &self.shared, Some(&outcome.turn_id)).await;
                    refresh_reasoning(&self.shared, &**self.session);
                    self.shared.app().finished(&outcome);
                }
                Some(Err(_)) => {
                    absorb(&mut self.shown.stream, &self.shared, None).await;
                    refresh_reasoning(&self.shared, &**self.session);
                    self.shared.app().unreported();
                }
            }
        }
        // The prompt a locked send left owed is stored now if it can be: this is
        // the last moment the session exists to recall it.
        self.shared.app().history.flush();
        // Only a person who quits ends a session, or leaves it to go on. Anything else took
        // the surface away from one that may be able to go on.
        let quits = matches!(why, Why::Quits | Why::Parts(_) | Why::MovesOn);
        let goes_on = matches!(why, Why::Parts(_));
        // A surface that failed has no turn it can report as well run, whatever the
        // fold thought of the last one before it went.
        let mut reason = match why {
            Why::Failed(_) => TurnReason::Error,
            Why::Parts(_) | Why::MovesOn => TurnReason::Completed,
            _ if fell.is_some() => TurnReason::Error,
            Why::Signalled => TurnReason::Interrupted,
            Why::Gone if hosted => TurnReason::Interrupted,
            Why::Quits => last_turn(true, busy, self.shared.app().last),
            Why::Gone | Why::Over => last_turn(false, busy, self.shared.app().last),
        };
        let id = self.session.id();
        let used = hosted && self.session.standing().used;
        let (session, sessions) = (Arc::clone(self.session), Arc::clone(&self.caps.sessions));
        let calls = &mut self.monitor.calls;
        match quits && !goes_on {
            true => calls.close(session, sessions, std::future::ready(end_reason(reason))),
            false => calls.leave(session, sessions, end_reason(reason)),
        }
        if hosted {
            self.see_closed(&mut again, &mut unclosed).await;
            refused = self.see_command_out(&mut again, &mut unclosed).await;
        }
        // One a command opened that nobody will see.
        let unshown = self.shared.take_switch();
        if let Some(unshown) = &unshown {
            let (session, sessions) = (Arc::clone(unshown), Arc::clone(&self.caps.sessions));
            let ended = EndReason::Completed;
            let calls = &mut self.monitor.calls;
            match quits && !goes_on_unseen(&**unshown) {
                true => calls.close(session, sessions, std::future::ready(ended)),
                false => calls.leave(session, sessions, ended),
            }
        }
        self.see_closed(&mut again, &mut unclosed).await;
        // Closing can write the record the run was waiting on: a send followed
        // straight by `/quit` reaches the close before the surface has folded
        // `session.created`, and a run that kept a session has to say where it is.
        for item in drain(&mut self.shown.stream) {
            self.shared.app().apply(item);
        }
        let committed = self.shared.app().committed() || used;
        let (palette, machine) = {
            let app = self.shared.app();
            (app.palette.clone(), app.machine.clone())
        };
        let machine = machine.as_deref();
        if let Why::Failed(error) = &why {
            say(notice::error(&palette, error));
        }
        for refused in [refused, fell].into_iter().flatten() {
            say(notice::error(&palette, refused.problem));
            say(notice::hint(&palette, &refused.hint));
        }
        if let Some(kept) = kept {
            say(kept);
        }
        let mut closed = None;
        for (session, error) in unclosed {
            match &unshown {
                _ if Arc::ptr_eq(&session, self.session) => closed = Some(error),
                Some(unshown) if Arc::ptr_eq(&session, unshown) => {
                    let what = "a session that was opened could not be closed";
                    say_unclosed(&palette, &session.id(), what, &error, machine);
                }
                _ => {
                    let what = "the previous session could not be closed";
                    say_unclosed(&palette, &session.id(), what, &error, machine);
                }
            }
        }
        // It is about to be on screen again.
        if matches!(why, Why::MovesOn) && closed.is_none() {
            return Ok(exit_code(reason));
        }
        let stays = hosted
            && (!self.session.activity().ended
                || self.is_cut_off() && parting == Parting::Detached);
        if stays && closed.is_none() {
            // What only took the surface away did no harm to the session.
            if !matches!(why, Why::Failed(_)) {
                reason = TurnReason::Completed;
            }
            if committed {
                let words = match parting {
                    Parting::ShownElsewhere => {
                        "Still open in another terminal, so nothing was ended."
                    }
                    Parting::Ends | Parting::Detached => "Detached.",
                };
                say(notice::come_back(&palette, words, &id, machine));
            }
            return Ok(exit_code(reason));
        }
        Ok(finish(
            &id,
            committed,
            reason,
            closed.as_ref(),
            &palette,
            machine,
        ))
    }

    /// Wait until no session is being closed or left any more, and note what went wrong.
    ///
    /// Nothing else closes a session that was put away, so those are waited for too. What
    /// else was asked of one has nobody left to hear what it comes to.
    async fn see_closed(&mut self, again: &mut Again, unclosed: &mut Vec<Unclosed>) {
        let calls = &mut self.monitor.calls;
        opening::see_out("closing the session", again, async {
            while calls.closing().is_some() {
                if let Some(Landed {
                    session,
                    came: Came::Closed(Err(error)),
                }) = calls.next().await
                {
                    unclosed.push((session, error));
                }
            }
        })
        .await;
    }
}

/// A session that did not close properly, and why.
type Unclosed = (Arc<dyn SessionHandle>, Error);

/// Print `line` on a terminal that has been given back. It can be gone, which `eprintln!`
/// would panic at.
fn say(line: impl fmt::Display) {
    use io::Write as _;
    let _ = writeln!(io::stderr(), "{line}");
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

/// Print that the session `id` did not close properly, on a terminal that has been given back.
/// `what` says which one that is.
fn say_unclosed(
    palette: &Palette,
    id: &SessionId,
    what: &str,
    error: &Error,
    machine: Option<&Machine>,
) {
    // It runs in a process of its own, which hangs, and the error says that by itself.
    let (problem, hint) = match error {
        Error::Timeout(said) => (said.clone(), ends_it(id, machine)),
        _ => (
            format!("{what}: {error}"),
            "check that the session directory is writable, then run it again".to_owned(),
        ),
    };
    say(notice::error(palette, problem));
    say(notice::hint(palette, hint));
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
    machine: Option<&Machine>,
) -> u8 {
    if let Some(error) = closed {
        say_unclosed(
            palette,
            id,
            "the session could not be closed",
            error,
            machine,
        );
    }
    // A session that committed nothing is one the store discards as it closes, so
    // the command that would bring it back names a directory that is already gone:
    // a parting line that cannot be followed is worse than none.
    if committed {
        say(notice::resume(palette, id, machine));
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

    /// Hand `input` to `session` without waiting for its turn to start.
    ///
    /// The session answers a send once the turn's start is in its log, and what a
    /// turn needs first can take minutes: a keychain-backed key waits for the person
    /// to unlock the keychain. The loop draws that wait and reads the key that stops
    /// it, so it is the loop that hears the answer.
    ///
    /// The send is polled once here, which puts it in the session's mailbox and
    /// counts the session as busy before anything after it asks either. A refusal
    /// already in hand is returned.
    fn send(
        &mut self,
        shared: &Shared,
        session: &Arc<dyn SessionHandle>,
        ticket: Ticket,
        input: servo_agent_plugin_sdk::Input,
    ) -> Result<()> {
        let sent_at_once = self.calls.make(session, Kind::Ask, |session| async move {
            let taken = session.send(input).await;
            Came::Sent { ticket, taken }
        });
        match sent_at_once {
            Some(Landed {
                came: Came::Sent { ticket, taken },
                ..
            }) => sent(shared, ticket, taken),
            _ => Ok(()),
        }
    }

    /// Hand `input` to the turn that is running in `session`, and go on. A refusal already in
    /// hand is returned.
    fn steer(
        &mut self,
        shared: &Shared,
        session: &Arc<dyn SessionHandle>,
        ticket: Ticket,
        input: servo_agent_plugin_sdk::Input,
    ) -> Result<()> {
        let steered_at_once = self.calls.make(session, Kind::Ask, |session| async move {
            let taken = session.steer(input).await;
            Came::Steered { ticket, taken }
        });
        match steered_at_once {
            Some(Landed {
                came: Came::Steered { ticket, taken },
                ..
            }) => steered(shared, session, self, ticket, taken),
            _ => Ok(()),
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
    /// A side question that was closed is still wanted, since `/btw` opens it again.
    /// Asked of the app rather than told by whatever closed the box: a key, a
    /// session switch and a second box each end one in a different place, and a
    /// reply kept for a box that is gone would go on spending what it was asked to.
    /// A reply that replaces another drops it as it is put in its place.
    fn follow(&mut self, shared: &Shared) {
        if let Some(parked) = shared.take_aside() {
            self.waiting = Some(parked);
        }
        if !shared.app().wants_answer() {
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
    let draft = {
        let mut app = shared.app();
        app.input.accept_dictation();
        app.input.draft().text
    };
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

/// Hand a text of a page to the editor, and answer the page with what it saved.
async fn edit_page(shared: &Shared, asked: Editing) {
    let edited = match shared.edit(&asked.text).await {
        Ok(Edited::Saved(text)) => Ok(text),
        Ok(Edited::Failed(why)) => Err(why),
        Err((problem, hint)) => Err(format!("{problem}: {hint}")),
    };
    let _ = asked.answer.send(edited);
}

/// Open a changed file in the editor, and say on the `/diff` screen when that fails.
async fn open_file(shared: &Shared, at: &crate::diff::At) {
    let machine = shared.app().machine.clone();
    let opened = if let Some(machine) = machine {
        let name = &machine.name;
        Err(format!(
            "The file is on {name}, where no editor of this machine can open it"
        ))
    } else if at.file.is_file() {
        match shared.edit_file(&at.file, at.line).await {
            Ok(Edited::Saved(_)) => Ok(()),
            Ok(Edited::Failed(why)) => Err(why),
            Err((problem, hint)) => Err(format!("{problem}: {hint}")),
        }
    } else {
        Err("There is no such file any more".to_owned())
    };
    if let Some(screen) = &mut shared.app().diff {
        screen.edited(opened);
    }
}

/// Open the picture in the file `path`, and say why it can't be: on the review it belongs
/// to, or in the conversation.
async fn open_picture(shared: &Shared, path: &Path) {
    let machine = shared.app().machine.as_ref().map(|it| it.name.clone());
    let opened = match machine {
        Some(name) => Err(format!(
            "The picture is on {name}, and can't be opened here"
        )),
        None => {
            let path = path.to_owned();
            let named = tokio::task::spawn_blocking(move || crate::opener::with_ending(&path));
            match named.await {
                Ok(Ok(path)) => pictures_program(&path).await,
                Ok(Err(why)) => Err(why),
                Err(_) => Err("The picture couldn't be opened".to_owned()),
            }
        }
    };
    if let Err(why) = opened {
        let mut app = shared.app();
        let question = app.question.as_mut();
        if let Some(review) = question.and_then(|question| question.review.as_mut()) {
            review.tell(&why);
        } else {
            app.feedback(why);
        }
        drop(app);
        shared.ask_for_frame();
    }
}

#[cfg(not(test))]
use crate::opener::open_picture as pictures_program;

/// A test opens nothing on the machine.
#[cfg(test)]
async fn pictures_program(_: &Path) -> Result<(), String> {
    Err("a test opens nothing".to_owned())
}

/// What a keypress asks for, with the app let go of before anything is awaited.
///
/// The lock is taken and released inside this call: a guard that outlived it would
/// be held across the `await` a send or an interrupt does, and the surface would
/// deadlock itself on the next draw.
pub(crate) fn pressed(shared: &Shared, key: KeyEvent) -> Action {
    shared.app().key(key)
}

/// Take in that the prompt of `ticket` has a turn, or say why it has none.
fn sent(shared: &Shared, ticket: Ticket, taken: Result<TurnId>) -> Result<()> {
    let turn = taken?;
    shared.app().answered(ticket, &Delivery::Queued(turn));
    Ok(())
}

/// What to do about a prompt the session did not take.
const SEND_AGAIN: &str = "check the session is still running, then send it again";

/// What to do about a steer the session did not take.
const STEER_AGAIN: &str =
    "retry the steer once the turn is running, or send the message after it finishes";

/// Take in where a line steered into the running turn went, or say why it went nowhere.
///
/// It is booked after the answer, which says which dock the line waits in: a turn that had
/// already decided its last reply cannot take it.
fn steered(
    shared: &Shared,
    session: &Arc<dyn SessionHandle>,
    monitor: &mut Monitor,
    ticket: Ticket,
    taken: Result<Delivery>,
) -> Result<()> {
    let delivery = taken?;
    shared.app().delivered(ticket, &delivery);
    monitor.watch(Arc::clone(session));
    Ok(())
}

/// Report a session or provider failure with the hint for its cause.
fn failed(shared: &Shared, error: &Error, fallback: &str) {
    let hint = crate::error_hint::hint(error, fallback);
    let mut app = shared.app();
    app.failed(error.to_string(), hint);
    app.ended(Work::Turn, Ending::Failed);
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
    let beside = Beside::of(session);
    let mut app = shared.app();
    beside.show(&mut app) | crate::upkeep::refresh_about(&mut app, session)
}

/// What goes on beside the conversation of a session.
pub(crate) struct Beside {
    jobs: usize,
    /// The ones waiting for a slot included.
    agents: usize,
    surfaces: Option<usize>,
    workflow: Option<RunningWorkflow>,
}

impl Beside {
    pub(crate) fn of(session: &dyn SessionHandle) -> Self {
        let background = session.background();
        let load = session.agent_load();
        let activity = session.activity();
        Self {
            jobs: background.map_or(0, |background| background.active_ids().len()),
            agents: load.running + load.queued,
            surfaces: activity.surfaces,
            workflow: activity.workflow,
        }
    }

    /// Have `app` show it. Says whether a count on screen changed.
    pub(crate) fn show(&self, app: &mut App) -> bool {
        app.surfaces = self.surfaces;
        let workflow = app.workflow != self.workflow;
        app.workflow.clone_from(&self.workflow);
        app.set_background_jobs(self.jobs) | app.set_live_agents(self.agents) | workflow
    }
}

/// What ends the session `id` when its process does not answer.
fn ends_it(id: &SessionId, machine: Option<&Machine>) -> String {
    let there = machine.map_or_else(String::new, |machine| format!("ssh {} ", machine.name));
    format!("end it with {there}servo session stop {id}")
}

/// What is said of a session put away that did not close properly.
fn unclosed(error: &Error) -> String {
    format!("the previous session could not be closed: {error}")
}

/// Apply the destination workspace's presentation settings to a switched session.
fn apply_presentation(app: &mut App, surfaces: Option<&dyn SessionSurfaces>, workspace: &Path) {
    let presentation = surfaces.map_or_else(Default::default, |surfaces| {
        surfaces.presentation(workspace)
    });
    app.present(&presentation);
}

/// The name and the arguments of a `/name args` line.
pub(crate) fn route(line: &str) -> (String, &str) {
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
    if shared.app().machine.is_some() {
        let surfaces = shared.surfaces();
        let there = session.cwd().and_then(|cwd| surfaces?.branch(&cwd));
        shared.app().branch = there.map(|branch| display_safe(&branch).into_owned());
        return;
    }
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
    let mut asked = OpenOptions::default();
    asked.effort.clone_from(&start.effort);
    match &start.resume {
        Some(target) => {
            // The model goes in the resume rather than after it: it is applied
            // before the stored provider is set up, so a session whose provider
            // was removed still opens on the model that was named.
            let mut opts = ResumeOpts::new(target.clone(), here).with_open(asked);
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
            let mut opts = CreateOpts::none().with_cwd(here).with_open(asked);
            opts.worktree = start.worktree.clone();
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

pub(crate) mod attaching;
mod choosing;
pub(crate) use choosing::put_up;
pub(crate) mod command;
mod contributed;
mod dictation;
mod moving_on;
mod notifying;
mod permission;
pub(crate) use permission::settle;
mod placing;
pub(crate) mod queue;
mod reaching;
mod refused;

#[cfg(test)]
mod slow;
#[cfg(test)]
pub(crate) mod tests;
