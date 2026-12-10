//! Where the process sends the events a session emits.
//!
//! `--events jsonl` writes each event to stdout as one JSON line, which is what
//! the evals read; otherwise a person gets a short progress line per interesting
//! event on stderr, and the answer alone on stdout. A tool call reads as a block
//! of its own: the description, the command, and what it printed.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

use servo_core::EventSink;
use servo_protocol::{Event, EventPayload, ReapOutcome, TurnReason};

use crate::hint;

/// What the sink does with each event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// One line per event on stdout.
    Jsonl,
    /// Progress on stderr; `quiet` drops everything but problems.
    Human { quiet: bool },
}

/// The process-wide sink.
#[derive(Debug)]
pub(crate) struct StreamSink {
    mode: Mode,
    /// What a model failure's hint is written against.
    context: hint::Context,
    /// Set once a problem has been shown, so the caller does not repeat it.
    told: AtomicBool,
}

impl StreamSink {
    pub(crate) fn new(mode: Mode, context: hint::Context) -> Self {
        Self {
            mode,
            context,
            told: AtomicBool::new(false),
        }
    }

    /// Whether the sink has already told the person what went wrong.
    pub(crate) fn told(&self) -> bool {
        self.told.load(Ordering::Relaxed)
    }
}

impl EventSink for StreamSink {
    /// A frontend is a viewer, not the record: the store's sink is what can fail
    /// durably, and a closed stdout is the operator's problem, not the session's.
    /// Reporting it here would stop a turn because a pipe went away.
    fn write(&self, event: Event) -> std::io::Result<()> {
        match self.mode {
            Mode::Jsonl => {
                if let Ok(line) = serde_json::to_string(&event) {
                    let mut stdout = std::io::stdout().lock();
                    let _ = writeln!(stdout, "{line}");
                }
                // The log goes to stdout; a failure, and a command a dead
                // process left in the workspace, still deserve a line in words.
                if matches!(
                    &event.payload,
                    EventPayload::ModelError { .. } | EventPayload::CommandReaped { .. }
                ) {
                    self.human(&event, false);
                }
            }
            Mode::Human { quiet } => self.human(&event, quiet),
        }
        Ok(())
    }
}

impl StreamSink {
    fn human(&self, event: &Event, quiet: bool) {
        let mut stderr = std::io::stderr().lock();
        match &event.payload {
            EventPayload::ToolStarted {
                description,
                command,
                ..
            } => {
                if !quiet {
                    // The block opens here so a long command shows what it is
                    // while it runs; `tool.finished` closes it with the output.
                    let _ = writeln!(stderr, "\n- {description}");
                    for line in command.lines() {
                        write_line(&mut stderr, "$: ", line);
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
                        write_line(&mut stderr, "> ", line);
                    }
                    if let Some(line) = failure_line(*exit_code, *signal, *timed_out, *interrupted)
                    {
                        let _ = writeln!(stderr, "{line}");
                    }
                    let _ = writeln!(stderr);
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
                        stderr,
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
                self.told.store(true, Ordering::Relaxed);
                let _ = writeln!(stderr, "error: {message}");
                if let Some(hint) = hint::model_error(error_kind.as_str(), *status, &self.context) {
                    let _ = writeln!(stderr, "  hint: {hint}");
                }
            }
            EventPayload::Warning { message, .. } => {
                let _ = writeln!(stderr, "warning: {message}");
            }
            EventPayload::CommandReaped {
                pid,
                outcome,
                reason,
            } => {
                if let Some(line) = reaped(*pid, *outcome, reason.as_deref()) {
                    let _ = writeln!(stderr, "warning: {line}");
                }
            }
            EventPayload::TurnFinished { reason, .. } => {
                if !quiet && *reason == TurnReason::Interrupted {
                    let _ = writeln!(stderr, "interrupted");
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
fn write_line(out: &mut impl Write, prefix: &str, line: &str) {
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
    use super::{failure_line, reaped, write_line};
    use servo_protocol::ReapOutcome;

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
