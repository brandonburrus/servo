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
        "Try another direction in a copy of this session, in a worktree of its own"
    }

    fn usage(&self) -> &str {
        "[turn] [--here]"
    }

    fn details(&self) -> &str {
        "Copies this session up to a finished turn and switches to the copy.\n\n\
         - With no argument, the copy ends on the latest finished turn\n\
         - With a number, on that turn, counting from 1\n\
         - The copy gets a Git worktree on a branch of its own, with the files as they are now, uncommitted ones too\n\
         - With `--here`, it works in the same folder as this session instead\n\
         - Where no worktree can be made, such as outside a Git repository, it works in the same folder and says why\n\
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
        let Some(asked) = Asked::read(args) else {
            services.notice(NoticeKind::Feedback, USAGE);
            return Ok(());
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
        let opts = ForkOpts::new(source.to_string()).with_here(asked.here);
        let opts = match asked.turn {
            Some(turn) => opts.at(turn),
            None => opts,
        };
        let manager = services.sessions();
        let forked = manager.fork(opts).await?;
        let mut said = format!(
            "Forked {source} at turn {}{} into {}",
            forked.from.turn,
            ended(forked.reason),
            forked.id
        );
        let place = forked.from.workspace.as_ref();
        if let Some((worktree, branch)) =
            place.and_then(|place| place.worktree.as_ref().zip(place.branch.as_ref()))
        {
            said.push_str(&format!(", in {worktree} on branch {branch}"));
        }
        let notes: String = forked
            .notes
            .iter()
            .map(|note| format!("\n{note}"))
            .collect();
        let to = SwitchTo::Stored(StoredSession::new(forked.id.to_string()));
        match services.switch_to(to).await {
            Ok(_) => {
                services.notice(
                    NoticeKind::Feedback,
                    &format!("{said}; /resume {source} goes back to the source{notes}"),
                );
                Ok(())
            }
            // The fork is stored whatever happened to the resume, so it is named
            // rather than lost behind the error.
            Err(error) => {
                services.notice(
                    NoticeKind::Feedback,
                    &format!("{said}, but it could not be opened: {error}{notes}"),
                );
                Ok(())
            }
        }
    }
}

/// What `/fork` says to a line it cannot read.
const USAGE: &str = "/fork takes a turn counted from 1, or nothing for the latest finished turn, \
                     and --here to work in this folder";

/// What a `/fork` line asks for.
#[derive(Default)]
struct Asked {
    turn: Option<u32>,
    here: bool,
}

impl Asked {
    /// Read `args`, or `None` for a line that is not one of `/fork`.
    fn read(args: &str) -> Option<Self> {
        let mut asked = Self::default();
        for word in args.split_whitespace() {
            match word {
                "--here" if !asked.here => asked.here = true,
                turn if asked.turn.is_none() => {
                    asked.turn = Some(turn.parse().ok().filter(|turn| *turn > 0)?);
                }
                _ => return None,
            }
        }
        Some(asked)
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
