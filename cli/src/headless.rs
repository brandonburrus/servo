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
    CreateOpts, EndReason, Error, Frontend, FrontendStart, Opened, Result, ResumeTarget,
    SessionManager,
};
use servo_protocol::TurnReason;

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
            manager
                .close(Arc::clone(&session), EndReason::Completed)
                .await?;
            eprintln!("resume with: servo session resume {id}");
            return Ok(0);
        };
        session.send(task).await?;
        let outcome = match session.wait_idle().await {
            Ok(outcome) => outcome,
            Err(error) => {
                let _ = manager.close(Arc::clone(&session), EndReason::Error).await;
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
        manager
            .close(Arc::clone(&session), end_reason(outcome.reason))
            .await?;
        eprintln!("resume with: servo session resume {id}");
        Ok(exit_code(outcome.reason))
    }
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

/// Open the session the start describes, resuming when it named one.
async fn open(manager: &dyn SessionManager, start: &FrontendStart, here: &Path) -> Result<Opened> {
    match &start.resume {
        Some(target) => {
            let opened = manager
                .resume(target.clone(), here)
                .await
                .map_err(|error| refused(target, here, error))?;
            // A resumed session keeps the model it was opened with unless it is
            // asked for another: `-m` on a resume is an ask like it is on a create,
            // and ignoring it would run the turn on the model it resumed from.
            if let Some(model) = start.model.as_deref()
                && let Err(error) = opened.session.set_model(model).await
            {
                let _ = manager
                    .close(Arc::clone(&opened.session), EndReason::Error)
                    .await;
                return Err(error);
            }
            Ok(opened)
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
