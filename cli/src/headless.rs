//! The surface a build has when it links no terminal frontend.
//!
//! `servo run` is not this one. `run` is a command line with flags — a JSONL event
//! stream, `--no-stream`, the exit status the evals read — and those belong to the
//! caller rather than to a frontend. This is the same idea with nothing to
//! configure: open a session through the manager, send the task it was started
//! with, print the answer, and close.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::TurnReason;
use servo_agent_sdk::signals::SignalWatcher;
use servo_agent_sdk::{
    CreateOpts, EndReason, Error, Frontend, FrontendHost, FrontendStart, Opened, Placed, Result,
    ResumeOpts, ResumeTarget, SessionHandle, Sessions,
};
use tokio::task::JoinHandle;

use crate::manager;
use crate::run;
use crate::style;

/// The one fix every failure that left the log short carries.
const UNWRITABLE: &str = "check that the session directory is writable, then run it again";

/// The non-interactive frontend.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Headless;

#[async_trait]
impl Frontend for Headless {
    fn id(&self) -> &str {
        "headless"
    }

    async fn run(&self, host: FrontendHost, start: FrontendStart) -> Result<u8> {
        let manager = host.sessions();
        let control = host.control();
        let here = here()?;
        let opened = open(manager.as_ref(), &start, &here).await?;
        for warning in &opened.warnings {
            eprintln!("{}", style::stderr(format_args!("warning: {warning}")));
        }
        let session = Arc::clone(&opened.session);
        let id = session.id();
        let Some(task) = start.task.as_deref() else {
            // Nothing to run, but the session is open and its log is what a resume
            // would find, so it is named rather than left as a directory.
            // Reported the way a close after a turn is: the session is open, so a
            // close that failed is this run's failure rather than the process's.
            if let Err(error) = manager
                .close(Arc::clone(&session), EndReason::Completed)
                .await
            {
                eprintln!(
                    "{}",
                    style::error(format_args!("the session could not be closed: {error}"))
                );
                eprintln!("{}", style::hint(UNWRITABLE));
                return Ok(1);
            }
            eprintln!("{}", style::resume(&id));
            return Ok(0);
        };
        // Where the session belongs is settled before its first prompt: with
        // `worktree.auto` set, that can be a replacement in a worktree of its own.
        let placed = match &control {
            Some(control) => control.before_first_send(&session).await,
            None => Ok(Placed::Kept { note: None }),
        };
        let session = match placed {
            Ok(Placed::Kept { note }) => {
                if let Some(note) = note {
                    eprintln!("{}", style::stderr(note));
                }
                session
            }
            Ok(Placed::Moved { opened, note }) => {
                for warning in &opened.warnings {
                    eprintln!("{}", style::stderr(format_args!("warning: {warning}")));
                }
                eprintln!("{}", style::stderr(note));
                // The session it replaces never sent a prompt, so closing it
                // commits nothing and leaves no log behind.
                if let Err(error) = manager.close(session, EndReason::Completed).await {
                    unclosed(&error);
                }
                opened.session
            }
            Err(error) => {
                if let Err(error) = manager.close(Arc::clone(&session), EndReason::Error).await {
                    unclosed(&error);
                }
                eprintln!(
                    "{}",
                    style::error(format_args!("the session could not be placed: {error}"))
                );
                return Ok(1);
            }
            Ok(_) => {
                if let Err(error) = manager.close(session, EndReason::Error).await {
                    unclosed(&error);
                }
                eprintln!(
                    "{}",
                    style::error(format_args!(
                        "the session was placed in an unrecognized way"
                    ))
                );
                return Ok(1);
            }
        };
        let id = session.id();
        // What the log held before the turn: a resume can carry the failures of
        // the run that ended, and printing those again would blame this one.
        let before = failures(&session).await;
        // Warnings too, and for a reason of their own: a turn that fails without a
        // `model.error` — a reply whose raw bytes could not be written, say — has
        // only a `warning` to say what went wrong, and a frontend that never reads
        // one leaves a caller with an exit code and nothing else.
        let warned = warnings(&session).await.len();
        if let Err(error) = session.send(servo_agent_sdk::Input::new(task)).await {
            // The session is open and its log is what a resume reads, so a turn
            // that could not be sent is this run's failure rather than the
            // process's: it is closed and named instead of raised, which would
            // read as a session that never started and point at the configuration.
            let closed = manager.close(Arc::clone(&session), EndReason::Error).await;
            if let Err(error) = closed {
                unclosed(&error);
            }
            eprintln!(
                "{}",
                style::error(format_args!("the turn could not be sent: {error}"))
            );
            eprintln!("{}", style::resume(&id));
            return Ok(1);
        }
        // A turn nothing can stop runs until the process is killed, which is not
        // what a termination signal means anywhere else in this build.
        // Watched until the session is closed, not just until the turn ends:
        // closing stops the children's turns too, and that is where a second
        // signal is most likely to be needed.
        let watcher = watch_interrupt(Arc::clone(&session));
        let outcome = session.wait_idle().await;
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                // The session was open and the turn was sent, so a wait that
                // failed is this run's failure and not a failure to start one: an
                // error out of here would be read as a session that never started
                // and pointed at the configuration, when what ended was the turn.
                // The log says why as well, so it is read out the same way.
                let closed = manager.close(Arc::clone(&session), EndReason::Error).await;
                if let Err(error) = closed {
                    unclosed(&error);
                }
                watcher.abort();
                eprintln!(
                    "{}",
                    style::error(format_args!(
                        "the session ended without answering the turn: {error}"
                    ))
                );
                for error in messages(&session).await.into_iter().skip(before) {
                    eprintln!("{}", style::error(&error));
                }
                for warning in warnings(&session).await.into_iter().skip(warned) {
                    eprintln!("{}", style::stderr(format_args!("warning: {warning}")));
                }
                return Ok(1);
            }
        };
        // Attempted before the close and reported after it: a reader that stopped
        // reading holds the answer's thread on stdout, so the failure comes back
        // here instead of being printed — printed there, it would go into the same
        // full pipe and the close would never be reached. The answer is owed the
        // close, not the other way round.
        let unwritten = write_answer(&outcome.text).await;
        // The turn decides how the session is closed and what the build exits
        // with: a session closed `Completed` over a failed turn tells its
        // `session.end` hooks and the next resume that nothing went wrong.
        let closed = manager
            .close(Arc::clone(&session), end_reason(outcome.reason))
            .await;
        watcher.abort();
        if let Some(unwritten) = unwritten {
            eprintln!("{}", style::stderr(format_args!("warning: {unwritten}")));
        }
        // A provider failure ends the turn `Error` and says why only in the log, so
        // one-shot output that stopped at the exit code would leave a caller with
        // nothing to read. Printed before the resume line, which stays last.
        if outcome.reason == TurnReason::Error {
            for error in messages(&session).await.into_iter().skip(before) {
                eprintln!("{}", style::error(&error));
            }
        }
        // A budget stop leaves nothing in the log a caller can read as a failure,
        // so the exit code alone would say a limit was hit and not which one. Said
        // before the resume line too, which stays last.
        for line in run::stop_lines(outcome.reason, outcome.stopped_by.as_ref()) {
            eprintln!("{line}");
        }
        for warning in warnings(&session).await.into_iter().skip(warned) {
            eprintln!("{}", style::stderr(format_args!("warning: {warning}")));
        }
        // What the build exits with is `servo run`'s answer for the same turn.
        let code = run::exit_code(outcome.reason, outcome.stopped_by.as_ref());
        // A close that failed left the log without the `session.ended` a resume
        // reads, so this run's record is short. It is a failure of this run, not of
        // the process starting, so it is said and counted rather than raised: an
        // error out of here reads as a run that never happened. It outranks only a
        // clean exit, so an interrupt (3) or a budget stop (4) keeps its own code.
        if let Err(error) = closed {
            unclosed(&error);
            return Ok(code.max(1));
        }
        eprintln!("{}", style::resume(&id));
        Ok(code)
    }
}

