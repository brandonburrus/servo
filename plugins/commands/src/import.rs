//! `/import`: brings the person's setup from other coding tools.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, Completion, Error, FrontendServices, IMPORT_TOOLS, NoticeKind, Result,
    SessionHandle, SlashCommand,
};

pub(crate) const NAME: &str = "import";

pub(super) struct Import;

#[async_trait]
impl SlashCommand for Import {
    fn name(&self) -> &str {
        NAME
    }

    fn usage(&self) -> &str {
        "[tool]"
    }

    fn summary(&self) -> &str {
        "Bring your instructions, MCP servers and permission rules from other coding tools"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Bringing your setup")
    }

    fn opens(&self) -> bool {
        true
    }

    fn details(&self) -> &str {
        "Shows what Claude Code, Codex, Cursor, GitHub Copilot, OpenCode and Pi have on this \
         computer, and copies what you tick. Name one of `claude`, `codex`, `cursor`, `copilot`, \
         `opencode` or `pi` to look at that tool only.\n\n\
         - Nothing is written before you press Enter, and the other tools' files never change\n\
         - Commands that run without asking start unticked\n\
         - Keys go to your keychain, not to your config\n\
         - What you already have in Servo stays as it is\n\
         - New sessions have what you bring"
    }

    async fn completions(
        &self,
        args: &str,
        _services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Vec<Completion> {
        let typed = args.trim().to_lowercase();
        IMPORT_TOOLS
            .iter()
            .filter(|(word, _)| word.starts_with(&typed))
            .map(|(word, name)| Completion::new(*word, format!("Bring your setup from {name}")))
            .collect()
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        _session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        let typed = args.trim().to_lowercase();
        let only = match typed.as_str() {
            "" => None,
            word => Some(
                IMPORT_TOOLS
                    .iter()
                    .find(|(known, _)| *known == word)
                    .map(|(known, _)| *known)
                    .ok_or_else(|| {
                        let words: Vec<_> = IMPORT_TOOLS.iter().map(|(word, _)| *word).collect();
                        Error::Invalid(format!(
                            "/import does not know '{word}'; use /import, or name one of {}",
                            words.join(", ")
                        ))
                    })?,
            ),
        };
        if let Some(report) = services.import_setup(only).await? {
            services.notice(NoticeKind::Feedback, &report.text());
            services.done();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
