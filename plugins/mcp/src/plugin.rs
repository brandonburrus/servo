//! The plugin: one command per effective server, and the hooks that start and stop them.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_sdk::{
    Manifest, Plugin, PluginConfig, Registry, Result, SessionCtx, SessionEndAnswer, SessionEndHook,
    SessionEndInput, SessionStartAnswer, SessionStartHook, SessionStartInput,
};

use crate::command::McpCommand;
use crate::config;
use crate::connection::{Connections, Starter, Transports};
use crate::prompts::PromptCommands;
use crate::resources::Resources;
use crate::slash::McpSlash;

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Mcp {
        starter: Arc::new(Transports),
    })
}

/// The plugin with its connections made by `starter`, for tests that serve MCP from
/// inside the process instead of starting a program or opening a socket.
#[cfg(test)]
pub(crate) fn plugin_with(starter: Arc<dyn Starter>) -> Arc<dyn Plugin> {
    Arc::new(Mcp { starter })
}

struct Mcp {
    starter: Arc<dyn Starter>,
}

#[async_trait]
impl Plugin for Mcp {
    fn manifest(&self) -> Manifest {
        Manifest::new(
            "mcp",
            env!("CARGO_PKG_VERSION"),
            "MCP client: one mcp-<server> command per configured MCP server",
        )
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let resolved = config::resolve(config)?;
        let secrets = config.host().secrets();
        let connections = Arc::new(Connections::new(
            resolved.clone(),
            &secrets,
            Arc::clone(&self.starter),
        ));
        for server in connections.servers() {
            if !server.entry().approved {
                tracing::warn!(
                    target: "servo_mcp",
                    server = server.name(),
                    "project MCP server is not approved and was not registered"
                );
                continue;
            }
            registry.command(Arc::new(McpCommand::new(
                Arc::clone(server),
                Arc::clone(&connections),
            )));
        }
        registry.slash_command_source(Arc::new(PromptCommands::new(Arc::clone(&connections))));
        registry.reference_source(Arc::new(Resources::new(Arc::clone(&connections))));
        registry.slash_command(Arc::new(McpSlash::new(
            Arc::clone(&connections),
            resolved,
            secrets,
        )));
        let lifecycle = Arc::new(Lifecycle {
            connections: Arc::clone(&connections),
        });
        registry.hook_session_start(lifecycle.clone());
        registry.hook_session_end(lifecycle);
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_sdk::settings_schema::<crate::config::BlockKeys>())
    }
}

/// Remembers the session directory and stops the servers when the session ends.
struct Lifecycle {
    connections: Arc<Connections>,
}

#[async_trait]
impl SessionStartHook for Lifecycle {
    async fn call(
        &self,
        _input: SessionStartInput,
        ctx: &SessionCtx,
    ) -> Result<SessionStartAnswer> {
        self.connections.reap_stale_pids().await;
        self.connections.set_cwd(ctx.cwd());
        // Started in the background: a hook that waits on a slow server would be
        // timed out and switched off for the session.
        self.connections.warm(ctx.cwd());
        Ok(SessionStartAnswer::Continue)
    }
}

#[async_trait]
impl SessionEndHook for Lifecycle {
    async fn call(&self, _input: SessionEndInput, _ctx: &SessionCtx) -> Result<SessionEndAnswer> {
        self.connections.shutdown().await;
        Ok(SessionEndAnswer::Continue)
    }
}

#[cfg(test)]
mod tests;
