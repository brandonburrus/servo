//! `/compact`: summarize the older context on request.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{FrontendServices, NoticeKind, Result, SessionHandle, SlashCommand, Warning};

use crate::compact::{Trigger, compact};

/// What a person is told after asking to compact: what was done, or why it failed.
pub(crate) async fn report(session: &dyn SessionHandle) -> std::result::Result<String, String> {
    compact(session, Trigger::Manual)
        .await
        .map(|outcome| outcome.describe())
        .map_err(|reason| format!("compaction failed and changed nothing: {reason}"))
}

/// The `/compact` slash command.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Compact;

#[async_trait]
impl SlashCommand for Compact {
    fn name(&self) -> &str {
        "compact"
    }

    fn summary(&self) -> &str {
        "Summarize the older conversation to free the model's context window"
    }

    /// Waiting on the summarizer can take a while, and until it answers nothing has
    /// changed, so dropping the command (which stops the summarizer) is safe.
    fn cancellable(&self) -> bool {
        true
    }

    fn details(&self) -> &str {
        "Replaces everything before the last turn, except pinned messages, with one summary \
         written by the summarizer model. The last turn and the pinned messages stay as they \
         were, and the session log keeps every message. If the summarizer fails nothing is \
         changed, and a configured pre_compaction hook can block the compaction. `context \
         usage` lists the edits."
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        if !args.trim().is_empty() {
            services.print("/compact takes no arguments");
            return Ok(());
        }
        match report(&*session).await {
            Ok(message) => services.notice(NoticeKind::Compaction, &message),
            Err(message) => services.warn(&Warning::new(
                message,
                "check the summarizer or pre_compaction hook named in the reason, then retry \
                 /compact",
            )),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
