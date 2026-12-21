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
use std::sync::Arc;
use std::sync::atomic::{self, AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::time::Duration;

use servo_agent_core::EventSink;
use servo_agent_sdk::CommandLevel;
use servo_agent_sdk::palette::{Palette, Role, Theme};
use servo_agent_sdk::{
    ApprovalDecision, Capabilities, Event, EventPayload, NetworkGrant, ReapOutcome, SessionId,
    TurnReason,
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

/// How long the queue may take to empty when the process is done with it.
///
/// The writer is stuck on a frontend that stopped reading in this window; the
/// alternative to giving up on it is not exiting.
const SETTLE: Duration = Duration::from_secs(1);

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
}

impl StreamSink {
    pub(crate) fn new(mode: Mode, stream: bool, context: hint::Context, theme: &Theme) -> Self {
        let (jobs, queue) = channel();
        let behind = Arc::new(AtomicUsize::new(0));
        let reached = Arc::clone(&behind);
        let writer = Writer::new(mode, stream, context, theme);
        std::thread::Builder::new()
            .name("servo-events".to_owned())
            .spawn(move || writer.run(queue, &reached))
            .expect("the event writer thread");
        Self {
            told: AtomicBool::new(false),
            streamed: AtomicBool::new(false),
            mode,
            stream,
            jobs,
            behind,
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
        settle(&self.jobs, &self.behind);
    }

    /// Whether the sink has already told the person what went wrong.
    ///
    /// Decided when the event arrives, not when it is drawn: the caller reads this
    /// once the turn is over, and the writer may still be behind.
    pub(crate) fn told(&self) -> bool {
        self.told.load(Ordering::Relaxed)
    }
}

/// Take what the writer has, then stop.
///
/// The sink outlives the run that built it by no more than the last `Arc`, so this
/// is where the output still queued is written: a process that exited with it
/// unwritten would have dropped the end of its own stream.
impl Drop for StreamSink {
    fn drop(&mut self) {
        settle(&self.jobs, &self.behind);
    }
}

/// Ask the writer to finish what it has, giving up after `SETTLE`.
///
/// The marker goes in behind whatever is already queued, so nothing drops the
/// turn's last committed event: the process would otherwise exit having drawn
/// everything but the end of its own stream. The wait for the marker to be
/// answered is the whole budget, and it is measured from the drop.
fn settle(jobs: &Sender<Job>, behind: &AtomicUsize) {
    let (ack, settled) = sync_channel(1);
    behind.fetch_add(1, Ordering::Relaxed);
    if jobs.send(Job::Flush(ack)).is_err() {
        behind.fetch_sub(1, Ordering::Relaxed);
        return;
    }
    let _ = settled.recv_timeout(SETTLE);
}

impl EventSink for StreamSink {
    /// A frontend is a viewer, not the record: the store's sink is what can fail
    /// durably, and a closed stdout is the operator's problem, not the session's.
    /// Reporting it here would stop a turn because a pipe went away.
    fn write(&self, event: Event) -> std::io::Result<()> {
        if matches!(&event.payload, EventPayload::ModelError { .. }) {
            self.told.store(true, Ordering::Relaxed);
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
            EventPayload::ModelDelta { text, .. } => {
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
    fn run(mut self, queue: Receiver<Job>, behind: &AtomicUsize) {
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
            EventPayload::ModelDelta {
                text: Some(text), ..
            } if !text.is_empty() => {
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
                exit_code,
                signal,
                timed_out,
                interrupted,
                output_inline,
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
            // A hook that faults is off for the rest of the session and the turn goes
            // on, which for a plugin that enforces something (a budget) is a run that
            // continues unguarded and still exits 0. Nothing else says so on a
            // surface with no transcript, so it is said here, for any plugin.
            EventPayload::PluginError {
                plugin,
                point,
                message,
            } => {
                let line = format!(
                    "warning: plugin {plugin} failed at {} and is off for the rest of this \
                     session: {message}",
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
mod tests {
    use super::{
        AtomicUsize, Ink, Job, Mode, Ordering, QUEUE, SETTLE, StreamSink, Writer, channel, commits,
        failure_line, reaped, settle,
    };
    use crate::hint;
    use servo_agent_core::EventSink;
    use servo_agent_sdk::CommandLevel;
    use servo_agent_sdk::palette::{Palette, Role, Theme};
    use servo_agent_sdk::{
        BlobRef, ErrorKind, Event, EventPayload, FinishReason, MsgId, ReapOutcome, ReqId,
        SessionId, TurnId, TurnReason, Usage,
    };
    use std::io::Write;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn context() -> hint::Context {
        hint::Context {
            provider: "test".to_owned(),
            api: "chat".to_owned(),
            base_url: String::new(),
            key: crate::hint::KeyHint::Env("TEST_KEY".to_owned()),
        }
    }

    fn writer(mode: Mode) -> Writer<Vec<u8>, Vec<u8>, Vec<u8>> {
        Writer {
            mode,
            stream: true,
            context: context(),
            out_ink: Ink::of(Palette::none()),
            err_ink: Ink::of(Palette::none()),
            out: Vec::new(),
            err: Vec::new(),
            answer: Vec::new(),
            open: false,
            offered: None,
        }
    }

    fn delta(text: &str) -> Event {
        Event::committed(
            6,
            "2026-01-01T00:00:00Z",
            EventPayload::ModelDelta {
                req_id: "req_1".into(),
                reasoning: None,
                text: Some(text.to_owned()),
                tool_call_delta: None,
            },
        )
    }

    /// A stream a writer writes to that reads back as one log of what it said.
    #[derive(Clone, Debug, Default)]
    struct Shared(Arc<Mutex<Vec<u8>>>);

    impl Write for Shared {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0
                .lock()
                .expect("the log is not poisoned")
                .extend_from_slice(bytes);
            Ok(bytes.len())
        }

        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    /// The same log, written slowly: a frontend that is behind when a run
    /// reaches its answer.
    #[derive(Clone, Debug)]
    struct Slow(Shared, Duration);

    impl Write for Slow {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            std::thread::sleep(self.1);
            self.0.write(bytes)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            self.0.flush()
        }
    }

    fn started() -> Event {
        Event::committed(
            5,
            "2026-01-01T00:00:00Z",
            EventPayload::ToolStarted {
                call_id: "call_1".into(),
                description: "Print a line".to_owned(),
                command: "echo hi from bash".to_owned(),
                timeout_s: 30,
                shell: None,
            },
        )
    }

    fn printed(text: &str) -> Event {
        Event::committed(
            5,
            "2026-01-01T00:00:00Z",
            EventPayload::ToolFinished {
                call_id: "call_1".into(),
                exit_code: Some(0),
                signal: None,
                timed_out: false,
                interrupted: false,
                shell_reset: false,
                cwd: None,
                duration_ms: 1,
                output_inline: text.to_owned(),
                output_path: None,
                output_bytes: text.len() as u64,
                output_lines: 1,
                binary: false,
            },
        )
    }

    /// A streamed reply is the model's own text, drawn where the answer goes as
    /// each piece arrives, and it is still one line when it ends.
    #[test]
    fn a_streamed_reply_is_drawn_piece_by_piece() {
        let mut writer = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Output,
        });
        writer.event(&delta("hello"));
        assert_eq!(
            writer.answer,
            b"hello".to_vec(),
            "the piece is written as it arrives, with no line break of its own"
        );
        writer.event(&delta(" world"));
        writer.break_line();
        assert_eq!(writer.answer, b"hello world\n".to_vec());
    }

    /// The turn's end hands over the same text the stream already carried. Drawn
    /// again it would read as the model saying everything twice, so what is left
    /// to draw is the end of the line.
    #[test]
    fn an_answer_already_streamed_is_not_drawn_twice() {
        let mut writer = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Output,
        });
        writer.event(&delta("hello"));
        writer.answer("hello");
        assert_eq!(writer.answer, b"hello\n".to_vec());
    }

    /// `--no-stream` fetches the whole reply, so its delta is the answer arriving
    /// in one piece behind the turn, not a line being written: nothing is drawn
    /// twice, and nothing is drawn early.
    #[test]
    fn a_run_without_streaming_draws_no_delta() {
        let mut writer = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Output,
        });
        writer.stream = false;
        writer.event(&delta("hello"));
        assert!(
            writer.answer.is_empty(),
            "the reply is not drawn as it arrives"
        );
        writer.answer("hello");
        assert_eq!(writer.answer, b"hello\n".to_vec());
    }

    /// `--no-stream` is the run that never sent a piece, so its answer is the
    /// whole of what the turn said, written once.
    #[test]
    fn an_answer_that_was_not_streamed_is_drawn_whole() {
        let mut writer = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Output,
        });
        writer.answer("hello there\nsecond line");
        assert_eq!(writer.answer, b"hello there\nsecond line\n".to_vec());
    }

    /// The log is the record: a delta is one line of json like any other event,
    /// and none of it belongs in the answer stream a script is reading.
    #[test]
    fn a_log_keeps_its_delta_and_the_answer_stream_stays_empty() {
        let mut writer = writer(Mode::Jsonl);
        writer.event(&delta("hello"));
        assert!(writer.answer.is_empty(), "a log has no answer to draw");
        let line = String::from_utf8(writer.out).expect("the log is text");
        assert_eq!(
            serde_json::from_str::<Event>(line.trim())
                .expect("the line is an event")
                .payload,
            delta("hello").payload
        );
    }

    /// The answer is the last line of a run, and queued progress is drawn by
    /// another thread: printing it directly would put it inside the block of the
    /// command that produced it whenever that stream was behind.
    #[test]
    fn an_answer_is_drawn_after_the_output_queued_before_it() {
        let log = Shared::default();
        let writer = Writer {
            mode: Mode::Human {
                quiet: false,
                commands: CommandLevel::Output,
            },
            stream: true,
            context: context(),
            out_ink: Ink::of(Palette::none()),
            err_ink: Ink::of(Palette::none()),
            out: Slow(log.clone(), Duration::from_millis(20)),
            err: log.clone(),
            answer: log.clone(),
            open: false,
            offered: None,
        };
        let (jobs, queue) = channel();
        jobs.send(Job::Event(Box::new(printed("what the command said"))))
            .expect("the queue takes the block");
        jobs.send(Job::Answer("what the model said".to_owned()))
            .expect("the queue takes the answer");
        let behind = AtomicUsize::new(0);
        let drawing = std::thread::spawn(move || writer.run(queue, &behind));
        drop(jobs);
        drawing.join().expect("the writer finishes");

        let written = String::from_utf8(log.0.lock().expect("the log is not poisoned").clone())
            .expect("the prose is utf-8");
        let block = written
            .find("what the command said")
            .unwrap_or_else(|| panic!("the block was not drawn: {written:?}"));
        let answer = written
            .find("what the model said")
            .unwrap_or_else(|| panic!("the answer was not drawn: {written:?}"));
        assert!(block < answer, "the answer came first: {written:?}");
        assert!(written.ends_with("what the model said\n"), "{written:?}");
    }

    fn said(writer: &Writer<Vec<u8>, Vec<u8>, Vec<u8>>) -> String {
        String::from_utf8(writer.err.clone()).expect("the prose is utf-8")
    }

    fn failed() -> Event {
        Event::committed(
            4,
            "2026-01-01T00:00:00Z",
            EventPayload::ModelError {
                req_id: ReqId::from("req_1"),
                error_kind: ErrorKind::new(ErrorKind::OTHER),
                status: None,
                message: "the model is down".to_owned(),
            },
        )
    }

    fn retry(attempt: u32) -> Event {
        Event::committed(
            7,
            "2026-01-01T00:00:00Z",
            EventPayload::ModelRetry {
                req_id: ReqId::from("req_1"),
                attempt,
                error_kind: ErrorKind::new(ErrorKind::CONNECT),
                status: None,
                retry_in_ms: 500,
            },
        )
    }

    fn output(data: &str) -> Event {
        Event::transient(EventPayload::ToolOutput {
            call_id: "call_1".into(),
            data: data.to_owned(),
        })
    }

    fn finished() -> Event {
        Event::committed(
            3,
            "2026-01-01T00:00:00Z",
            EventPayload::TurnFinished {
                turn_id: TurnId::from("turn_1"),
                reason: TurnReason::Completed,
                stopped_by: None,
            },
        )
    }

    /// The stream a frontend draws has to match the log it draws from, so the
    /// writer takes events in the order the sink handed them over.
    #[test]
    fn events_are_drawn_in_the_order_they_arrived() {
        let mut writer = writer(Mode::Jsonl);
        for event in [output("one\n"), finished(), output("two\n")] {
            writer.event(&event);
        }
        let lines: Vec<&str> = std::str::from_utf8(&writer.out)
            .expect("the log is text")
            .lines()
            .collect();
        assert_eq!(lines.len(), 3, "{lines:?}");
        assert!(lines[0].contains("one"), "{lines:?}");
        assert!(lines[1].contains("turn.finished"), "{lines:?}");
        assert!(lines[2].contains("two"), "{lines:?}");
    }

    /// A frontend that stopped reading costs the stream the output it was behind
    /// on, and never the events the transcript is rebuilt from.
    #[test]
    fn output_may_be_dropped_but_the_record_may_not() {
        assert!(!commits(&output("a line of output")), "output waits");
        assert!(commits(&finished()), "the record was dropped");
    }

    /// A log with a line of prose in it is a log no one can parse, so a failure
    /// and a command a dead process left behind are said on the other stream —
    /// and in words mode, where there is no log, everything still goes there.
    #[test]
    fn the_log_keeps_its_json_and_prose_goes_elsewhere() {
        let mut log = writer(Mode::Jsonl);
        log.event(&failed());
        let lines: Vec<&str> = std::str::from_utf8(&log.out)
            .expect("the log is text")
            .lines()
            .collect();
        assert_eq!(lines.len(), 1, "{lines:?}");
        assert!(
            serde_json::from_str::<Event>(lines[0]).is_ok(),
            "the log is not parseable: {lines:?}"
        );
        assert!(said(&log).contains("the model is down"), "{}", said(&log));

        // Words mode has no log at all, so the same event stays on the stream a
        // person reads instead of being split across two.
        let mut words = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        });
        words.event(&failed());
        assert!(words.err.is_empty(), "words mode split its output");
        assert!(
            String::from_utf8_lossy(&words.out).contains("the model is down"),
            "words mode dropped the failure"
        );
    }

    /// The drop hands the writer a marker so the last of the stream is drawn
    /// before the process exits. A writer that is behind at that moment must not
    /// lose it: waiting is the whole point of the settle.
    #[test]
    fn a_drop_that_finds_the_writer_behind_still_gets_its_flush() {
        let (jobs, queue) = channel();
        let behind = AtomicUsize::new(1);
        let worker = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(20));
            let mut taken = 0;
            for job in queue {
                taken += 1;
                if let Job::Flush(ack) = job {
                    let _ = ack.send(());
                }
            }
            taken
        });
        jobs.send(Job::Event(Box::new(output("last"))))
            .expect("the queue takes one event");
        settle(&jobs, &behind);
        drop(jobs);
        assert_eq!(worker.join().expect("the writer finishes"), 2);
        assert!(
            SETTLE >= Duration::from_millis(50),
            "a settle worth waiting for"
        );
    }

    /// A frontend whose reader stopped must not stop the run.
    ///
    /// The queue is what the turn is not allowed to wait on: a bounded one turns
    /// a stalled reader into a blocked send on the thread driving the turn, and a
    /// blocked thread never reaches the point where it could notice Ctrl+C.
    #[test]
    fn a_reader_that_stopped_never_blocks_the_sender() {
        let (jobs, queue) = channel::<Job>();
        let behind = AtomicUsize::new(0);
        let started = std::time::Instant::now();
        for _ in 0..QUEUE * 4 {
            behind.fetch_add(1, Ordering::Relaxed);
            jobs.send(Job::Event(Box::new(output("a line nobody reads"))))
                .expect("the queue keeps every event it is handed");
        }
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "the sender waited on a reader that stopped"
        );
        assert!(
            behind.load(Ordering::Relaxed) > QUEUE,
            "the backlog is not counted, so nothing would ever be dropped"
        );
        drop(queue);
    }

    /// The block a redirected stream gets: the description, the command under
    /// it, and not one escape — a log or a pipe is read as plain text.
    #[test]
    fn human_output_drops_controls_and_bidi_but_keeps_its_own_style() {
        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Output,
        });
        out.stream = false;
        out.out_ink = Ink::of(Palette::new(Theme::dark(), true, false));
        let hostile = "\u{1b}]0;owned\u{7}\u{202e}";
        out.event(&Event::committed(
            5,
            "2026-01-01T00:00:00Z",
            EventPayload::ToolStarted {
                call_id: "call_1".into(),
                description: format!("Run {hostile}it"),
                command: format!("echo {hostile}it"),
                timeout_s: 30,
                shell: None,
            },
        ));
        out.event(&printed(&format!("{hostile}out\n")));
        let text = String::from_utf8(out.out).expect("the block is text");
        for removed in ["owned", "\u{202e}", "\u{7}"] {
            assert!(!text.contains(removed), "{text:?}");
        }
        assert!(text.contains("Run it"), "{text:?}");
        assert!(text.contains("echo it"), "{text:?}");
        assert!(text.contains("out"), "{text:?}");
        assert!(text.contains('\u{1b}'), "its own styling remains: {text:?}");
    }

    #[test]
    fn streamed_and_final_answers_drop_controls_and_bidi() {
        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        });
        out.event(&delta("stream \u{1b}]0;owned\u{7}\u{202e}ok"));
        let text = String::from_utf8(out.answer).expect("the answer is text");
        assert_eq!(text, "stream ok");

        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        });
        out.answer("final \u{202e}ok \u{1b}[31mred");
        let text = String::from_utf8(out.answer).expect("the answer is text");
        assert_eq!(text, "final ok red\n");
    }

    #[test]
    fn a_piped_run_draws_the_block_with_no_hue() {
        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        });
        out.event(&started());
        out.event(&printed("hi from bash\n"));
        let text = String::from_utf8(out.out).expect("the block is text");
        assert!(!text.contains('\u{1b}'), "{text:?}");
        insta::assert_snapshot!(text);
    }

    /// The same block on a terminal: the accent lands on the `$` and the
    /// command sits with its `>` at metadata, in the roles the surface draws.
    #[test]
    fn a_terminal_run_colours_the_block_in_the_surfaces_roles() {
        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        });
        out.out_ink = Ink::of(Palette::new(
            servo_agent_sdk::palette::Theme::dark(),
            true,
            false,
        ));
        out.event(&started());
        out.event(&printed("hi from bash\n"));
        let text = String::from_utf8(out.out).expect("the block is text");
        insta::assert_snapshot!(text);
    }

    fn failed_command() -> Event {
        Event::committed(
            5,
            "2026-01-01T00:00:00Z",
            EventPayload::ToolFinished {
                call_id: "call_1".into(),
                exit_code: Some(1),
                signal: None,
                timed_out: false,
                interrupted: false,
                shell_reset: false,
                cwd: None,
                duration_ms: 1,
                output_inline: "the reason it died\n".to_owned(),
                output_path: None,
                output_bytes: 19,
                output_lines: 1,
                binary: false,
            },
        )
    }

    /// Output is opt-in, but a failure's output is the failure: it is shown at
    /// every level, under the command it came from.
    #[test]
    fn a_failure_shows_its_output_at_the_default_level() {
        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        });
        out.event(&started());
        out.event(&failed_command());
        let text = String::from_utf8(out.out).expect("the block is text");
        assert!(text.contains("    the reason it died"), "{text:?}");
        assert!(text.contains("! exit 1"), "{text:?}");
    }

    /// The block as a stream with no colour in it gets it, line by line.
    fn rendered(prefix: &str, lines: &str) -> String {
        let ink = Ink::of(Palette::none());
        lines
            .lines()
            .map(|line| ink.line(Role::Dim, prefix, line) + "\n")
            .collect()
    }

    #[test]
    fn a_line_keeps_its_prefix_and_its_trailing_newline_is_not_doubled() {
        assert_eq!(rendered("> ", "one\ntwo\n"), "> one\n> two\n");
    }

    #[test]
    fn a_blank_line_of_output_keeps_a_bare_prefix() {
        assert_eq!(rendered("> ", "one\n\ntwo"), "> one\n>\n> two\n");
    }

    #[test]
    fn a_call_that_worked_gets_no_status_line() {
        assert_eq!(failure_line(Some(0), None, false, false), None);
    }

    #[test]
    fn a_failed_call_says_how_it_failed() {
        assert_eq!(
            failure_line(Some(3), None, false, false).as_deref(),
            Some("! exit 3")
        );
        assert_eq!(
            failure_line(None, Some(9), false, false).as_deref(),
            Some("! signal 9")
        );
        assert_eq!(
            failure_line(Some(3), None, true, false).as_deref(),
            Some("! timed out")
        );
        assert_eq!(
            failure_line(Some(3), None, true, true).as_deref(),
            Some("! interrupted")
        );
    }

    #[test]
    fn carriage_returns_do_not_reach_the_terminal() {
        assert_eq!(rendered("> ", "one\r\ntwo\r\n"), "> one\n> two\n");
    }

    /// An `Unverified` record covers a failed process-table read and an exit that
    /// could not be confirmed, so the line may not claim a process is running or
    /// that it was deliberately left alone. It keeps the reason, which names the
    /// check that failed.
    #[test]
    fn an_unverified_record_only_says_the_stop_could_not_be_confirmed() {
        let line = reaped(
            7,
            ReapOutcome::Unverified,
            Some("`ps` could not list the process table"),
            None,
        )
        .expect("unverified is worth a line");
        assert!(line.contains("could not be confirmed stopped"), "{line}");
        assert!(line.contains("may still be running"), "{line}");
        assert!(!line.contains("is running as pid"), "{line}");
        assert!(!line.contains("left alone"), "{line}");
        assert!(
            line.contains("`ps` could not list the process table"),
            "{line}"
        );
    }

    #[test]
    fn a_stopped_record_says_the_command_was_running_and_was_stopped() {
        let line = reaped(7, ReapOutcome::Stopped, None, None).expect("stopped is worth a line");
        assert!(line.contains("was still running"), "{line}");
        assert!(line.contains("was stopped"), "{line}");
    }

    /// An attempt that streamed half a reply and then failed leaves those words on
    /// the screen; the model starts the reply over. What it must not do is run the
    /// second attempt into the first, which reads as one mangled answer that the
    /// run then reports as a success.
    #[test]
    fn a_retried_attempt_does_not_run_into_the_one_it_replaced() {
        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        });
        out.event(&delta("Hel"));
        out.event(&retry(1));
        out.event(&delta("Hello"));
        let answer = String::from_utf8(out.answer.clone()).expect("the reply is text");
        assert_eq!(answer, "Hel\nHello");
        let prose = String::from_utf8(out.out.clone()).expect("the note is text");
        assert!(prose.contains("retry 1"), "{prose:?}");
    }

    /// The diagnostic goes to the other stream, but a terminal is one screen: a
    /// reply still open when the run gives up would swallow the note that says so.
    #[test]
    fn a_failure_after_streaming_ends_the_reply_first() {
        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        });
        out.event(&delta("Hel"));
        out.event(&failed());
        let answer = String::from_utf8(out.answer.clone()).expect("the reply is text");
        assert_eq!(answer, "Hel\n");
    }

    fn responded() -> Event {
        Event::committed(
            8,
            "2026-01-01T00:00:00Z",
            EventPayload::ModelResponse {
                req_id: ReqId::from("req_1"),
                msg_id: MsgId::from("msg_1"),
                reasoning: None,
                text: "Hello again".to_owned(),
                tool_calls: Vec::new(),
                finish_reason: FinishReason::new(FinishReason::STOP),
                usage: Usage::default(),
                latency_ms: 1,
                thought_ms: None,
                raw_blob: BlobRef::new("blob_1"),
                interrupted: false,
            },
        )
    }

    /// One round of a turn is one reply, so the round's end is what puts the next
    /// reply on a line of its own instead of running the two together.
    #[test]
    fn a_finished_round_ends_the_line_it_streamed() {
        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        });
        out.event(&delta("Hello"));
        out.event(&responded());
        out.event(&delta(" again"));
        out.event(&responded());
        let answer = String::from_utf8(out.answer).expect("the reply is text");
        assert_eq!(answer, "Hello\n again\n");
    }

    /// Some providers send a piece with no text in it — the role, or the frame
    /// before a tool call. It is not a line being written, so the answer that
    /// follows it is written whole rather than closed as if one was open.
    #[test]
    fn a_delta_with_no_text_leaves_no_line_open() {
        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        });
        out.event(&delta(""));
        assert!(out.answer.is_empty(), "the empty piece was drawn");
        out.answer("hello");
        assert_eq!(out.answer, b"hello\n".to_vec());
    }

    fn warned() -> Event {
        Event::committed(
            9,
            "2026-01-01T00:00:00Z",
            EventPayload::Warning {
                code: "truncated".to_owned(),
                message: "the reply hit the token limit".to_owned(),
            },
        )
    }

    /// A warning is the run's own note about what it did, not a failure: it is
    /// drawn in the role that reads as a caution and named as a warning.
    #[test]
    fn a_warning_is_drawn_as_a_warning() {
        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        });
        out.event(&warned());
        let text = String::from_utf8(out.out).expect("the note is text");
        assert!(
            text.contains("warning: the reply hit the token limit"),
            "{text:?}"
        );
    }

    fn faulted(plugin: &str, message: &str) -> Event {
        Event::committed(
            11,
            "2026-01-01T00:00:00Z",
            EventPayload::PluginError {
                plugin: plugin.to_owned(),
                point: servo_agent_sdk::HookPoint::ModelRequest,
                message: message.to_owned(),
            },
        )
    }

    /// A hook that faults is turned off for the rest of the session and the turn
    /// goes on, so without a line here a run that lost its budget cap exits 0 with
    /// nothing said. It is any plugin's, since the loop's answer to a fault is the
    /// same for all of them.
    #[test]
    fn a_plugin_that_faulted_is_said_as_a_warning() {
        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        });
        out.event(&faulted("budgeting", "the hook panicked: boom"));
        out.event(&faulted("curfew", "the hook did not answer within 5s"));
        assert_eq!(
            String::from_utf8(out.out).expect("the note is text"),
            "warning: plugin budgeting failed at model_request and is off for the rest of \
             this session: the hook panicked: boom\n\
             warning: plugin curfew failed at model_request and is off for the rest of \
             this session: the hook did not answer within 5s\n"
        );
    }

    /// Quiet drops progress, and a plugin that is no longer watching is not progress.
    #[test]
    fn a_quiet_run_still_says_a_plugin_faulted() {
        let mut out = writer(Mode::Human {
            quiet: true,
            commands: CommandLevel::Command,
        });
        out.event(&faulted("budgeting", "the hook panicked: boom"));
        let text = String::from_utf8(out.out).expect("the note is text");
        assert!(text.contains("plugin budgeting failed"), "{text:?}");
    }

    /// In log mode stdout stays the log, one JSON event a line, and the words go to
    /// stderr beside the other failures a person must not miss.
    #[test]
    fn in_log_mode_a_plugin_fault_is_json_on_stdout_and_words_on_stderr() {
        let mut log = writer(Mode::Jsonl);
        log.event(&faulted("budgeting", "the hook panicked: boom"));

        let stdout = String::from_utf8(log.out.clone()).expect("the log is text");
        let lines: Vec<&str> = stdout.lines().collect();
        assert_eq!(lines.len(), 1, "{lines:?}");
        let parsed: Event = serde_json::from_str(lines[0]).expect("the log stays parseable");
        assert!(matches!(parsed.payload, EventPayload::PluginError { .. }));
        assert_eq!(
            said(&log),
            "warning: plugin budgeting failed at model_request and is off for the rest of \
             this session: the hook panicked: boom\n"
        );
    }

    /// The message is a plugin's own words, which a terminal must not act on.
    #[test]
    fn a_plugin_fault_message_cannot_move_the_cursor() {
        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        });
        out.event(&faulted("budgeting", "boom\u{1b}[2J"));
        let text = String::from_utf8(out.out).expect("the note is text");
        assert!(!text.contains('\u{1b}'), "{text:?}");
        assert!(text.contains("boom"), "{text:?}");
    }

    #[test]
    fn a_refused_command_and_the_policys_answer_are_both_said() {
        let asked = EventPayload::ApprovalRequested {
            approval_id: servo_agent_sdk::ApprovalId::from("apr_1"),
            call_id: "call_1".into(),
            kind: servo_agent_sdk::ESCALATION_KIND.to_owned(),
            detail: servo_agent_sdk::Escalation {
                exit_code: Some(1),
                denials: vec![servo_agent_sdk::Denial::new(
                    "file-write-create",
                    "/opt/\u{1b}[2Ja",
                )],
                grant: None,
            },
        };
        for (decision, expected) in [
            (
                servo_agent_sdk::ApprovalDecision::Deny,
                "not rerun: refused by the approval policy (see `--approve`)",
            ),
            (
                servo_agent_sdk::ApprovalDecision::AllowOnce,
                "rerunning with ",
            ),
        ] {
            let mut out = writer(Mode::Human {
                quiet: false,
                commands: CommandLevel::Command,
            });
            out.event(&Event::committed(1, "2026-01-01T00:00:00Z", asked.clone()));
            out.event(&Event::committed(
                2,
                "2026-01-01T00:00:00Z",
                EventPayload::ApprovalResolved {
                    approval_id: servo_agent_sdk::ApprovalId::from("apr_1"),
                    decision,
                    by: servo_agent_sdk::ApprovalBy::Policy,
                },
            ));
            let text = String::from_utf8(out.out).expect("text");
            assert!(
                text.contains("warning: sandbox denied: file-write-create /opt/a"),
                "{text:?}"
            );
            assert!(text.contains(expected), "{text:?}");
        }
    }

    #[test]
    fn what_was_granted_is_said_even_when_quiet() {
        let mut out = writer(Mode::Human {
            quiet: true,
            commands: CommandLevel::Command,
        });
        out.event(&Event::committed(
            1,
            "2026-01-01T00:00:00Z",
            EventPayload::ApprovalRequested {
                approval_id: servo_agent_sdk::ApprovalId::from("apr_1"),
                call_id: "call_1".into(),
                kind: servo_agent_sdk::ESCALATION_KIND.to_owned(),
                detail: servo_agent_sdk::Escalation {
                    exit_code: Some(1),
                    denials: Vec::new(),
                    grant: Some(servo_agent_sdk::Capabilities {
                        write: vec!["/opt/\u{1b}[2Jout".to_owned()],
                        network: Some(servo_agent_sdk::NetworkGrant::Hosts(vec![
                            "crates.io:443".to_owned(),
                        ])),
                    }),
                },
            },
        ));
        out.event(&Event::committed(
            2,
            "2026-01-01T00:00:00Z",
            EventPayload::ApprovalResolved {
                approval_id: servo_agent_sdk::ApprovalId::from("apr_1"),
                decision: servo_agent_sdk::ApprovalDecision::AllowOnce,
                by: servo_agent_sdk::ApprovalBy::Policy,
            },
        ));

        let text = String::from_utf8(out.out).expect("text");
        assert!(
            text.contains("rerunning with write /opt/out, connect to crates.io:443"),
            "{text:?}"
        );
    }

    fn abandoned() -> Event {
        Event::committed(
            10,
            "2026-01-01T00:00:00Z",
            EventPayload::CommandReaped {
                pid: 4711,
                outcome: ReapOutcome::Stopped,
                reason: None,
                session_id: None,
            },
        )
    }

    /// The workspace may have changed under a resumed turn and every other event
    /// is the turn's own record, so the reaped command is said in words rather
    /// than left for a reader who knows which log line to look for.
    #[test]
    fn a_command_a_dead_process_left_behind_is_said_out_loud() {
        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        });
        out.event(&abandoned());
        let text = String::from_utf8(out.out).expect("the note is text");
        assert!(
            text.contains("warning: a command from the interrupted turn"),
            "{text:?}"
        );
        assert!(text.contains("4711"), "{text:?}");
    }

    fn reaped_event(outcome: ReapOutcome, reason: Option<&str>, session: Option<&str>) -> Event {
        Event::committed(
            10,
            "2026-01-01T00:00:00Z",
            EventPayload::CommandReaped {
                pid: 4711,
                outcome,
                reason: reason.map(str::to_owned),
                session_id: session.map(SessionId::from),
            },
        )
    }

    fn reap_note(event: &Event) -> String {
        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        });
        out.event(event);
        String::from_utf8(out.out).expect("the note is text")
    }

    /// A resume that settled a descendant's command has to say whose it was: the
    /// resumed session's own turn did not start it, and a line that read as the
    /// session's own would send the person looking in the wrong log.
    #[test]
    fn a_descendants_stopped_command_names_the_session_that_left_it() {
        let text = reap_note(&reaped_event(ReapOutcome::Stopped, None, Some("ses_child")));
        assert_eq!(
            text,
            "warning: a command left by session ses_child was still running (pid 4711) and was stopped\n"
        );
    }

    #[test]
    fn a_descendants_unconfirmed_command_names_the_session_and_keeps_the_reason() {
        let text = reap_note(&reaped_event(
            ReapOutcome::Unverified,
            Some("the process table could not be read"),
            Some("ses_child"),
        ));
        assert_eq!(
            text,
            "warning: a command left by session ses_child (pid 4711) could not be confirmed stopped \
             and may still be running: the process table could not be read\n"
        );
    }

    /// The session's own command reads exactly as it did before the record could
    /// name a session, so a log with no `session_id` renders the same lines.
    #[test]
    fn a_sessions_own_command_reads_as_it_always_did() {
        assert_eq!(
            reap_note(&reaped_event(ReapOutcome::Stopped, None, None)),
            "warning: a command from the interrupted turn was still running (pid 4711) and was stopped\n"
        );
        assert_eq!(
            reap_note(&reaped_event(ReapOutcome::Unverified, Some("gone"), None)),
            "warning: a command from the interrupted turn (pid 4711) could not be confirmed stopped \
             and may still be running: gone\n"
        );
    }

    /// A session id comes out of a log file and is printed verbatim, so an id a
    /// hand-edited log filled with a terminal sequence would otherwise reach the
    /// reader's terminal as one: the line is for reading, not for the terminal to
    /// obey.
    #[test]
    fn a_descendants_session_id_cannot_carry_a_terminal_escape() {
        let text = reap_note(&reaped_event(
            ReapOutcome::Stopped,
            None,
            Some("ses_\u{1b}]0;owned\u{7}child"),
        ));
        assert!(!text.contains('\u{1b}'), "{text:?}");
        assert!(!text.contains('\u{7}'), "{text:?}");
        assert_eq!(
            text,
            "warning: a command left by session ses_child was still running (pid 4711) and was stopped\n"
        );
    }

    /// A turn that stopped where the person stopped it produced no answer, and a
    /// run that then exited silently would look like one that finished.
    #[test]
    fn a_turn_stopped_where_the_person_stopped_it_says_so() {
        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        });
        out.event(&finished_early());
        let text = String::from_utf8(out.out).expect("the note is text");
        assert!(text.contains("interrupted"), "{text:?}");
    }

    fn finished_early() -> Event {
        Event::committed(
            11,
            "2026-01-01T00:00:00Z",
            EventPayload::TurnFinished {
                turn_id: TurnId::from("turn_1"),
                reason: TurnReason::Interrupted,
                stopped_by: None,
            },
        )
    }

    /// Quiet mode is the block without the chatter around it: how the retry went,
    /// the status line under a call, and the note that the turn was interrupted
    /// are progress, and progress is what was turned off.
    #[test]
    fn a_quiet_run_drops_the_progress_lines() {
        let mut out = writer(Mode::Human {
            quiet: true,
            commands: CommandLevel::Command,
        });
        out.event(&retry(1));
        out.event(&started());
        out.event(&failed_command());
        out.event(&finished_early());
        let text = String::from_utf8(out.out).expect("the prose is text");
        assert!(text.contains("$ Print a line"), "{text:?}");
        assert!(!text.contains("retry 1"), "{text:?}");
        assert!(!text.contains("the reason it died"), "{text:?}");
        assert!(!text.contains("! exit 1"), "{text:?}");
        assert!(!text.contains("interrupted"), "{text:?}");
    }

    /// A warning and a command a dead process left behind are not progress: they
    /// are the run saying what it did, so quiet mode is not what turns them off.
    #[test]
    fn a_quiet_run_still_says_what_it_did() {
        let mut out = writer(Mode::Human {
            quiet: true,
            commands: CommandLevel::Command,
        });
        out.event(&warned());
        out.event(&abandoned());
        let text = String::from_utf8(out.out).expect("the prose is text");
        assert!(text.contains("the reply hit the token limit"), "{text:?}");
        assert!(text.contains("4711"), "{text:?}");
    }

    /// At `commands = description` the block is the sentence the model wrote
    /// about the call: the command under it is exactly what was not asked for.
    #[test]
    fn a_description_level_block_names_the_call_and_hides_its_command() {
        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Description,
        });
        out.event(&started());
        out.event(&printed("hi from bash\n"));
        let text = String::from_utf8(out.out).expect("the block is text");
        assert!(text.contains("$ Print a line"), "{text:?}");
        assert!(!text.contains("echo hi from bash"), "{text:?}");
        assert!(
            !text.contains("hi from bash\n"),
            "output is opt-in at this level: {text:?}"
        );
    }

    /// A failure's output is the failure at every level, and with no command
    /// drawn above it it sits under the description at the indent that says so.
    #[test]
    fn a_description_level_failure_sits_under_the_sentence_it_belongs_to() {
        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Description,
        });
        out.event(&started());
        out.event(&failed_command());
        let text = String::from_utf8(out.out).expect("the block is text");
        assert!(text.contains("\n  the reason it died\n"), "{text:?}");
        assert!(!text.contains("    the reason it died"), "{text:?}");
        assert!(text.contains("! exit 1"), "{text:?}");
    }

    fn unreachable() -> Event {
        Event::committed(
            12,
            "2026-01-01T00:00:00Z",
            EventPayload::ModelError {
                req_id: ReqId::from("req_1"),
                error_kind: ErrorKind::new(ErrorKind::CONNECT),
                status: None,
                message: "connection refused".to_owned(),
            },
        )
    }

    /// The message names the symptom and nothing the person can act on; the hint
    /// names the config key that decided where the request went.
    #[test]
    fn a_failure_with_a_next_step_prints_the_hint_under_it() {
        let mut out = writer(Mode::Human {
            quiet: false,
            commands: CommandLevel::Command,
        });
        out.event(&unreachable());
        let text = String::from_utf8(out.out).expect("the prose is text");
        let message = text.find("connection refused").expect("the failure line");
        let hint = text.find("providers.test.base_url").expect("the hint");
        assert!(message < hint, "the hint came before the failure: {text:?}");
    }

    /// The sink a run uses: the same queue and the same writer thread the binary
    /// has, so what these tests read is the state it keeps for the run rather
    /// than a stub standing in for it.
    fn sink(mode: Mode, stream: bool) -> StreamSink {
        StreamSink::new(mode, stream, context(), &Theme::dark())
    }

    /// A piece of the reply as the session emits one: unnumbered, because it is
    /// drawn and never part of the record the transcript is rebuilt from.
    fn piece(text: &str) -> Event {
        Event::transient(EventPayload::ModelDelta {
            req_id: "req_1".into(),
            reasoning: None,
            text: Some(text.to_owned()),
            tool_call_delta: None,
        })
    }

    /// A reply drawn as it arrives is already on the screen when the turn ends.
    /// The run asks before it prints the answer again, so this is the whole of
    /// what keeps a streamed reply from being said twice.
    #[test]
    fn a_piece_of_the_answer_tells_the_run_it_was_streamed() {
        let sink = sink(
            Mode::Human {
                quiet: false,
                commands: CommandLevel::Command,
            },
            true,
        );
        assert!(!sink.streamed(), "nothing had been drawn yet");
        sink.write(piece("hello"))
            .expect("a viewer never fails a turn");
        assert!(sink.streamed(), "the piece was not counted as the answer");
        sink.answer("hello".to_owned());
        sink.break_line();
        assert!(sink.streamed(), "closing the line forgot what was drawn");
    }

    /// In log mode the delta is a line of the log and there is no answer stream
    /// it reached, so the run still prints the answer.
    #[test]
    fn a_log_run_never_calls_its_delta_an_answer() {
        let sink = sink(Mode::Jsonl, true);
        sink.write(piece("hello"))
            .expect("a viewer never fails a turn");
        assert!(!sink.streamed(), "a log called its delta an answer");
    }

    /// `--no-stream` fetches the whole reply behind the turn, so no piece was
    /// drawn and the answer is still the run's to print.
    #[test]
    fn a_run_without_streaming_has_its_answer_left_to_print() {
        let sink = sink(
            Mode::Human {
                quiet: false,
                commands: CommandLevel::Command,
            },
            false,
        );
        sink.write(piece("hello"))
            .expect("a viewer never fails a turn");
        assert!(!sink.streamed(), "an unstreamed run called itself streamed");
    }

    /// The sink says what went wrong when it happens, which is what lets the run
    /// exit without saying it a second time.
    #[test]
    fn a_failure_said_when_it_happened_is_not_repeated_at_the_end() {
        let sink = sink(
            Mode::Human {
                quiet: false,
                commands: CommandLevel::Command,
            },
            true,
        );
        assert!(!sink.told(), "nothing had gone wrong yet");
        sink.write(failed()).expect("a viewer never fails a turn");
        assert!(sink.told(), "the run would say the failure twice");
    }
}
