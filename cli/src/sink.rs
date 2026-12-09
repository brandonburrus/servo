//! Where the process sends the events a session emits.
//!
//! `--events jsonl` writes each event to stdout as one JSON line, which is what
//! the evals read; otherwise a person gets a short progress line per interesting
//! event on stderr, and the answer alone on stdout.

use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

use servo_core::EventSink;
use servo_protocol::{Event, EventPayload, TurnReason};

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
    fn write(&self, event: Event) {
        match self.mode {
            Mode::Jsonl => {
                if let Ok(line) = serde_json::to_string(&event) {
                    let mut stdout = std::io::stdout().lock();
                    let _ = writeln!(stdout, "{line}");
                }
                // The log goes to stdout; a failure still deserves to be said
                // once, in words, on stderr.
                if let EventPayload::ModelError { .. } = &event.payload {
                    self.human(&event, false);
                }
            }
            Mode::Human { quiet } => self.human(&event, quiet),
        }
    }
}

impl StreamSink {
    fn human(&self, event: &Event, quiet: bool) {
        let mut stderr = std::io::stderr().lock();
        match &event.payload {
            EventPayload::SessionCreated {
                session_id,
                model,
                cwd,
                ..
            } => {
                if !quiet {
                    let _ = writeln!(stderr, "session {session_id}  model {model}  {cwd}");
                }
            }
            EventPayload::ToolStarted {
                description,
                command,
                ..
            } => {
                if !quiet {
                    let command = command.lines().next().unwrap_or("");
                    let _ = writeln!(stderr, "bash: {description}\n  {command}");
                }
            }
            EventPayload::ToolFinished {
                exit_code,
                signal,
                timed_out,
                duration_ms,
                ..
            } => {
                if !quiet {
                    let status = match (exit_code, signal) {
                        (Some(code), _) => format!("exit={code}"),
                        (None, Some(signal)) => format!("signal={signal}"),
                        (None, None) => "no status".to_owned(),
                    };
                    let timed_out = if *timed_out { " timed out" } else { "" };
                    let _ = writeln!(
                        stderr,
                        "  {status}{timed_out} {}.{:03}s",
                        duration_ms / 1000,
                        duration_ms % 1000
                    );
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
            EventPayload::TurnFinished { reason, .. } => {
                if !quiet && *reason == TurnReason::Interrupted {
                    let _ = writeln!(stderr, "interrupted");
                }
            }
            _ => {}
        }
    }
}