/// The failures the log has folded, in the order the model reported them.
async fn failures(session: &Arc<dyn SessionHandle>) -> usize {
    session
        .snapshot()
        .await
        .map(|snapshot| snapshot.model_errors.len())
        .unwrap_or_default()
}

/// The warnings the log has folded, in the order it recorded them.
///
/// A warning the turn added is the only account of a failure that never reached
/// the model, so the ones a resume brought are read out and the new ones printed.
async fn warnings(session: &Arc<dyn SessionHandle>) -> Vec<String> {
    session
        .snapshot()
        .await
        .map(|snapshot| snapshot.warnings)
        .unwrap_or_default()
}

/// The failures the log has folded, in the order the model reported them.
async fn messages(session: &Arc<dyn SessionHandle>) -> Vec<String> {
    session
        .snapshot()
        .await
        .map(|snapshot| snapshot.model_errors)
        .unwrap_or_default()
}

/// How a turn ended, as the session it ended is closed.
fn end_reason(reason: TurnReason) -> EndReason {
    match reason {
        TurnReason::Completed | TurnReason::Stopped => EndReason::Completed,
        TurnReason::Interrupted => EndReason::Interrupted,
        TurnReason::Error => EndReason::Error,
        _ => EndReason::Error,
    }
}

/// What a termination signal means to a turn that is already running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CtrlC {
    /// Ask the turn to stop, so it can finish as interrupted and be closed that
    /// way rather than left open mid-turn.
    Interrupt,
    /// The ask was not enough: leave without waiting for the turn to unwind.
    Exit,
}

