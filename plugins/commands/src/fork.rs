use std::path::PathBuf;
use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    Error, ForkOpts, FrontendServices, NoticeKind, Result, SessionHandle, SlashCommand,
    StoredSession, SwitchTo, TurnReason,
};

use crate::turn::running;

/// `/fork`: this session copied up to a finished turn, as a session of its own.
pub(super) struct Fork;

#[async_trait]
impl SlashCommand for Fork {
    fn name(&self) -> &str {
        "fork"
    }

    fn summary(&self) -> &str {
        "Copy this session up to a finished turn into a new one and switch to it"
    }

    fn usage(&self) -> &str {
        "[turn]"
    }

    fn details(&self) -> &str {
        "Copies this session up to a finished turn and switches to the copy.\n\n\
         - With no argument, the copy ends on the latest finished turn\n\
         - With a number, on that turn, counting from 1\n\
         - A change made after that turn and before the next message comes along, such as a model switch or a compaction\n\
         - This session is unchanged, and `/resume` with its id returns to it\n\
         - Refused while a turn is running that the switch would end"
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let turn = match args.trim() {
            "" => None,
            text => match text.parse::<u32>() {
                Ok(turn) if turn > 0 => Some(turn),
                _ => {
                    services.notice(NoticeKind::Feedback,
                        "/fork takes a turn counted from 1, or nothing for the latest finished turn",
                    );
                    return Ok(());
                }
            },
        };
        // Switching to the fork closes a session that cannot go on by itself, and closing it
        // mid-turn would interrupt the turn; the person decides that with Esc.
        let ends = session.activity().surfaces.is_none();
        if ends && running(&*session).await {
            services.notice(
                NoticeKind::Feedback,
                "This session is running a turn; interrupt it with Esc, then fork",
            );
            return Ok(());
        }
        // A session that has not finished a turn may not be stored yet, and the
        // store would answer that it has no such session, which is true and no
        // help: this says what the person can do about it.
        let finished = session
            .snapshot()
            .await?
            .turns
            .iter()
            .any(|turn| turn.reason.is_some());
        if !finished {
            services.notice(
                NoticeKind::Feedback,
                "This session has no finished turn to fork",
            );
            return Ok(());
        }

        // Read before anything is made: a working directory that is gone would fail
        // the resume after the fork is stored, and the fork would be left with
        // nothing said about it.
        here()?;
        let source = session.id();
        let opts = ForkOpts::new(source.to_string());
        let opts = match turn {
            Some(turn) => opts.at(turn),
            None => opts,
        };
        let manager = services.sessions();
        let forked = manager.fork(opts).await?;
        let said = format!(
            "Forked {source} at turn {}{} into {}",
            forked.from.turn,
            ended(forked.reason),
            forked.id
        );
        let to = SwitchTo::Stored(StoredSession::new(forked.id.to_string()));
        match services.switch_to(to).await {
            Ok(_) => {
                services.notice(
                    NoticeKind::Feedback,
                    &format!("{said}; /resume {source} goes back to the source"),
                );
                Ok(())
            }
            // The fork is stored whatever happened to the resume, so it is named
            // rather than lost behind the error.
            Err(error) => {
                services.notice(
                    NoticeKind::Feedback,
                    &format!("{said}, but it could not be opened: {error}"),
                );
                Ok(())
            }
        }
    }
}

/// How a turn that did not simply complete ended, for the line that names it.
fn ended(reason: TurnReason) -> &'static str {
    match reason {
        TurnReason::Completed => "",
        TurnReason::Interrupted => " (interrupted)",
        TurnReason::Error => " (ended in an error)",
        TurnReason::Stopped => " (stopped by a plugin)",
        _ => "",
    }
}

/// The directory a session is opened in, which is the one the process runs in.
fn here() -> Result<PathBuf> {
    std::env::current_dir()
        .map_err(|error| Error::Other(format!("the working directory is unreadable: {error}")))
}

#[cfg(test)]
mod tests;
