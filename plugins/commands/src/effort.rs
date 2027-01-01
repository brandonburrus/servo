use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, Completion, FrontendServices, NoticeKind, ReasoningInfo, Result,
    SessionHandle, SlashCommand,
};

use crate::turn::running;

/// `/effort`: the reasoning effort the next turns ask for.
pub(super) struct Effort;

#[async_trait]
impl SlashCommand for Effort {
    fn name(&self) -> &str {
        "effort"
    }

    fn aliases(&self) -> Vec<&str> {
        vec!["thinking"]
    }

    fn summary(&self) -> &str {
        "Show or change the reasoning effort this session asks for"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Checking the effort").with_argument("Setting effort to {}")
    }

    fn usage(&self) -> &str {
        "[level]"
    }

    fn details(&self) -> &str {
        "Shows or sets the reasoning effort.\n\n\
         - With no argument, the current level and the levels the model supports\n\
         - After a space, the prompt lists the levels the model supports\n\
         - With a level, switches, and remembers it for this provider and model\n\
         - A level the model does not support, or any level on a model that has none, changes nothing\n\
         - When nothing lists the model's levels, any is sent, and a warning says so\n\
         - Only between turns, so interrupt a running turn first"
    }

    async fn completions(
        &self,
        args: &str,
        _services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Vec<Completion> {
        let info = session.reasoning();
        let typed = args.trim().to_lowercase();
        info.supported
            .iter()
            .filter(|level| level.to_lowercase().starts_with(&typed))
            .map(|level| {
                let current = info.effort.as_ref() == Some(level);
                Completion::new(level, if current { "Current" } else { "" })
            })
            .collect()
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let info = session.reasoning();
        let level = args.trim();
        if level.is_empty() {
            services.done();
            services.notice(NoticeKind::Feedback, &reasoning_readout(&info));
            return Ok(());
        }
        if running(&*session).await {
            services.notice(NoticeKind::Feedback,
                "This session is running a turn; interrupt it with Esc, then change the reasoning effort",
            );
            return Ok(());
        }
        match session.set_reasoning(Some(level)).await {
            Ok(info) => {
                services.done();
                services.notice(
                    NoticeKind::Feedback,
                    &match info.effort.as_deref() {
                        Some(effort) => format!("The reasoning effort is now {effort}"),
                        None => "No reasoning effort is set".to_owned(),
                    },
                );
            }
            Err(error) => {
                services.notice(
                    NoticeKind::Feedback,
                    &format!("The reasoning effort could not be set to {level}: {error}"),
                );
            }
        }
        Ok(())
    }
}

/// What `/effort` reports with nothing after it: the effective level and the
/// levels this model supports, or the plain reason there is none to report.
fn reasoning_readout(info: &ReasoningInfo) -> String {
    let mut text = match &info.effort {
        Some(effort) => format!("Reasoning effort is currently set to {effort}"),
        None => "No reasoning effort is set".to_owned(),
    };
    let from = info
        .source
        .as_ref()
        .map(|source| format!(" (from {source})"))
        .unwrap_or_default();
    if info.supported.is_empty() && info.source.is_none() {
        text.push_str(". Nothing lists the levels this model takes, so any level is sent as it is");
    } else if info.supported.is_empty() {
        text.push_str(&format!(". This model has no reasoning levels{from}"));
    } else {
        let levels = info
            .supported
            .iter()
            .map(|level| level.to_string())
            .collect::<Vec<_>>()
            .join(", ");
        text.push_str(&format!(". This model supports: {levels}{from}"));
    }
    text
}

#[cfg(test)]
mod tests;
