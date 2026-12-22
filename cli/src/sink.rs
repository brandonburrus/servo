//! Where the process sends the events a session emits.
//!
//! `--json` writes each event to stdout as one JSON line, which is what
//! the evals read; otherwise a person gets a short progress line per interesting
//! event on stderr, and the answer alone on stdout. A tool call reads as a block
//! of its own: the description, the command, and what it printed.
//!
//! A frontend is a viewer, so a session never waits for one: the sink hands each
//! event to a writer thread and returns. A pipe nobody is reading then costs the
//! stream what it could not take, rather than stopping the turn behind a write
//! that cannot finish.

use std::ffi::OsStr;
use std::io::{IsTerminal, Write};
use std::sync::atomic::{self, AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use servo_agent_core::EventSink;
use servo_agent_sdk::CommandLevel;
use servo_agent_sdk::palette::{Palette, Role, Theme};
use servo_agent_sdk::{
    ApprovalDecision, Capabilities, Event, EventPayload, NetworkGrant, ReapOutcome, SessionId,
    TransientPayload, TurnReason,
};

use crate::hint;
use crate::style;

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
    /// Close a reply the model streamed: a line ends where the reply does, and a
    /// reply that was never streamed leaves the answer stream as it was.
    Break,
    /// Everything sent before has been written; say so and stop.
    Flush(SyncSender<()>),
}

/// Whether a stream wants colour: a terminal that has not said no.
///
/// A pipe gets none of it, and neither does a terminal that said no — `NO_COLOR`
/// or `TERM=dumb`. This is the same three-part decision `style::color_on` makes
/// for the run's own lines, so a run cannot draw its blocks in hue while the
/// `error:` under them is plain: `servo run | tee` reads as plain text, and a
/// redirected log never carries an escape.
fn wants_colour(stream: impl IsTerminal) -> bool {
    if !stream.is_terminal() {
        return false;
    }
    // An empty `NO_COLOR` is a variable that was cleared, not a terminal that
    // said no — the surface reads it the same way.
    if std::env::var_os("NO_COLOR").is_some_and(|value| !value.is_empty()) {
        return false;
    }
    // `dumb` is a terminal only in name: it prints the escapes as text.
    std::env::var_os("TERM").is_none_or(|term| term.as_os_str() != OsStr::new("dumb"))
}

/// The process-wide sink.
#[derive(Debug)]
pub(crate) struct StreamSink {
    /// Set once a problem has been shown, so the caller does not repeat it.
    told: AtomicBool,
    /// Why the last turn that failed did, for the caller to say.
    failure: Mutex<Option<String>>,
    /// Set once a piece of the answer has gone to the answer stream, so the turn
    /// ending does not print the whole of it a second time.
    streamed: AtomicBool,
    /// What this run's stream is for, which is what decides whether a delta is a
    /// piece of the answer or a line of the log.
    mode: Mode,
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
}

impl StreamSink {
    pub(crate) fn new(mode: Mode, stream: bool, context: hint::Context, theme: &Theme) -> Self {
        let (jobs, queue) = channel();
        let behind = Arc::new(AtomicUsize::new(0));
        let written = Arc::new(AtomicUsize::new(0));
        let reached = Arc::clone(&behind);
        let progressed = Arc::clone(&written);
        let writer = Writer::new(mode, stream, context, theme);
        std::thread::Builder::new()
            .name("servo-events".to_owned())
            .spawn(move || writer.run(queue, &reached, &progressed))
            .expect("the event writer thread");
        Self {
            told: AtomicBool::new(false),
            failure: Mutex::new(None),
            streamed: AtomicBool::new(false),
            mode,
            stream,
            jobs,
            behind,
            written,
        }
    }

    /// Hand the turn's answer to the writer, behind everything already queued.
    ///
    /// The answer is the last line of a run, and queued progress is drawn by the
    /// same writer: printing it here instead would put it inside the block of the
    /// command that produced it whenever the stream was behind.
    pub(crate) fn answer(&self, text: String) {
        self.post(Job::Answer(text));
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
        settle(&self.jobs, &self.behind, &self.written);
    }

    /// Whether the sink has already told the person what went wrong.
    ///
    /// Decided when the event arrives, not when it is drawn: the caller reads this
    /// once the turn is over, and the writer may still be behind.
    pub(crate) fn told(&self) -> bool {
        self.told.load(Ordering::Relaxed)
    }

