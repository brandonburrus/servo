//! `/compact`: summarize the older context on request.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{FrontendServices, Result, SessionHandle, SlashCommand};

use crate::compact::{Trigger, compact};

/// What a person is told after asking to compact: what was done, or why nothing was.
pub(crate) async fn report(session: &dyn SessionHandle) -> String {
    match compact(session, Trigger::Manual).await {
        Ok(outcome) => outcome.describe(),
        Err(reason) => format!("compaction failed and changed nothing: {reason}"),
    }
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
            services.print("`/compact` takes no arguments");
            return Ok(());
        }
        services.print(&report(&*session).await);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compact::fake::{Fake, Summarizer, conversation};

    #[tokio::test]
    async fn a_compaction_reports_what_it_replaced() {
        let session = Fake::new(conversation(), Summarizer::Answers("so far".to_owned()));
        let text = report(&*session).await;
        assert!(text.starts_with("compacted 4 messages"), "{text}");
    }

    #[tokio::test]
    async fn a_failure_says_so_and_that_nothing_changed() {
        let session = Fake::new(conversation(), Summarizer::Fails("no route".to_owned()));
        let text = report(&*session).await;
        assert!(
            text.contains("changed nothing") && text.contains("no route"),
            "{text}"
        );
        assert!(session.edits.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_session_with_nothing_older_says_there_is_nothing_to_compact() {
        let mut info = conversation();
        info.entries.truncate(2);
        let session = Fake::new(info, Summarizer::Answers("x".to_owned()));
        assert!(report(&*session).await.contains("nothing to compact"));
    }

    #[tokio::test]
    async fn a_blocked_compaction_reports_the_block_reason_as_such() {
        let mut session = Fake::new(conversation(), Summarizer::Answers("so far".to_owned()));
        std::sync::Arc::get_mut(&mut session).unwrap().pre_verdict =
            servo_agent_sdk::HookOutcome::Block {
                reason: "freeze window".to_owned(),
            };

        let text = report(&*session).await;

        assert!(text.contains("freeze window"), "{text}");
        assert!(text.contains("blocked"), "{text}");
        assert!(!text.contains("failed"), "{text}");
        assert!(session.specs.lock().unwrap().is_empty());
        assert!(session.edits.lock().unwrap().is_empty());
    }

    #[test]
    fn the_command_can_be_cancelled_while_it_waits_for_the_summarizer() {
        assert!(Compact.cancellable());
    }

    #[test]
    fn the_command_is_named_compact_and_takes_no_arguments() {
        assert_eq!(Compact.name(), "compact");
        assert_eq!(Compact.usage(), "");
        assert!(!Compact.summary().is_empty() && !Compact.details().is_empty());
    }
}
