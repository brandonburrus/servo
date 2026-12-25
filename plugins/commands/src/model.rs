use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{FrontendServices, NoticeKind, Result, SessionHandle, SlashCommand};

use crate::turn::running;

/// `/model`: which model this session asks.
pub(super) struct Model;

#[async_trait]
impl SlashCommand for Model {
    fn name(&self) -> &str {
        "model"
    }

    fn summary(&self) -> &str {
        "Show or change the model this session runs"
    }

    fn usage(&self) -> &str {
        "[provider/model]"
    }

    fn details(&self) -> &str {
        "Shows or switches the provider and model this session asks.\n\n\
         - With no argument, the configured default until a turn has run, then the session's own choice\n\
         - With a name, switches; a name that does not resolve changes nothing\n\
         - Only between turns, so interrupt a running turn first"
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        // A model change is applied between turns, so asking for one mid-turn would
        // wait for that turn with the screen frozen and the keys unrouted. The
        // command says so instead of hanging: the turn can be interrupted with Esc,
        // and the change then goes through.
        if running(&*session).await {
            services.notice(
                NoticeKind::Feedback,
                "This session is running a turn; interrupt it with Esc, then change the model",
            );
            return Ok(());
        }
        let wanted = match args.trim() {
            // Asked for nothing, the command answers rather than prompting: the
            // model in use is a fact about the session, and the one place to read
            // it should not be a menu that changes it. It is the session's answer
            // and not the log's, so a session that has not sent a turn yet — the
            // state every surface opens in — still reports the model it would ask.
            "" => {
                let model = session.model();
                services.done();
                services.notice(
                    NoticeKind::Feedback,
                    &match model.is_empty() {
                        true => "No model is known for this session".to_owned(),
                        false => format!("Model is currently set to {model}"),
                    },
                );
                return Ok(());
            }
            name => name.to_owned(),
        };
        // A model that does not resolve leaves the session on the one it had: the
        // session is the one that decides, so the command asks and reports. The
        // switch can also fail for a reason that has nothing to do with the name,
        // such as the log refusing `model.changed`, so the error is quoted rather
        // than read as a verdict on what was typed.
        match session.set_model(&wanted).await {
            Ok(info) => {
                services.done();
                services.notice(
                    NoticeKind::Feedback,
                    &format!("The model is now {}", info.model),
                );
            }
            Err(error) => {
                services.notice(
                    NoticeKind::Feedback,
                    &format!("The model could not be switched to {wanted}: {error}"),
                );
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
