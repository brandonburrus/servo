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
use servo_plugin_api::{
    CreateOpts, EndReason, Error, Frontend, FrontendStart, Opened, Result, ResumeOpts,
    ResumeTarget, SessionHandle, SessionManager,
};
use servo_protocol::TurnReason;
use tokio::task::JoinHandle;

/// The non-interactive frontend.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Headless;

#[async_trait]
impl Frontend for Headless {
    fn id(&self) -> &str {
        "headless"
    }

    async fn run(&self, manager: Arc<dyn SessionManager>, start: FrontendStart) -> Result<u8> {
        let here = here()?;
        let opened = open(manager.as_ref(), &start, &here).await?;
        for warning in &opened.warnings {
            eprintln!("warning: {warning}");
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
                eprintln!("error: the session could not be closed: {error}");
                eprintln!(
                    "  hint: check that the session directory is writable, then run it again"
                );
                return Ok(1);
            }
            eprintln!("resume with: servo session resume {id}");
            return Ok(0);
        };
        // What the log held before the turn: a resume can carry the failures of
        // the run that ended, and printing those again would blame this one.
        let before = failures(&session).await;
        // Warnings too, and for a reason of their own: a turn that fails without a
        // `model.error` — a reply whose raw bytes could not be written, say — has
        // only a `warning` to say what went wrong, and a frontend that never reads
        // one leaves a caller with an exit code and nothing else.
        let warned = warnings(&session).await.len();
        session.send(task).await?;
        // A turn nothing can stop runs until the process is killed, which is not
        // what Ctrl-C means anywhere else in this build.
        // Watched until the session is closed, not just until the turn ends:
        // closing stops the children's turns too, and that is where a second
        // Ctrl-C is most likely to be needed.
        let watcher = watch_interrupt(Arc::clone(&session));
        let outcome = session.wait_idle().await;
        let outcome = match outcome {
            Ok(outcome) => outcome,
            Err(error) => {
                let _ = manager.close(Arc::clone(&session), EndReason::Error).await;
                watcher.abort();
                return Err(error);
            }
        };
        print!("{}", outcome.text);
        if !outcome.text.is_empty() && !outcome.text.ends_with('\n') {
            println!();
        }
        // The turn decides how the session is closed and what the build exits
        // with: a session closed `Completed` over a failed turn tells its
        // `session.end` hooks and the next resume that nothing went wrong.
        let closed = manager
            .close(Arc::clone(&session), end_reason(outcome.reason))
            .await;
        watcher.abort();
        // A provider failure ends the turn `Error` and says why only in the log, so
        // one-shot output that stopped at the exit code would leave a caller with
        // nothing to read. Printed before the resume line, which stays last.
        if outcome.reason == TurnReason::Error {
            for error in messages(&session).await.into_iter().skip(before) {
                eprintln!("error: {error}");
            }
        }
        for warning in warnings(&session).await.into_iter().skip(warned) {
            eprintln!("warning: {warning}");
        }
        // A close that failed left the log without the `session.ended` a resume
        // reads, so this run's record is short. It is a failure of this run, not of
        // the process starting, so it is said and counted rather than raised: an
        // error out of here reads as a run that never happened.
        if let Err(error) = closed {
            eprintln!("error: the session could not be closed: {error}");
            eprintln!("  hint: check that the session directory is writable, then run it again");
            return Ok(exit_code(outcome.reason).max(1));
        }
        eprintln!("resume with: servo session resume {id}");
        Ok(exit_code(outcome.reason))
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
    }
}

/// What the build exits with, which is `servo run`'s answer for the same reason.
fn exit_code(reason: TurnReason) -> u8 {
    match reason {
        TurnReason::Completed | TurnReason::Stopped => 0,
        TurnReason::Interrupted => 3,
        TurnReason::Error => 1,
    }
}

/// What a Ctrl-C means to a turn that is already running.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CtrlC {
    /// Ask the turn to stop, so it can finish as interrupted and be closed that
    /// way rather than left open mid-turn.
    Interrupt,
    /// The ask was not enough: leave without waiting for the turn to unwind.
    Exit,
}

/// The first Ctrl-C is an ask, the second is a decision.
fn on_ctrl_c(seen: &mut bool) -> CtrlC {
    if *seen {
        CtrlC::Exit
    } else {
        *seen = true;
        CtrlC::Interrupt
    }
}

/// Give Ctrl-C to the running turn, the way `servo run` does.
///
/// The signal may be the only thing that can stop a process with no frontend to
/// close it, so it is handed to the session rather than left to the default
/// handler.
fn watch_interrupt(session: Arc<dyn SessionHandle>) -> JoinHandle<()> {
    tokio::spawn(async move {
        let mut seen = false;
        #[cfg(unix)]
        let mut signals = {
            use tokio::signal::unix::{SignalKind, signal};
            match signal(SignalKind::interrupt()) {
                Ok(signals) => signals,
                Err(_) => return,
            }
        };
        loop {
            #[cfg(unix)]
            let arrived = signals.recv().await.is_some();
            #[cfg(not(unix))]
            let arrived = tokio::signal::ctrl_c().await.is_ok();
            if !arrived {
                return;
            }
            match on_ctrl_c(&mut seen) {
                CtrlC::Interrupt => {
                    // Dispatched rather than awaited: the actor answers an
                    // interrupt only while it is between turns, and the wait for
                    // one to land must not stand in front of the second Ctrl-C.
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
async fn open(manager: &dyn SessionManager, start: &FrontendStart, here: &Path) -> Result<Opened> {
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
fn refused(target: &ResumeTarget, here: &Path, error: Error) -> Error {
    match target {
        ResumeTarget::Latest => Error::Invalid(format!(
            "no session to resume in {}: {error}",
            here.display()
        )),
        ResumeTarget::Id(_) => error,
    }
}

fn here() -> Result<PathBuf> {
    std::env::current_dir()
        .map_err(|error| Error::Other(format!("the working directory is unreadable: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_ctrl_c_interrupts_and_the_second_leaves() {
        let mut seen = false;
        assert_eq!(on_ctrl_c(&mut seen), CtrlC::Interrupt);
        assert_eq!(on_ctrl_c(&mut seen), CtrlC::Exit);
    }

    #[test]
    fn an_interrupted_turn_closes_interrupted_and_exits_three() {
        assert_eq!(end_reason(TurnReason::Interrupted), EndReason::Interrupted);
        assert_eq!(exit_code(TurnReason::Interrupted), 3);
    }
}
