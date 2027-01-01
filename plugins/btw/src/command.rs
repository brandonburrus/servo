//! `/btw`: ask the model one question about the conversation so far.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, FrontendServices, NoticeKind, Result, SessionHandle, SlashCommand,
};

/// What the fork is told ahead of the question. A constant, so the request is the
/// same every time and what the fork shares with the session stays the cached
/// prefix; the question comes last for the same reason.
const FRAME: &str = "This is a side question, asked while the conversation goes on. Answer it \
from the conversation so far, in one reply. No command can be run for it.\n\nQuestion: ";

/// The `/btw` slash command.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SideQuestion;

#[async_trait]
impl SlashCommand for SideQuestion {
    fn name(&self) -> &str {
        "btw"
    }

    fn summary(&self) -> &str {
        "Ask a side question without adding to the conversation"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Asking a side question")
    }

    fn opens(&self) -> bool {
        true
    }

    fn usage(&self) -> &str {
        "[question]"
    }

    /// The sidebar leaves the conversation as it was, which a line echoed into it
    /// would not.
    fn echoed(&self) -> bool {
        false
    }

    fn details(&self) -> &str {
        "Asks the model a side question about the conversation so far.\n\n\
         - The answer shows in a sidebar, where it can be copied or put in the prompt\n\
         - With no question, opens the last one again\n\
         - It is answered from a copy of the conversation, and no command is run\n\
         - The question and answer are not added to the conversation or the session log\n\
         - Works while a turn is running, from what is committed so far"
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let question = args.trim();
        // The terminal keeps the last question and opens it itself, so this is reached
        // only where there is none.
        if question.is_empty() {
            services.notice(
                NoticeKind::Feedback,
                "No side question yet. Type /btw and your question",
            );
            return Ok(());
        }
        let fork = session.ephemeral_fork().await?;
        let title = format!("/btw {}", question.lines().next().unwrap_or_default());
        let framed = format!("{FRAME}{question}");
        // The fork moves into the reply so that stopping the question, which drops the
        // reply, drops the last handle on it and stops its work.
        services
            .aside(&title, Box::pin(async move { fork.ask(&framed).await }))
            .await
    }
}

#[cfg(test)]
mod tests;