/// The first signal is an ask, the second is a decision.
fn on_ctrl_c(seen: &mut bool) -> CtrlC {
    if *seen {
        CtrlC::Exit
    } else {
        *seen = true;
        CtrlC::Interrupt
    }
}

/// Give the first termination signal to the running turn, the way `servo run`
/// does.
///
/// The signal may be the only thing that can stop a process with no frontend to
/// close it, so it is handed to the session rather than left to the default
/// handler.
fn watch_interrupt(session: Arc<dyn SessionHandle>) -> JoinHandle<()> {
    let watcher = SignalWatcher::install();
    tokio::spawn(async move {
        let Some(mut signals) = watcher else {
            return;
        };
        let mut seen = false;
        while signals.recv().await.is_some() {
            match on_ctrl_c(&mut seen) {
                CtrlC::Interrupt => {
                    // Dispatched rather than awaited: the actor answers an
                    // interrupt only while it is between turns, and the wait for
                    // one to land must not stand in front of the second signal.
                    let session = Arc::clone(&session);
                    tokio::spawn(async move {
                        let _ = session.interrupt().await;
                    });
                }
                CtrlC::Exit => std::process::exit(3),
            }
        }
    })
}

/// Open the session the start describes, resuming when it named one.
async fn open(manager: &dyn Sessions, start: &FrontendStart, here: &Path) -> Result<Opened> {
    match &start.resume {
        Some(target) => {
            // A resumed session keeps the model it was opened with unless it is
            // asked for another: `-m` on a resume is an ask like it is on a create.
            // It reaches the manager rather than being set afterwards, because the
            // stored provider is chosen during the resume: a provider that has
            // since been removed or lost its key would fail before a later switch
            // ever ran, and the model asked for is the one to open on.
            let mut opts = ResumeOpts::new(target.clone(), here);
            if let Some(model) = start.model.clone() {
                opts = opts.with_model(model);
            }
            manager
                .resume(opts)
                .await
                .map_err(|error| refused(target, here, error))
        }
        None => {
            let mut opts = CreateOpts::none().with_cwd(here);
            if let Some(model) = start.model.clone() {
                opts = opts.with_model(model);
            }
            manager.create(opts).await
        }
    }
}

