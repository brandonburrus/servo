//! `/btw`: ask the model one question about the conversation so far.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{FrontendServices, NoticeKind, Result, SessionHandle, SlashCommand};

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

    fn usage(&self) -> &str {
        "<question>"
    }

    /// The box leaves the screen as it was, which a line echoed into the
    /// conversation would not.
    fn echoed(&self) -> bool {
        false
    }

    fn details(&self) -> &str {
        "Asks the model a side question about the conversation so far.\n\n\
         - The answer shows in a box that closes with a key\n\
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
        if question.is_empty() {
            services.notice(
                NoticeKind::Feedback,
                "/btw needs a question: /btw <question>",
            );
            return Ok(());
        }
        let fork = session.ephemeral_fork().await?;
        let title = format!("/btw {}", question.lines().next().unwrap_or_default());
        let framed = format!("{FRAME}{question}");
        // The fork moves into the reply so that closing the box, which drops the
        // reply, drops the last handle on it and stops its work.
        services
            .aside(&title, Box::pin(async move { fork.ask(&framed).await }))
            .await
    }
}

#[cfg(test)]
mod tests;
