use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, FrontendServices, NoticeKind, Result, SessionHandle, SlashCommand,
};

/// `/rename`: give this session a name.
pub(super) struct Rename;

#[async_trait]
impl SlashCommand for Rename {
    fn name(&self) -> &str {
        "rename"
    }

    fn summary(&self) -> &str {
        "Give this session a name"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Renaming this session")
    }

    fn usage(&self) -> &str {
        "[name]"
    }

    fn details(&self) -> &str {
        "Names this session for `/sessions` and `servo session ls`.\n\n\
         - Takes the place of the first line of the first message, and survives a resume\n\
         - With no name, the one it has is put in the prompt to change\n\
         - One line, trimmed and cut to 60 characters; naming again replaces it\n\
         - Works while a turn is running\n\
         - A session with no first message yet has no log to name"
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let name = args.trim();
        if name.is_empty() {
            // The name it has is where most new ones start.
            let line = format!("/rename {}", session.title().unwrap_or_default());
            if services.fill_prompt(&line).is_err() {
                services.notice(
                    NoticeKind::Feedback,
                    "/rename takes the name to give this session: /rename <name>",
                );
            }
            return Ok(());
        }
        // A name is a record in the log, not a turn, so it is not held back for
        // the running one: a person names a session while it works.
        match session.rename(name).await {
            Ok(()) => {
                services.done();
                services.notice(
                    NoticeKind::Feedback,
                    &format!("The session is now named {name}"),
                );
            }
            Err(error) => services.notice(
                NoticeKind::Feedback,
                &format!("The session could not be renamed: {error}"),
            ),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
