//! Where the process sends the events a session emits.
//!
//! `--json` writes each event to stdout as one JSON line, which is what
//! the evals read; otherwise a person gets a short progress line per interesting
//! event on stderr, and the answer alone on stdout. A tool call reads as a block
//! of its own: the description, the command, and what it printed.
//!
//! A run whose stream is a terminal is drawn there as the terminal frontend draws its
//! transcript ([`screen`]). The lines here are what a file or a pipe gets.
//!
//! A frontend is a viewer, so a session never waits for one: the sink hands each
//! event to a writer thread and returns. A pipe nobody is reading then costs the
//! stream what it could not take, rather than stopping the turn behind a write
//! that cannot finish.

use std::collections::BTreeMap;
use std::io::Write;
use std::sync::atomic::{self, AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use servo_agent_core::{EventSink, TuiConfig};
use servo_agent_plugin_sdk::CommandLevel;
use servo_agent_plugin_sdk::palette::{Role, Theme};
use servo_agent_plugin_sdk::{
    ApprovalDecision, Capabilities, Event, EventPayload, MsgId, NetworkGrant, PERMISSIONS_ID,
    ReapOutcome, SessionId, TransientPayload, TurnReason,
};

use crate::hint;
use crate::refused::Refused;
use crate::style::{self, Ink};
use crate::table::printable_json;

mod screen;

use screen::Screen;

/// What the sink does with each event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// One line per event on stdout.
    Jsonl,
    /// Progress on stderr. `quiet` keeps the block and drops the output and the
    /// progress lines; `commands` decides what the block says.
    Human { quiet: bool, commands: CommandLevel },
}

/// How far behind the writer may fall before output on its way to a screen is
/// dropped rather than queued.
///
/// Deep enough to ride out a frontend that is briefly behind. Nothing the
/// transcript is built from is ever dropped, so this is a latency budget for
/// drawing, not a memory cap: a frontend that never reads slows the writer and
/// costs the run its progress lines, and the process still exits.
const QUEUE: usize = 1024;

/// What the writer thread takes.
enum Job {
    /// Draw this event.
    Event(Box<Event>),
    /// Draw the turn's answer, which is the last thing a run says.
    Answer(String),
    /// What each message has cost, now that a turn is over.
    Cost(BTreeMap<MsgId, u64>),
    /// Say this line of the command line's own on the screen.
    Say(String),
    /// Leave nothing on the screen that would be drawn again.
    End,
    /// Close a reply the model streamed: a line ends where the reply does, and a
    /// reply that was never streamed leaves the answer stream as it was.
    Break,
    /// Everything sent before has been written; say so and stop.
    Flush(SyncSender<()>),
}

/// The process-wide sink.
#[derive(Debug)]
pub(crate) struct StreamSink {
    /// Set once a problem has been shown, so the caller does not repeat it.
    told: AtomicBool,
    /// Why the last turn that failed did, for the caller to say.
    failure: Mutex<Option<String>>,
    /// Why the last reply is not a whole answer, when it is not one.
    cut_short: Mutex<Option<&'static str>>,
    /// Set once the model has answered a request of this run.
    replied: AtomicBool,
    /// Set when the endpoint refused the run's first request over its output schema.
    schema_refused: AtomicBool,
    /// The commands that needed permission nobody could give, for the caller to
    /// list at the end.
    refused: Mutex<Refused>,
    /// Set once a piece of the answer has gone to the answer stream, so the turn
    /// ending does not print the whole of it a second time.
    streamed: AtomicBool,
    /// What this run's stream is for, which is what decides whether a delta is a
    /// piece of the answer or a line of the log.
    mode: Mode,
    /// Whether the pieces of a reply are kept back, because the run's answer is checked
    /// once it is whole. The log still says all of it, in `model.response`.
    whole: bool,
    /// Whether the work of the run is drawn on a terminal, where its cost is shown and
    /// what the command line says goes through the writer.
    screen: bool,
    /// Whether the reply is being drawn as it arrives. `--no-stream` fetches the
    /// whole reply, so its deltas are the answer arriving in one piece behind the
    /// turn rather than a line being written, and none of it is drawn here.
    stream: bool,
    /// Unbounded on purpose. A bounded queue makes the run wait on the frontend,
    /// and a frontend whose reader stopped is a wait that never ends: the send
    /// would block the thread driving the turn, and Ctrl+C could not reach it.
    /// Backpressure lives in `behind` instead, where only the drawing is lost.
    jobs: Sender<Job>,
    /// How many jobs are queued and not yet written.
    behind: Arc<AtomicUsize>,
    /// Jobs the writer has finished, so settling can tell a slow reader from a
    /// stalled one.
    written: Arc<AtomicUsize>,
    /// Why the log on stdout is short, once a write to it has failed.
    lost: Lost,
}

