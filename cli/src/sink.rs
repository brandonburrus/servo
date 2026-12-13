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

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::time::{Duration, Instant};

use servo_core::EventSink;
use servo_protocol::{Event, EventPayload, ReapOutcome, TurnReason};

use crate::hint;
use crate::style;

/// What the sink does with each event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// One line per event on stdout.
    Jsonl,
    /// Progress on stderr; `quiet` drops everything but problems.
    Human { quiet: bool },
}

/// How many events may be waiting for the writer.
///
/// Deep enough to ride out a frontend that is briefly behind, and bounded so a
/// frontend that never reads cannot grow the process without limit.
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
    /// Everything sent before has been written; say so and stop.
    Flush(SyncSender<()>),
}

/// The process-wide sink.
#[derive(Debug)]
pub(crate) struct StreamSink {
    /// Set once a problem has been shown, so the caller does not repeat it.
    told: AtomicBool,
    jobs: SyncSender<Job>,
}

impl StreamSink {
    pub(crate) fn new(mode: Mode, context: hint::Context) -> Self {
        let (jobs, queue) = sync_channel(QUEUE);
        let writer = Writer::new(mode, context);
        std::thread::Builder::new()
            .name("servo-events".to_owned())
            .spawn(move || writer.run(queue))
            .expect("the event writer thread");
        Self {
            told: AtomicBool::new(false),
            jobs,
        }
    }

    /// Hand the turn's answer to the writer, behind everything already queued.
    ///
    /// The answer is the last line of a run, and queued progress is drawn by the
    /// same writer: printing it here instead would put it inside the block of the
    /// command that produced it whenever the stream was behind.
    pub(crate) fn answer(&self, text: String) {
        let _ = self.jobs.send(Job::Answer(text));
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
        settle(&self.jobs);
    }
}

/// Ask the writer to finish what it has, giving up after `SETTLE`.
///
/// The marker goes in behind whatever is already queued, so it waits for room: a
/// queue filled by the turn's last committed event would otherwise take the drop
/// with it, and the process would exit having drawn everything but the end of its
/// own stream. The wait for the marker to be answered comes out of the same
/// budget, not on top of it.
fn settle(jobs: &SyncSender<Job>) {
    let (ack, settled) = sync_channel(1);
    let deadline = Instant::now() + SETTLE;
    let mut marker = Job::Flush(ack);
    loop {
        match jobs.try_send(marker) {
            Ok(()) => break,
            Err(TrySendError::Full(job)) => {
                if Instant::now() >= deadline {
                    return;
                }
                marker = job;
                std::thread::sleep(Duration::from_millis(5));
            }
            Err(TrySendError::Disconnected(_)) => return,
        }
    }
    let left = deadline.saturating_duration_since(Instant::now());
    let _ = settled.recv_timeout(left);
}

impl EventSink for StreamSink {
    /// A frontend is a viewer, not the record: the store's sink is what can fail
    /// durably, and a closed stdout is the operator's problem, not the session's.
    /// Reporting it here would stop a turn because a pipe went away.
    fn write(&self, event: Event) -> std::io::Result<()> {
        if matches!(&event.payload, EventPayload::ModelError { .. }) {
            self.told.store(true, Ordering::Relaxed);
        }
        if waits_for_room(&event) {
            // Part of the turn's own record: the frontend gets it however far
            // behind it is.
            let _ = self.jobs.send(Job::Event(Box::new(event)));
        } else {
            // A piece of output on its way to a screen. It is worth drawing and not
            // worth waiting for, so a frontend that is behind loses it.
            let _ = self.jobs.try_send(Job::Event(Box::new(event)));
        }
        Ok(())
    }
}

/// Whether an event may hold up the session until the writer has room.
///
/// A committed event is one the transcript is built from, and a stream missing one
/// would disagree with the log. A transient one is output the log keeps in full
/// anyway.
fn waits_for_room(event: &Event) -> bool {
    event.seq.is_some()
}