/// A resume that found nothing to resume, said the way the target reads.
///
/// Only an absence is rewritten. A session another process holds, or a config that
/// would not load, is the answer the caller needs: calling either of those "no
/// session to resume" would point at the wrong problem.
fn refused(target: &ResumeTarget, here: &Path, error: Error) -> Error {
    let absent = matches!(&error, Error::Invalid(message) if message == manager::NO_SESSION);
    match target {
        ResumeTarget::Latest if absent => {
            Error::Invalid(format!("no session to resume in {}", here.display()))
        }
        _ => error,
    }
}

/// How long the answer is given to reach stdout before the run stops waiting on
/// it.
///
/// Nothing about the answer is worth the run never closing: the session's log is
/// what a resume reads, so a reader that stopped reading costs the output, not the
/// log. The same window a shutdown gives a cancelled command.
const ANSWER_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// The answer, written so a closed stdout is a failed write and not a panic.
///
/// The `print!` macros panic when the pipe they write to is gone, and a run that
/// unwound there would skip the close: no `session.end` hooks, and a log the next
/// resume has to repair, over output nobody is left to read. A closed pipe is the
/// reader's problem, the way the stream sink treats it, so the run carries on to
/// the close and says what could not be written.
///
/// Written on a thread of its own rather than on this runtime's only thread: a
/// pipe whose reader stopped reading fills and blocks the write, and a surface
/// that blocked on it here would be one whose close, whose deadline, and whose
/// ctrl-c watcher are no longer polled. The wait for it is bounded for the same
/// reason: a reader that never drains is given up on, and the run closes the
/// session it has rather than being held by output nobody is reading.
///
/// A thread and not a blocking task: a blocking task is still the runtime's to
/// wait for when the runtime is dropped, so a write stuck on a stalled reader
/// would outlast the run even after the deadline above. A thread the run does not
/// join is the process's, and the process ends it on the way out.
/// A close that failed left the log without the `session.ended` a resume reads,
/// so the record of this run is short. Said rather than raised: the run is
/// already over, and an error out of here reads as one that never started.
fn unclosed(error: &Error) {
    eprintln!(
        "{}",
        style::error(format_args!("the session could not be closed: {error}"))
    );
    eprintln!("{}", style::hint(UNWRITABLE));
}

/// Write the answer to stdout, and say what to tell the caller when it did not.
///
/// Handed back rather than printed here: the caller closes the session before it
/// says anything, and a warning printed from inside this function would be
/// printed first — onto the very pipe the write could not finish through.
async fn write_answer(text: &str) -> Option<String> {
    let answer = text.to_owned();
    let (wrote, writing) = tokio::sync::oneshot::channel();
    let started = std::thread::Builder::new()
        .name("answer".to_owned())
        .spawn(move || {
            let _ = wrote.send(write_answer_blocking(&answer));
        });
    if let Err(error) = started {
        return Some(format!(
            "the answer could not be written to stdout: {error}"
        ));
    }
    match tokio::time::timeout(ANSWER_DEADLINE, writing).await {
        Ok(Ok(Ok(()))) => None,
        Ok(Ok(Err(_)) | Err(_)) => Some("the answer could not be written to stdout".to_owned()),
        // The thread is left where it is, holding stdout until it returns: nothing
        // this run does can take it back, and the session's close does not need it.
        Err(_) => Some("the answer was not written to stdout in time".to_owned()),
    }
}

/// The write itself, which is the part that can block on a reader.
fn write_answer_blocking(text: &str) -> std::io::Result<()> {
    use std::io::Write as _;
    let text = servo_agent_sdk::display_safe(text);
    let mut out = std::io::stdout().lock();
    out.write_all(text.as_bytes())
        .and_then(|()| {
            if text.is_empty() || text.ends_with('\n') {
                Ok(())
            } else {
                out.write_all(b"\n")
            }
        })
        .and_then(|()| out.flush())
}

fn here() -> Result<PathBuf> {
    std::env::current_dir()
        .map_err(|error| Error::Other(format!("the working directory is unreadable: {error}")))
}

#[cfg(test)]
mod tests;