/// The first write to the log on stdout that failed, as the writer leaves it.
type Lost = Arc<Mutex<Option<(std::io::ErrorKind, String)>>>;

impl StreamSink {
    /// `context` is the endpoint that the hints on its errors are about, if that is known.
    pub(crate) fn new(
        mode: Mode,
        stream: bool,
        context: impl Into<Option<hint::Context>>,
        theme: &Theme,
    ) -> Self {
        Self::with(mode, stream, context.into(), theme, None)
    }

    /// The sink of a run, which has a terminal to itself where there is one. `answers` says
    /// whether the reply is drawn at all.
    pub(crate) fn of_run(
        mode: Mode,
        stream: bool,
        context: Option<hint::Context>,
        tui: &TuiConfig,
        answers: bool,
    ) -> Self {
        let screen = match mode {
            Mode::Jsonl => None,
            Mode::Human { quiet, commands } => screen::open(tui, quiet, commands, answers),
        };
        let sink = Self::with(mode, stream, context, &tui.theme, screen);
        if sink.screen {
            let (jobs, behind) = (sink.jobs.clone(), Arc::clone(&sink.behind));
            let written = Arc::clone(&sink.written);
            style::say_through(Some(Box::new(move |line| {
                behind.fetch_add(1, Ordering::Relaxed);
                if jobs.send(Job::Say(line.to_owned())).is_err() {
                    return false;
                }
                // The process may end right after it.
                settle(&jobs, &behind, &written);
                true
            })));
        }
        sink
    }

    fn with(
        mode: Mode,
        stream: bool,
        context: Option<hint::Context>,
        theme: &Theme,
        screen: Option<Screen>,
    ) -> Self {
        let on_screen = screen.as_ref().is_some_and(Screen::draws_work);
        let (jobs, queue) = channel();
        let behind = Arc::new(AtomicUsize::new(0));
        let written = Arc::new(AtomicUsize::new(0));
        let reached = Arc::clone(&behind);
        let progressed = Arc::clone(&written);
        let lost = Lost::default();
        let writer = Writer::new(mode, stream, context, theme, Arc::clone(&lost), screen);
        std::thread::Builder::new()
            .name("servo-events".to_owned())
            .spawn(move || writer.run(queue, &reached, &progressed))
            .expect("the event writer thread");
        Self {
            told: AtomicBool::new(false),
            failure: Mutex::new(None),
            cut_short: Mutex::new(None),
            replied: AtomicBool::new(false),
            schema_refused: AtomicBool::new(false),
            refused: Mutex::default(),
            streamed: AtomicBool::new(false),
            mode,
            whole: false,
            screen: on_screen,
            stream,
            jobs,
            behind,
            written,
            lost,
        }
    }

    /// The same, saying nothing of a reply before it is whole.
    pub(crate) fn whole_replies(mut self, whole: bool) -> Self {
        self.whole = whole;
        self
    }

    /// Hand the turn's answer to the writer, behind everything already queued.
    ///
    /// The answer is the last line of a run, and queued progress is drawn by the
    /// same writer: printing it here instead would put it inside the block of the
    /// command that produced it whenever the stream was behind.
    pub(crate) fn answer(&self, text: String) {
        self.post(Job::Answer(text));
    }

    /// Whether the cost of a turn is shown when it ends.
    pub(crate) fn shows_cost(&self) -> bool {
        self.screen && matches!(self.mode, Mode::Human { quiet: false, .. })
    }

    /// Say what each message has cost, now that a turn is over.
    pub(crate) fn cost(&self, messages: BTreeMap<MsgId, u64>) {
        self.post(Job::Cost(messages));
    }

    /// Whether any of the answer reached the answer stream as it arrived.
    ///
    /// Read by the run once the turn is over: an answer already written piece by
    /// piece is not written again, and `--no-stream` is the run that never set it.
    pub(crate) fn streamed(&self) -> bool {
        self.streamed.load(Ordering::Relaxed)
    }

    /// End a reply the model streamed.
    ///
    /// Queued like everything else so the newline lands behind the last piece of
    /// text rather than in front of it. A reply that was never streamed is not
    /// closed, because the answer the run hands over later is not open.
    pub(crate) fn break_line(&self) {
        self.post(Job::Break);
        // Waited for, not just queued: whatever the run says next — a failure in
        // words, the exit — goes to a different stream, and a line still open
        // there would put the first word of it on the end of the reply.
        self.settle();
    }

    /// Wait for the writer to finish what it has, unless it gets nowhere.
    pub(crate) fn settle(&self) -> bool {
        settle(&self.jobs, &self.behind, &self.written)
    }

