use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, Error, FrontendServices, NoticeKind, Result, SessionHandle, SessionSurfaces,
    SlashCommand, Warning,
};

/// `/reload`: rebuild config and plugin contributions for later turns.
pub(super) struct Reload;

#[async_trait]
impl SlashCommand for Reload {
    fn name(&self) -> &str {
        "reload"
    }

    fn summary(&self) -> &str {
        "Reload config, plugins, and the system prompt"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Reloading settings and plugins")
    }

    fn details(&self) -> &str {
        "Reads config and plugins again and rebuilds the session for the next turn.\n\n\
         - Rebuilds the system prompt, hooks, commands, provider, executor, and context policy\n\
         - Warns only about weaker containment, ignored settings, or a cleared reasoning effort\n\
         - Refused while a turn or plugin command is running\n\
         - A failed reload keeps everything as it was"
    }

    async fn run(
        &self,
        args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        if !args.trim().is_empty() {
            return Err(Error::Invalid(
                "/reload takes no arguments; reloading is never partial".to_owned(),
            ));
        }
        match session.reload().await {
            Ok(report) => {
                if let Some(surfaces) = services.surfaces() {
                    install_surfaces(services, surfaces.as_ref(), &session);
                }
                services.done();
                services.notice(
                    NoticeKind::Feedback,
                    "Reloaded config, plugins, and the system prompt",
                );
                // The rest of the report's warnings are about the cache and the
                // plugins, which a reload is expected to touch.
                say_warnings(services, &report.attention);
                Ok(())
            }
            Err(error) => Err(Error::Other(format!(
                "reload failed: {error}; the session kept its previous prompt, plugins, \
                 hooks, commands, provider, executor, and policy"
            ))),
        }
    }
}

/// Put what the reloaded session's plugins contribute on the surface, leaving in place
/// whatever the host cannot say.
pub(crate) fn install_surfaces(
    services: &dyn FrontendServices,
    surfaces: &dyn SessionSurfaces,
    session: &Arc<dyn SessionHandle>,
) {
    if let Some(commands) = surfaces.slash_commands(session) {
        services.replace_slash_commands(commands);
    }
    if let Some(adornments) = surfaces.prompt_adornments(session) {
        services.replace_prompt_adornments(adornments);
    }
    if let Some(statuses) = surfaces.statuses(session) {
        services.replace_statuses(statuses);
    }
    if let Some(dictations) = surfaces.dictations(session) {
        services.replace_dictations(dictations);
    }
}

/// What the reload wanted said, as the warnings they are. They are bare text, so
/// printing them as Markdown would show them in the plain voice of a command's output
/// instead of the surface's own.
pub(crate) fn say_warnings(services: &dyn FrontendServices, warnings: &[Warning]) {
    for warning in warnings {
        services.warn(warning);
    }
}

#[cfg(test)]
mod tests;
