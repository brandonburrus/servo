use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    CommandActivity, FrontendServices, Result, SessionHandle, SlashCommand,
};

use crate::permissions::{Part, open};

/// `/sandbox`: the part of `/permissions` that says what commands can touch.
pub(super) struct Sandbox;

#[async_trait]
impl SlashCommand for Sandbox {
    fn name(&self) -> &str {
        "sandbox"
    }

    fn summary(&self) -> &str {
        "Look through what commands can change, read, and reach"
    }

    fn activity(&self) -> CommandActivity {
        CommandActivity::new("Opening sandbox rules")
    }

    fn details(&self) -> &str {
        "Opens the Sandbox part of `/permissions`.\n\n\
         - What commands can change and what they cannot read\n\
         - The addresses they can reach\n\
         - What happens when the sandbox stops one, and what was given in this session\n\
         - Takes no arguments"
    }

    fn opens(&self) -> bool {
        true
    }

    async fn run(
        &self,
        _args: &str,
        services: &dyn FrontendServices,
        session: Arc<dyn SessionHandle>,
    ) -> Result<()> {
        open(Part::Sandbox, services, session).await
    }
}