    /// Whether the whole log reached stdout, or why not.
    pub(crate) fn delivered(&self) -> Result<(), String> {
        let settled = self.settle();
        let lost = self.lost.lock().unwrap_or_else(PoisonError::into_inner);
        match &*lost {
            Some((_, why)) => Err(why.clone()),
            None if settled => Ok(()),
            None => Err("nothing reads it".to_owned()),
        }
    }

    /// Why some of the log or the answer is not on stdout, when its reader did not close
    /// the pipe. A reader that stops early is not a failure of the run.
    pub(crate) fn unwritten(&self) -> Option<String> {
        self.settle();
        let lost = self.lost.lock().unwrap_or_else(PoisonError::into_inner);
        lost.as_ref()
            .filter(|(kind, _)| *kind != std::io::ErrorKind::BrokenPipe)
            .map(|(_, why)| why.clone())
    }

    /// Whether the sink has already told the person what went wrong.
    ///
    /// Decided when the event arrives, not when it is drawn: the caller reads this
    /// once the turn is over, and the writer may still be behind.
    pub(crate) fn told(&self) -> bool {
        self.told.load(Ordering::Relaxed)
    }

    /// The commands refused because nobody could give permission, each with what
    /// asked for it.
    pub(crate) fn refused(&self) -> Vec<String> {
        self.refused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .lines()
            .to_vec()
    }

    /// Why the last turn that failed did, as the session recorded it.
    pub(crate) fn failure(&self) -> Option<String> {
        self.failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Why the last reply is not a whole answer: a refusal, or one that was cut off.
    /// Its text can still be valid JSON, as `12` is of `123`.
    pub(crate) fn cut_short(&self) -> Option<&'static str> {
        *self
            .cut_short
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether the endpoint refused the run's first request over its output schema.
    /// One it has answered under before is not what a later refusal is about.
    pub(crate) fn schema_refused(&self) -> bool {
        self.schema_refused.load(Ordering::Relaxed)
    }

    /// Keep what the run asks about the model's replies once a turn is over.
    fn note_reply(&self, payload: &EventPayload) {
        let cut_short = |why| {
            *self
                .cut_short
                .lock()
                .unwrap_or_else(PoisonError::into_inner) = why;
        };
        match payload {
            EventPayload::ModelRequest { .. } => cut_short(None),
            EventPayload::ModelResponse { .. } => self.replied.store(true, Ordering::Relaxed),
            EventPayload::Warning { code, .. } => match code.as_str() {
                "refusal" => cut_short(Some("the model refused to answer")),
                "content_filter" => {
                    cut_short(Some("the endpoint's content filter ended the answer"));
                }
                "truncated" => {
                    cut_short(Some("the answer was cut off at the output token limit"));
                }
                _ => {}
            },
            EventPayload::ModelError {
                status: Some(400 | 422),
                message,
                ..
            } if !self.replied.load(Ordering::Relaxed) => {
                let message = message.to_ascii_lowercase();
                if message.contains("response_format") || message.contains("schema") {
                    self.schema_refused.store(true, Ordering::Relaxed);
                }
            }
            _ => {}
        }
    }
}

/// Take what the writer has, then stop.
///
/// The sink outlives the run that built it by no more than the last `Arc`, so this
/// is where the output still queued is written: a process that exited with it
/// unwritten would have dropped the end of its own stream.
impl Drop for StreamSink {
    fn drop(&mut self) {
        if self.screen {
            style::say_through(None);
        }
        self.post(Job::End);
        self.settle();
    }
}

/// How long a writer may make no progress before settling gives up. A reader
/// that is slow but reading keeps resetting this; one whose pipe is full does
/// not, and the process must still be able to exit.
const SETTLE_STALL: Duration = Duration::from_secs(1);

/// Ask the writer to finish what it has.
///
/// The marker goes in behind whatever is already queued, so nothing drops the
/// turn's last committed event: the process would otherwise exit having drawn
/// everything but the end of its own stream. A closed reader makes the write
/// fail promptly, and a slow reader is waited for as long as it keeps writing;
/// only a writer with no progress at all is left behind. Returns whether it finished.
fn settle(jobs: &Sender<Job>, behind: &AtomicUsize, written: &AtomicUsize) -> bool {
    let (ack, settled) = sync_channel(1);
    behind.fetch_add(1, Ordering::Relaxed);
    if jobs.send(Job::Flush(ack)).is_err() {
        behind.fetch_sub(1, Ordering::Relaxed);
        return false;
    }
    let mut last = written.load(Ordering::Relaxed);
    loop {
        match settled.recv_timeout(SETTLE_STALL) {
            Ok(()) => return true,
            Err(RecvTimeoutError::Disconnected) => return false,
            Err(RecvTimeoutError::Timeout) => {
                let now = written.load(Ordering::Relaxed);
                if now == last {
                    return false;
                }
                last = now;
            }
        }
    }
}

impl EventSink for StreamSink {
    /// A frontend is a viewer, not the record: the store's sink is what can fail
    /// durably, and a closed stdout is the operator's problem, not the session's.
    /// Reporting it here would stop a turn because a pipe went away.
    fn write(&self, event: Event) -> std::io::Result<()> {
        if self.whole && is_text(&event) {
            return Ok(());
        }
        if matches!(&event.payload, EventPayload::ModelError { .. }) {
            self.told.store(true, Ordering::Relaxed);
        }
        self.refused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .note(&event.payload);
        if let Some(message) = turn_failure(&event) {
            *self.failure.lock().unwrap_or_else(PoisonError::into_inner) = Some(message.to_owned());
        }
        self.note_reply(&event.payload);
        if commits(&event) || self.is_streamed_text(&event) {
            // Part of the turn's own record: the frontend gets it however far
            // behind it is, and the turn does not wait for room to be made.
            self.post(Job::Event(Box::new(event)));
        } else if self.behind.load(Ordering::Relaxed) < QUEUE {
            // A piece of output on its way to a screen. It is worth drawing and not
            // worth a backlog, so a frontend that has fallen this far behind stops
            // being told about it.
            self.post(Job::Event(Box::new(event)));
        }
        Ok(())
    }
}

impl StreamSink {
    /// Queue a job and count it as unwritten.
    ///
    /// Never waits: the queue is unbounded, so the only thing a stalled frontend
    /// can cost is memory, and the only thing a stalled frontend must not cost is
    /// the turn's ability to be interrupted.
    fn post(&self, job: Job) {
        self.behind.fetch_add(1, Ordering::Relaxed);
        if self.jobs.send(job).is_err() {
            self.behind.fetch_sub(1, Ordering::Relaxed);
        }
    }