    /// Why the last turn that failed did, as the session recorded it.
    pub(crate) fn failure(&self) -> Option<String> {
        self.failure
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// Take what the writer has, then stop.
///
/// The sink outlives the run that built it by no more than the last `Arc`, so this
/// is where the output still queued is written: a process that exited with it
/// unwritten would have dropped the end of its own stream.
impl Drop for StreamSink {
    fn drop(&mut self) {
        settle(&self.jobs, &self.behind, &self.written);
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
/// only a writer with no progress at all is left behind.
fn settle(jobs: &Sender<Job>, behind: &AtomicUsize, written: &AtomicUsize) {
    let (ack, settled) = sync_channel(1);
    behind.fetch_add(1, Ordering::Relaxed);
    if jobs.send(Job::Flush(ack)).is_err() {
        behind.fetch_sub(1, Ordering::Relaxed);
        return;
    }
    let mut last = written.load(Ordering::Relaxed);
    loop {
        match settled.recv_timeout(SETTLE_STALL) {
            Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                let now = written.load(Ordering::Relaxed);
                if now == last {
                    break;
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
        if matches!(&event.payload, EventPayload::ModelError { .. }) {
            self.told.store(true, Ordering::Relaxed);
        }
        if let Some(message) = turn_failure(&event) {
            *self.failure.lock().unwrap_or_else(PoisonError::into_inner) = Some(message.to_owned());
        }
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
        let streamed = match &event.payload {
            EventPayload::Transient(TransientPayload::ModelDelta { text, .. }) => {
                text.as_deref().is_some_and(|text| !text.is_empty())
            }
            _ => false,
        };
        if streamed && self.stream && matches!(self.mode, Mode::Human { .. }) {
            self.streamed.store(true, Ordering::Relaxed);
            return true;
        }
        streamed && matches!(self.mode, Mode::Jsonl)
    }
}

/// Why a turn failed, when `event` is the session's record that one did.
fn turn_failure(event: &Event) -> Option<&str> {
    match &event.payload {
        EventPayload::Warning { code, message } if code == "turn.failed" => Some(message),
        _ => None,
    }
}

/// Whether an event may hold up the session until the writer has room.
///
/// A committed event is one the transcript is built from, and a stream missing one
/// would disagree with the log. A transient one is output the log keeps in full
/// anyway, which is why only this one is queued past the backlog budget.
fn commits(event: &Event) -> bool {
    event.seq.is_some()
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
    context: hint::Context,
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
}

impl Writer<Box<dyn Write + Send>, Box<dyn Write + Send>, Box<dyn Write + Send>> {
    /// The writer the process uses: the log on stdout, and anything said in words
    /// — a failure, a command a dead process left behind — on stderr, so a reader
    /// parsing the log never has to skip a line of prose. A person's view is
    /// stderr entirely, and the answer alone is what reaches stdout.
    fn new(mode: Mode, stream: bool, context: hint::Context, theme: &Theme) -> Self {
        let out: Box<dyn Write + Send> = match mode {
            Mode::Jsonl => Box::new(std::io::stdout()),
            Mode::Human { .. } => Box::new(std::io::stderr()),
        };
        // A log has no prose to colour, so only the words that fall outside it do.
        let out_colour = matches!(mode, Mode::Human { .. }) && wants_colour(std::io::stderr());
        Self {
            mode,
            stream,
            context,
            out_ink: Ink::new(theme, out_colour),
            err_ink: Ink::new(theme, wants_colour(std::io::stderr())),
            out,
            err: Box::new(std::io::stderr()),
            answer: Box::new(std::io::stdout()),
            open: false,
            offered: None,
        }
    }
}

impl<O: Write, E: Write, A: Write> Writer<O, E, A> {
    /// Write until the sink is dropped, answering a flush when one arrives.
    fn run(mut self, queue: Receiver<Job>, behind: &AtomicUsize, written: &AtomicUsize) {
        for job in queue {
            match job {
                Job::Event(event) => self.event(&event),
                Job::Answer(text) => self.answer(&text),
                Job::Break => self.break_line(),
                Job::Flush(ack) => {
                    let _ = self.out.flush();
                    let _ = self.answer.flush();
                    let _ = ack.send(());
                }
            }
            behind.fetch_sub(1, atomic::Ordering::Relaxed);
            written.fetch_add(1, atomic::Ordering::Relaxed);
        }
    }

    fn event(&mut self, event: &Event) {
        match self.mode {
            Mode::Jsonl => {
                if let Ok(line) = serde_json::to_string(event) {
                    let _ = writeln!(self.out, "{line}");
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

    fn answer(&mut self, text: &str) {
        // Drawn only once what was queued before it is out, so the answer lands
        // under the block that produced it and never inside one.
        let _ = self.out.flush();
        if self.open {
            // The reply was written as it arrived, so this is the same text again:
            // what is left to draw is the end of the line it is on.
            self.break_line();
            return;
        }
        let text = servo_agent_sdk::display_safe(text);
        let _ = writeln!(self.answer, "{text}");
        let _ = self.answer.flush();
    }

    /// Put a streamed piece of the answer where the answer goes, as it arrives.
    ///
    /// No chrome: a line already on the terminal cannot be restyled, so a reply
    /// drawn this way is what the model said, in the order it said it. It is also
    /// all a person can be given before the turn ends — the formatted answer is
    /// the `--no-stream` run's.
    fn streamed_text(&mut self, text: &str) {
        if !self.stream || !matches!(self.mode, Mode::Human { .. }) {
            return;
        }
        let _ = self.out.flush();
        let text = servo_agent_sdk::display_safe(text);
        let _ = write!(self.answer, "{text}");
        let _ = self.answer.flush();
        self.open = true;
    }

    /// End a line the streamed reply left open.
    fn break_line(&mut self) {
        if self.open {
            let _ = writeln!(self.answer);
            let _ = self.answer.flush();
            self.open = false;
        }
    }

    fn human(&mut self, event: &Event) {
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
            EventPayload::ModelRetry { .. } | EventPayload::ModelError { .. }
        ) {
            self.break_line();
        }
        // In words mode there is no log to keep clean, so everything a person
        // reads is on stderr; in log mode prose is the only thing that is not
        // JSON, so it goes to stderr and the log stays parseable.
        let (out, ink, quiet, commands): (&mut dyn Write, &Ink, bool, CommandLevel) =
            match self.mode {
                Mode::Jsonl => (&mut self.err, &self.err_ink, false, CommandLevel::Command),
                Mode::Human { quiet, commands } => (&mut self.out, &self.out_ink, quiet, commands),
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
                ..
            } => {
                // The block opens here so a long command shows what it is while
                // it runs; `tool.finished` closes it with the output. The `$`
                // carries the accent and the command sits with its `>` at
                // metadata: the description is the sentence, the command is the
                // evidence under it, and the glyphs do the structure, so this
                // reads the same with every hue gone.
                let description = servo_agent_sdk::display_safe(description);
                let _ = writeln!(out, "\n{} {description}", ink.paint(Role::Accent, "$"));
                if commands != CommandLevel::Description {
                    for line in command.lines() {
                        let _ = writeln!(out, "{}", ink.line(Role::Dim, "> ", line));
                    }
                }
            }
            EventPayload::ToolFinished {
                outcome:
                    servo_agent_sdk::protocol::ExecOutcome {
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
                ..
            } => {
                if !quiet {
                    let line = format!(
                        "retry {attempt} after {} in {retry_in_ms}ms",
                        error_kind.as_str()
                    );
                    let _ = writeln!(out, "{}", ink.paint(Role::Dim, &line));
                }
            }
            EventPayload::ModelError {
                error_kind,
                status,
                message,
                ..
            } => {
                let _ = writeln!(out, "{}", style::error(message));
                if let Some(hint) = hint::model_error(error_kind.as_str(), *status, &self.context) {
                    let _ = writeln!(out, "{}", style::hint(&hint));
                }
            }
            EventPayload::Warning { message, .. } => {
                let _ = writeln!(
                    out,
                    "{}",
                    ink.paint_inline(Role::Warn, &format!("warning: {message}"))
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
                let _ = writeln!(out, "{}", ink.paint_inline(Role::Warn, &line));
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
                let denied = servo_agent_sdk::display_safe(&denied_text);
                let line = format!("warning: sandbox denied: {denied}");
                let _ = writeln!(out, "{}", ink.paint_inline(Role::Warn, &line));
            }
            EventPayload::ApprovalResolved { decision, .. } => match decision {
                ApprovalDecision::Deny => {
                    if !quiet {
                        let line = "not rerun: refused by the approval policy (see `--approve`)";
                        let _ = writeln!(out, "{}", ink.paint(Role::Dim, line));
                    }
                }
                // Said even when quiet: the run widened what a command may do.
                ApprovalDecision::AllowOnce => {
                    let line = format!("rerunning with {}", granted(self.offered.as_ref()));
                    let _ = writeln!(out, "{}", ink.paint_inline(Role::Warn, &line));
                }
                ApprovalDecision::AllowUnsandboxed => {
                    let line = "rerunning with no sandbox";
                    let _ = writeln!(out, "{}", ink.paint_inline(Role::Warn, line));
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
                        ink.paint_inline(Role::Warn, &format!("warning: {line}"))
                    );
                }
            }
            EventPayload::TurnFinished { reason, .. } => {
                if !quiet && *reason == TurnReason::Interrupted {
                    let _ = writeln!(out, "{}", ink.paint(Role::Warn, "interrupted"));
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
    servo_agent_sdk::display_safe(&parts.join(", ")).into_owned()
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
            servo_agent_sdk::display_safe(session.as_str())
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
    Some(servo_agent_sdk::display_safe(&line).into_owned())
}

/// The escapes a human block is written in, resolved once for the stream it
/// goes to.
///
/// `servo run` prints lines, not cells, so it has no buffer to style: the same
/// roles the surface draws with go out as terminal sequences, and a stream that
/// is not a terminal gets none of them. Glyphs and indentation carry the
/// structure either way, which is why nothing is left unreadable when these are
/// all empty.
struct Ink {
    accent: String,
    dim: String,
    alert: String,
    warn: String,
    reset: String,
}

impl Ink {
    fn new(theme: &Theme, colour: bool) -> Self {
        Self::of(Palette::for_terminal(theme.clone()).with_colour(colour))
    }

    fn of(palette: Palette) -> Self {
        let reset = if palette.plain() {
            String::new()
        } else {
            "\x1b[0m".to_owned()
        };
        Self {
            accent: palette.ansi(Role::Accent),
            dim: palette.ansi(Role::Dim),
            alert: palette.ansi(Role::Alert),
            warn: palette.ansi(Role::Warn),
            reset,
        }
    }

    fn open(&self, role: Role) -> &str {
        match role {
            Role::Accent => &self.accent,
            Role::Alert => &self.alert,
            Role::Warn => &self.warn,
            _ => &self.dim,
        }
    }

    fn paint(&self, role: Role, text: &str) -> String {
        let text = servo_agent_sdk::display_safe(text);
        let open = self.open(role);
        if open.is_empty() {
            text.into_owned()
        } else {
            format!("{open}{text}{}", self.reset)
        }
    }

    /// Paint prose whose inline values are marked with backticks. Each value
    /// takes the accent, restoring the outer tone before the prose continues;
    /// plain output drops the ticks instead of leaving the markup behind.
    fn paint_inline(&self, role: Role, text: &str) -> String {
        let text = servo_agent_sdk::display_safe(text);
        let open = self.open(role);
        if self.accent.is_empty() {
            return text.replace('`', "");
        }
        let mut painted = String::with_capacity(text.len());
        let mut base_pending = false;
        if !open.is_empty() {
            painted.push_str(open);
        }
        let mut value = false;
        for (index, part) in text.split('`').enumerate() {
            if index > 0 {
                value = !value;
            }
            if !value {
                if base_pending && !part.is_empty() {
                    painted.push_str(open);
                    base_pending = false;
                }
                painted.push_str(part);
                continue;
            }
            if !open.is_empty() {
                painted.push_str(&self.reset);
                base_pending = true;
            }
            painted.push_str(&self.accent);
            painted.push_str(part);
            painted.push_str(&self.reset);
        }
        if !open.is_empty() && !base_pending {
            painted.push_str(&self.reset);
        }
        painted
    }

    /// One prefixed line of a block, painted in one piece so the tone survives
    /// the indent. An empty line keeps a bare prefix, so a blank line of output
    /// still reads as part of the block.
    fn line(&self, role: Role, prefix: &str, body: &str) -> String {
        let body = body.trim_end_matches('\r');
        let text = if body.is_empty() {
            prefix.trim_end().to_owned()
        } else {
            format!("{prefix}{body}")
        };
        self.paint(role, &text)
    }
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