/// Draws events, on the thread that owns the streams.
///
/// Generic over where the lines go so the rendering can be tested without one.
struct Writer<O: Write, E: Write, A: Write> {
    mode: Mode,
    context: hint::Context,
    out: O,
    err: E,
    answer: A,
}

impl Writer<Box<dyn Write + Send>, Box<dyn Write + Send>, Box<dyn Write + Send>> {
    /// The writer the process uses: the log on stdout, and anything said in words
    /// — a failure, a command a dead process left behind — on stderr, so a reader
    /// parsing the log never has to skip a line of prose. A person's view is
    /// stderr entirely, and the answer alone is what reaches stdout.
    fn new(mode: Mode, context: hint::Context) -> Self {
        let out: Box<dyn Write + Send> = match mode {
            Mode::Jsonl => Box::new(std::io::stdout()),
            Mode::Human { .. } => Box::new(std::io::stderr()),
        };
        Self {
            mode,
            context,
            out,
            err: Box::new(std::io::stderr()),
            answer: Box::new(std::io::stdout()),
        }
    }
}

impl<O: Write, E: Write, A: Write> Writer<O, E, A> {
    /// Write until the sink is dropped, answering a flush when one arrives.
    fn run(mut self, queue: Receiver<Job>) {
        for job in queue {
            match job {
                Job::Event(event) => self.event(&event),
                Job::Answer(text) => self.answer(&text),
                Job::Flush(ack) => {
                    let _ = self.out.flush();
                    let _ = self.answer.flush();
                    let _ = ack.send(());
                }
            }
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
                    EventPayload::ModelError { .. } | EventPayload::CommandReaped { .. }
                ) {
                    self.human(event, false);
                }
            }
            Mode::Human { quiet } => self.human(event, quiet),
        }
    }

    fn answer(&mut self, text: &str) {
        // Drawn only once what was queued before it is out, so the answer lands
        // under the block that produced it and never inside one.
        let _ = self.out.flush();
        let _ = writeln!(self.answer, "{text}");
        let _ = self.answer.flush();
    }

    fn human(&mut self, event: &Event, quiet: bool) {
        // In words mode there is no log to keep clean, so everything a person
        // reads is on stderr; in log mode prose is the only thing that is not
        // JSON, so it goes to stderr and the log stays parseable.
        let out: &mut dyn Write = match self.mode {
            Mode::Jsonl => &mut self.err,
            Mode::Human { .. } => &mut self.out,
        };
        match &event.payload {
            EventPayload::ToolStarted {
                description,
                command,
                ..
            } => {
                if !quiet {
                    // The block opens here so a long command shows what it is
                    // while it runs; `tool.finished` closes it with the output.
                    let _ = writeln!(out, "\n- {description}");
                    for line in command.lines() {
                        write_line(out, "$: ", line);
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
                if !quiet {
                    for line in output_inline.lines() {
                        write_line(out, "> ", line);
                    }
                    if let Some(line) = failure_line(*exit_code, *signal, *timed_out, *interrupted)
                    {
                        let _ = writeln!(out, "{line}");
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
                    let _ = writeln!(
                        out,
                        "retry {attempt} after {} in {retry_in_ms}ms",
                        error_kind.as_str()
                    );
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
                let _ = writeln!(out, "warning: {message}");
            }
            EventPayload::CommandReaped {
                pid,
                outcome,
                reason,
            } => {
                if let Some(line) = reaped(*pid, *outcome, reason.as_deref()) {
                    let _ = writeln!(out, "warning: {line}");
                }
            }
            EventPayload::TurnFinished { reason, .. } => {
                if !quiet && *reason == TurnReason::Interrupted {
                    let _ = writeln!(out, "interrupted");
                }
            }
            _ => {}
        }
    }
}

/// What to say about a command a killed servo left behind: the workspace may
/// have changed under the resumed turn, and nothing else in the log says so.
///
/// `Unverified` is not a claim that a process is running: the executor may have
/// failed to read the process table, found the recorded leader gone, or been
/// unable to confirm an exit after a signal. The line says only what the record
/// supports, and the reason names the check that failed.
fn reaped(pid: u32, outcome: ReapOutcome, reason: Option<&str>) -> Option<String> {
    match outcome {
        ReapOutcome::Stopped => Some(format!(
            "a command from the interrupted turn was still running (pid {pid}) and was stopped"
        )),
        ReapOutcome::Unverified => Some(format!(
            "a command from the interrupted turn (pid {pid}) could not be confirmed stopped \
             and may still be running: {}",
            reason.unwrap_or("no reason given")
        )),
    }
}

/// One prefixed line. An empty line keeps a bare prefix, so a blank line of
/// output still reads as part of the block.
fn write_line(out: &mut dyn Write, prefix: &str, line: &str) {
    let line = line.trim_end_matches('\r');
    if line.is_empty() {
        let _ = writeln!(out, "{}", prefix.trim_end());
    } else {
        let _ = writeln!(out, "{prefix}{line}");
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
        Job, Mode, QUEUE, SETTLE, Writer, failure_line, reaped, settle, waits_for_room, write_line,
    };
    use crate::hint;
    use servo_protocol::{ErrorKind, Event, EventPayload, ReapOutcome, ReqId, TurnId, TurnReason};
    use std::io::Write;
    use std::sync::mpsc::sync_channel;
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    fn context() -> hint::Context {
        hint::Context {
            provider: "test".to_owned(),
            api: "chat".to_owned(),
            base_url: String::new(),
            api_key_env: "TEST_KEY".to_owned(),
        }
    }

    fn writer(mode: Mode) -> Writer<Vec<u8>, Vec<u8>, Vec<u8>> {
        Writer {
            mode,
            context: context(),
            out: Vec::new(),
            err: Vec::new(),
            answer: Vec::new(),
        }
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

    /// The answer is the last line of a run, and queued progress is drawn by
    /// another thread: printing it directly would put it inside the block of the
    /// command that produced it whenever that stream was behind.
    #[test]
    fn an_answer_is_drawn_after_the_output_queued_before_it() {
        let log = Shared::default();
        let writer = Writer {
            mode: Mode::Human { quiet: false },
            context: context(),
            out: Slow(log.clone(), Duration::from_millis(20)),
            err: log.clone(),
            answer: log.clone(),
        };
        let (jobs, queue) = sync_channel(QUEUE);
        jobs.send(Job::Event(Box::new(printed("what the command said"))))
            .expect("the queue takes the block");
        jobs.send(Job::Answer("what the model said".to_owned()))
            .expect("the queue takes the answer");
        let drawing = std::thread::spawn(move || writer.run(queue));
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
        assert!(!waits_for_room(&output("a line of output")), "output waits");
        assert!(waits_for_room(&finished()), "the record was dropped");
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
        let mut words = writer(Mode::Human { quiet: false });
        words.event(&failed());
        assert!(words.err.is_empty(), "words mode split its output");
        assert!(
            String::from_utf8_lossy(&words.out).contains("the model is down"),
            "words mode dropped the failure"
        );
    }

    /// The drop hands the writer a marker so the last of the stream is drawn
    /// before the process exits. A queue full at that moment must not take it:
    /// waiting is the whole point of the settle.
    #[test]
    fn a_drop_that_finds_a_full_queue_still_gets_its_flush() {
        let (jobs, queue) = sync_channel(1);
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
        settle(&jobs);
        drop(jobs);
        assert_eq!(worker.join().expect("the writer finishes"), 2);
        assert!(
            SETTLE >= Duration::from_millis(50),
            "a settle worth waiting for"
        );
    }

    fn rendered(prefix: &str, lines: &str) -> String {
        let mut out = Vec::new();
        for line in lines.lines() {
            write_line(&mut out, prefix, line);
        }
        String::from_utf8(out).expect("utf-8")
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
        let line = reaped(7, ReapOutcome::Stopped, None).expect("stopped is worth a line");
        assert!(line.contains("was still running"), "{line}");
        assert!(line.contains("was stopped"), "{line}");
    }
}