    /// Whether this event is a piece of an answer being streamed to a person.
    ///
    /// Such a piece is not a record and it is not droppable either: a reader that
    /// is behind would lose the middle of a sentence the run never repeats. In log
    /// mode it stays what it already was, a line of the log, and nothing here is
    /// owed.
    fn is_streamed_text(&self, event: &Event) -> bool {
        let streamed = is_text(event);
        if streamed && self.stream && matches!(self.mode, Mode::Human { .. }) {
            self.streamed.store(true, Ordering::Relaxed);
            return true;
        }
        streamed && matches!(self.mode, Mode::Jsonl)
    }
}

/// Whether an event is a piece of a reply's text.
fn is_text(event: &Event) -> bool {
    match &event.payload {
        EventPayload::Transient(TransientPayload::ModelDelta { text, .. }) => {
            text.as_deref().is_some_and(|text| !text.is_empty())
        }
        _ => false,
    }
}

/// Why a turn failed, when `event` is the session's record that one did.
pub(crate) fn turn_failure(event: &Event) -> Option<&str> {
    match &event.payload {
        EventPayload::Warning { code, message, .. } if code == "turn.failed" => Some(message),
        _ => None,
    }
}

/// Whether an event may hold up the session until the writer has room.
///
/// A committed event is one the transcript is built from, and a stream missing one
/// would disagree with the log. A transient one is output the log keeps in full
/// anyway, which is why only this one is queued past the backlog budget.
fn commits(event: &Event) -> bool {
    event.seq().is_some()
}

/// Draws events, on the thread that owns the streams.
///
/// Generic over where the lines go so the rendering can be tested without one.
struct Writer<O: Write, E: Write, A: Write> {
    mode: Mode,
    /// Whether a reply's deltas are a line being written to a person. Off for
    /// `--no-stream`, whose deltas are one whole answer fetched behind the turn
    /// and drawn from the turn's end instead.
    stream: bool,
    context: Option<hint::Context>,
    /// The roles the block on each stream is drawn in. Asked per stream: the
    /// answer and the block can be redirected separately, and one of them being
    /// a pipe says nothing about the other.
    out_ink: Ink,
    err_ink: Ink,
    out: O,
    err: E,
    answer: A,
    /// Whether the answer being drawn is one the model streamed, which is what
    /// tells the turn's end whether a line is still open.
    open: bool,
    /// The narrow grant last asked about, said when it is allowed.
    offered: Option<Capabilities>,
    /// Whether the run's result is written, which is the last line of the log.
    closed: bool,
    /// The model the run began with, once a backup has taken over from it.
    main: Option<String>,
    lost: Lost,
    /// What draws the run where a stream of it is a terminal.
    screen: Option<Screen>,
}

/// How often what goes on is drawn again at most, and how often its marks turn.
const FRAME: Duration = Duration::from_millis(33);
const TICK: Duration = Duration::from_millis(120);

impl Writer<Box<dyn Write + Send>, Box<dyn Write + Send>, Box<dyn Write + Send>> {
    /// The writer the process uses: the log on stdout, and anything said in words
    /// — a failure, a command a dead process left behind — on stderr, so a reader
    /// parsing the log never has to skip a line of prose. A person's view is
    /// stderr entirely, and the answer alone is what reaches stdout.
    fn new(
        mode: Mode,
        stream: bool,
        context: Option<hint::Context>,
        theme: &Theme,
        lost: Lost,
        screen: Option<Screen>,
    ) -> Self {
        let out: Box<dyn Write + Send> = match mode {
            Mode::Jsonl => Box::new(std::io::stdout()),
            Mode::Human { .. } => Box::new(std::io::stderr()),
        };
        // A log has no prose to colour, so only the words that fall outside it do.
        let out_colour =
            matches!(mode, Mode::Human { .. }) && style::stream_color_on(std::io::stderr());
        Self {
            mode,
            stream,
            context,
            out_ink: Ink::new(theme, out_colour),
            err_ink: Ink::new(theme, style::stream_color_on(std::io::stderr())),
            out,
            err: Box::new(std::io::stderr()),
            answer: Box::new(std::io::stdout()),
            open: false,
            offered: None,
            closed: false,
            main: None,
            lost,
            screen,
        }
    }
}

impl<O: Write, E: Write, A: Write> Writer<O, E, A> {
    /// Write until the sink is dropped, answering a flush when one arrives.
    fn run(mut self, queue: Receiver<Job>, behind: &AtomicUsize, written: &AtomicUsize) {
        let mut drawn = Instant::now();
        let mut turned = Instant::now();
        // Whether something was taken in since the screen was drawn.
        let mut stale = false;
        loop {
            let moves = self.screen.as_ref().is_some_and(Screen::moves);
            let job = if stale {
                queue.recv_timeout(FRAME.saturating_sub(drawn.elapsed()))
            } else if moves {
                queue.recv_timeout(TICK.saturating_sub(turned.elapsed()))
            } else {
                queue.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            match job {
                Ok(job) => {
                    self.job(job);
                    behind.fetch_sub(1, atomic::Ordering::Relaxed);
                    written.fetch_add(1, atomic::Ordering::Relaxed);
                    stale = self.screen.is_some();
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            let Some(screen) = &mut self.screen else {
                continue;
            };
            let turns = moves && turned.elapsed() >= TICK;
            if turns {
                screen.tick();
                turned = Instant::now();
            }
            if turns || (stale && drawn.elapsed() >= FRAME) {
                screen.draw();
                drawn = Instant::now();
                stale = false;
            }
        }
    }

    fn job(&mut self, job: Job) {
        match job {
            Job::Event(event) => self.event(&event),
            Job::Answer(text) => self.answer(&text),
            Job::Break => self.break_line(),
            Job::Cost(messages) => {
                if let Some(screen) = &mut self.screen {
                    screen.cost(messages);
                }
            }
            Job::Say(line) => {
                if let Some(screen) = &mut self.screen {
                    screen.say(&line);
                }
            }
            Job::End => {
                if let Some(screen) = &mut self.screen {
                    screen.end();
                }
            }
            Job::Flush(ack) => {
                if let Some(screen) = &mut self.screen {
                    screen.settle();
                }
                let flushed = self.out.flush();
                self.note_lost(flushed);
                let _ = self.answer.flush();
                let _ = ack.send(());
            }
        }
    }

    fn event(&mut self, event: &Event) {
        match self.mode {
            // Output on its way to a screen has no number and can come late.
            Mode::Jsonl if self.closed => {}
            Mode::Jsonl => {
                self.closed = matches!(&event.payload, EventPayload::RunResult { .. });
                if let Ok(line) = serde_json::to_string(event) {
                    let written = writeln!(self.out, "{}", printable_json(line));
                    self.note_lost(written);
                }
                // The log goes to stdout; a failure, and a command a dead
                // process left in the workspace, still deserve a line in words.
                if matches!(
                    &event.payload,
                    EventPayload::ModelError { .. }
                        | EventPayload::CommandReaped { .. }
                        | EventPayload::PluginError { .. }
                ) {
                    self.human(event);
                }
            }
            // The run ends a failed turn with its own lines, so the session's
            // record of why is not drawn as a second account of it.
            Mode::Human { .. } if turn_failure(event).is_some() => {}
            Mode::Human { .. } => self.human(event),
        }
    }

    /// Keep why a write to the log failed, when it is the first one.
    fn note_lost(&self, written: std::io::Result<()>) {
        if self.mode == Mode::Jsonl {
            self.note_answer_lost(written);
        }
    }

    /// The same for the answer, which is on stdout in every mode.
    fn note_answer_lost(&self, written: std::io::Result<()>) {
        if let Err(error) = written {
            let mut lost = self.lost.lock().unwrap_or_else(PoisonError::into_inner);
            lost.get_or_insert_with(|| (error.kind(), error.to_string()));
        }
    }

    /// Whether the answer is on the screen, and not to be written as it is.
    fn draws_answer(&self) -> bool {
        self.screen.as_ref().is_some_and(Screen::draws_answer)
    }

    fn answer(&mut self, text: &str) {
        if self.draws_answer() {
            return;
        }
        // Drawn only once what was queued before it is out, so the answer lands
        // under the block that produced it and never inside one.
        let _ = self.out.flush();
        if self.open {
            // The reply was written as it arrived, so this is the same text again:
            // what is left to draw is the end of the line it is on.
            self.break_line();
            return;
        }
        let text = servo_agent_plugin_sdk::display_safe(text);
        let written = writeln!(self.answer, "{text}").and_then(|()| self.answer.flush());
        self.note_answer_lost(written);
    }

    /// Put a streamed piece of the answer where the answer goes, as it arrives.
    ///
    /// No chrome: a line already on the terminal cannot be restyled, so a reply
    /// drawn this way is what the model said, in the order it said it. It is also
    /// all a person can be given before the turn ends — the formatted answer is
    /// the `--no-stream` run's.
    fn streamed_text(&mut self, text: &str) {
        if !self.stream || !matches!(self.mode, Mode::Human { .. }) || self.draws_answer() {
            return;
        }
        let _ = self.out.flush();
        let text = servo_agent_plugin_sdk::display_safe(text);
        let written = write!(self.answer, "{text}").and_then(|()| self.answer.flush());
        self.note_answer_lost(written);
        self.open = true;
    }

    /// End a line the streamed reply left open.
    fn break_line(&mut self) {
        if self.open {
            let written = writeln!(self.answer).and_then(|()| self.answer.flush());
            self.note_answer_lost(written);
            self.open = false;
        }
    }

    fn human(&mut self, event: &Event) {
        let Some(screen) = &mut self.screen else {
            return self.said(event, None);
        };
        // What is fetched whole is drawn once the response has it.
        let drawn = (self.stream || !is_text(event)) && screen.event(event);
        if !screen.draws_work() {
            return self.said(event, None);
        }
        if drawn {
            // The answer can go somewhere else, as the model wrote it.
            match &event.payload {
                EventPayload::Transient(TransientPayload::ModelDelta {
                    text: Some(text), ..
                }) if !text.is_empty() => self.streamed_text(text),
                EventPayload::ModelResponse { .. } => self.break_line(),
                _ => {}
            }
            return;
        }
        let mut words = Vec::new();
        self.said(event, Some(&mut words));
        if let Some(screen) = &mut self.screen
            && !words.is_empty()
        {
            screen.say(&String::from_utf8_lossy(&words));
        }
    }

    /// Say `event` in lines, to `words` for the screen or else to the stream of the run.
    fn said(&mut self, event: &Event, words: Option<&mut Vec<u8>>) {
        // A retry or a failure can arrive while a streamed line is still open. The
        // diagnostic is written to a different stream, but on a terminal both
        // streams are one screen, so the line is ended first or the note lands
        // inside the reply it interrupts. What the failed attempt streamed stays
        // where it stopped, on a line of its own, and the attempt that replaces it
        // starts on the next one — the model's partial reply is already on the
        // screen and cannot be taken back, so it is separated and named instead of
        // being silently joined to the answer that succeeded.
        if matches!(
            &event.payload,
            EventPayload::ModelRetry { .. }
                | EventPayload::ModelChanged { .. }
                | EventPayload::ModelError { .. }
        ) {
            self.break_line();
        }
        // In words mode there is no log to keep clean, so everything a person
        // reads is on stderr; in log mode prose is the only thing that is not
        // JSON, so it goes to stderr and the log stays parseable.
        let (out, ink, quiet, commands): (&mut dyn Write, &Ink, bool, CommandLevel) =
            match (self.mode, words) {
                (Mode::Jsonl, _) => (&mut self.err, &self.err_ink, false, CommandLevel::Command),
                (Mode::Human { quiet, commands }, Some(words)) => {
                    (words, &self.out_ink, quiet, commands)
                }
                (Mode::Human { quiet, commands }, None) => {
                    (&mut self.out, &self.out_ink, quiet, commands)
                }
            };
        match &event.payload {
            // The answer's text, drawn between the blocks the turn ran rather than
            // held back to the end: this is the whole of what streaming changes.
            EventPayload::Transient(TransientPayload::ModelDelta {
                text: Some(text), ..
            }) if !text.is_empty() => {
                self.streamed_text(text);
            }
            // One round of a turn is one reply: the next round starts on a line
            // of its own, and this is what puts it there.
            EventPayload::ModelResponse { .. } => self.break_line(),
            EventPayload::ToolStarted {
                description,
                command,
                shell,
                ..
            } => {
                // The block opens here so a long command shows what it is while
                // it runs; `tool.finished` closes it with the output. The `$`
                // carries the accent and the command sits with its `>` at
                // metadata: the description is the sentence, the command is the
                // evidence under it, and the glyphs do the structure, so this
                // reads the same with every hue gone.
                let description = servo_agent_plugin_sdk::display_safe(description);
                let _ = writeln!(out, "\n{} {description}", ink.paint(Role::Accent, "$"));
                if commands != CommandLevel::Description {
                    let mut lead = shell
                        .as_ref()
                        .map_or_else(|| "> ".to_owned(), |name| format!("> [{name}] "));
                    for line in command.lines() {
                        let _ = writeln!(out, "{}", ink.line(Role::Dim, &lead, line));
                        lead.replace_range(.., "> ");
                    }
                }
            }
            EventPayload::ToolFinished {
                outcome:
                    servo_agent_plugin_sdk::protocol::ExecOutcome {
                        exit_code,
                        signal,
                        timed_out,
                        interrupted,
                        output_inline,
                        ..
                    },
                ..
            } => {
                let failure = failure_line(*exit_code, *signal, *timed_out, *interrupted);
                // Output is what a reader opts into — except when there is
                // something to answer for, because a failure's output is the
                // failure. Indented under the command when one was drawn.
                let shown = !quiet && (failure.is_some() || commands == CommandLevel::Output);
                if shown {
                    let indent = if commands == CommandLevel::Description {
                        "  "
                    } else {
                        "    "
                    };
                    for line in output_inline.lines() {
                        let _ = writeln!(out, "{}", ink.line(Role::Dim, indent, line));
                    }
                }
                if !quiet {
                    if let Some(line) = failure {
                        let _ = writeln!(out, "{}", ink.paint(Role::Alert, &line));
                    }
                    let _ = writeln!(out);
                }
            }
            EventPayload::ModelRetry {
                attempt,
                error_kind,
                retry_in_ms,
                message,
                ..
            } => {
                if !quiet {
                    let why = message
                        .as_deref()
                        .map(|message| {
                            format!(": {}", servo_agent_plugin_sdk::display_safe(message))
                        })
                        .unwrap_or_default();
                    let line = format!(
                        "retry {attempt} after {} in {retry_in_ms}ms{why}",
                        error_kind.as_str()
                    );
                    let _ = writeln!(out, "{}", ink.paint(Role::Dim, &line));
                }
            }
            payload @ (EventPayload::ModelChanged { .. }
            | EventPayload::ModelBackupSkipped { .. }) => {
                // Nobody chooses a model during a run, so the first one left is the main one.
                if let EventPayload::ModelChanged {
                    from: Some(from), ..
                } = &payload
                {
                    self.main
                        .get_or_insert_with(|| format!("{}/{}", from.provider, from.model));
                }
                if let Some(note) = payload
                    .backup_note(
                        self.main.as_deref(),
                        &servo_agent_plugin_sdk::ModelNames::default(),
                    )
                    .filter(|_| !quiet)
                {
                    let note = servo_agent_plugin_sdk::display_safe(&note);
                    let _ = writeln!(out, "{}", ink.paint(Role::Dim, &note));
                }
            }
            EventPayload::ModelError {
                error_kind,
                status,
                message,
                ..
            } => {
                let _ = writeln!(out, "{}", ink.error(message));
                let context = self.context.as_ref();
                if let Some(hint) = context
                    .and_then(|context| hint::model_error(error_kind.as_str(), *status, context))
                {
                    let _ = writeln!(out, "{}", ink.hint(&hint));
                }
            }
            EventPayload::Warning { message, .. } => {
                let line = format!("warning: {message}");
                let _ = writeln!(
                    out,
                    "{}",
                    ink.feedback(Role::Warn, servo_agent_plugin_sdk::without_escapes(&line))
                );
            }
            // A fault is worth saying on a surface with no transcript, for any
            // plugin: a fail-closed hook stops or denies the action and stays
            // active, while a fail-open hook is turned off for the session and the
            // action goes on without it.
            EventPayload::PluginError {
                plugin,
                point,
                message,
            } => {
                let line = format!(
                    "warning: plugin {plugin} failed at {}: {message}",
                    point.as_str()
                );
                let _ = writeln!(out, "{}", ink.feedback(Role::Warn, &line));
            }
            EventPayload::ToolVetoed { plugin, reason, .. }
                if plugin == PERMISSIONS_ID && !quiet =>
            {
                let reason = servo_agent_plugin_sdk::display_safe(reason);
                let line = format!("not run: {reason}");
                let _ = writeln!(out, "{}", ink.paint(Role::Dim, &line));
            }
            EventPayload::ApprovalRequested { detail, .. } => {
                self.offered.clone_from(&detail.grant);
                let denied: Vec<String> = detail
                    .denials
                    .iter()
                    .map(|denial| format!("{} {}", denial.operation, denial.target))
                    .collect();
                // The paths are the refused command's own words.
                let denied_text = denied.join(", ");
                let denied = servo_agent_plugin_sdk::display_safe(&denied_text);
                let line = format!("warning: sandbox denied: {denied}");
                let _ = writeln!(out, "{}", ink.feedback(Role::Warn, &line));
            }
            EventPayload::ApprovalResolved { decision, .. } => match decision {
                ApprovalDecision::Deny => {
                    if !quiet {
                        let line = "not rerun: refused by the approval policy (see --approve)";
                        let _ = writeln!(out, "{}", ink.paint(Role::Dim, line));
                    }
                }
                // Said even when quiet: the run widened what a command may do.
                ApprovalDecision::AllowOnce => {
                    let line =
                        format!("warning: rerunning with {}", granted(self.offered.as_ref()));
                    let _ = writeln!(out, "{}", ink.feedback(Role::Warn, &line));
                }
                ApprovalDecision::AllowUnsandboxed => {
                    let line = "warning: rerunning with no sandbox";
                    let _ = writeln!(out, "{}", ink.feedback(Role::Warn, line));
                }
                _ => {}
            },
            EventPayload::CommandReaped {
                pid,
                outcome,
                reason,
                session_id,
            } => {
                if let Some(line) = reaped(*pid, *outcome, reason.as_deref(), session_id.as_ref()) {
                    let _ = writeln!(
                        out,
                        "{}",
                        ink.feedback(Role::Warn, format_args!("warning: {line}"))
                    );
                }
            }
            EventPayload::TurnFinished { reason, .. } => {
                if !quiet && *reason == TurnReason::Interrupted {
                    let _ = writeln!(out, "{}", ink.feedback(Role::Warn, "interrupted"));
                }
            }
            _ => {}
        }
    }
}

/// What one rerun was allowed, in words a terminal will not act on.
fn granted(grant: Option<&Capabilities>) -> String {
    let Some(grant) = grant else {
        return "the narrow grant".to_owned();
    };
    let mut parts: Vec<String> = grant.write.iter().map(|p| format!("write {p}")).collect();
    match &grant.network {
        Some(NetworkGrant::Open) => parts.push("network access".to_owned()),
        Some(NetworkGrant::Hosts(hosts)) => {
            parts.extend(hosts.iter().map(|host| format!("connect to {host}")));
        }
        Some(_) => parts.push("network access".to_owned()),
        None => {}
    }
    servo_agent_plugin_sdk::display_safe(&parts.join(", ")).into_owned()
}

/// What to say about a command a killed servo left behind: the workspace may
/// have changed under the resumed turn, and nothing else in the log says so.
///
/// `Unverified` is not a claim that a process is running: the executor may have
/// failed to read the process table, found the recorded leader gone, or been
/// unable to confirm an exit after a signal. The line says only what the record
/// supports, and the reason names the check that failed.
///
/// A command a descendant session left is named for that session: the resumed
/// session's own turn did not start it.
fn reaped(
    pid: u32,
    outcome: ReapOutcome,
    reason: Option<&str>,
    session: Option<&SessionId>,
) -> Option<String> {
    // The id comes out of a log file, like the text the lines around this one
    // strip, so a terminal sequence in it is dropped rather than obeyed.
    let owner = match session {
        Some(session) => format!(
            "left by session {}",
            servo_agent_plugin_sdk::display_safe(session.as_str())
        ),
        None => "from the interrupted turn".to_owned(),
    };
    let line = match outcome {
        ReapOutcome::Stopped => {
            format!("a command {owner} was still running (pid {pid}) and was stopped")
        }
        ReapOutcome::Unverified => format!(
            "a command {owner} (pid {pid}) could not be confirmed stopped \
             and may still be running: {}",
            reason.unwrap_or("no reason given")
        ),
        _ => format!("a command {owner} (pid {pid}) was left in an unrecognized state"),
    };
    Some(servo_agent_plugin_sdk::display_safe(&line).into_owned())
}

/// How a call failed, when it did. A call that did its job says nothing beyond
/// its output, so a duration or a zero exit code never reaches the screen.
fn failure_line(
    exit_code: Option<i32>,
    signal: Option<i32>,
    timed_out: bool,
    interrupted: bool,
) -> Option<String> {
    if interrupted {
        Some("! interrupted".to_owned())
    } else if timed_out {
        Some("! timed out".to_owned())
    } else if let Some(signal) = signal {
        Some(format!("! signal {signal}"))
    } else {
        exit_code
            .filter(|code| *code != 0)
            .map(|code| format!("! exit {code}"))
    }
}

#[cfg(test)]
mod tests;
