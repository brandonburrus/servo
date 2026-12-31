//! The plugin: one command per effective server, and the hooks that start and stop them.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use async_trait::async_trait;
use servo_agent_sdk::protocol::NoticeKind;
use servo_agent_sdk::{
    HelpTopic, KnownServer, KnownTool, Manifest, McpSources, NarrowRule, Plugin, PluginConfig,
    Registry, Result, SecretsHandle, SessionCtx, SessionEndAnswer, SessionEndHook, SessionEndInput,
    SessionStartAnswer, SessionStartHook, SessionStartInput, SlashCommandOptions, joined,
};

use crate::changes;
use crate::command::McpCommand;
use crate::config::{self, Resolved};
use crate::connection::{Connections, Starter, Transports};
use crate::prompts::PromptCommands;
use crate::slash::McpSlash;

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(Mcp {
        starter: Arc::new(Transports),
        hub: Arc::default(),
    })
}

/// The plugin with its connections made by `starter`, for tests that serve MCP from
/// inside the process instead of starting a program or opening a socket.
#[cfg(test)]
pub(crate) fn plugin_with(starter: Arc<dyn Starter>) -> Arc<dyn Plugin> {
    Arc::new(Mcp {
        starter,
        hub: Arc::default(),
    })
}

const NARROW_RULES: &[NarrowRule] = &[NarrowRule::user_only(config::OUTSIDE)];

struct Mcp {
    starter: Arc<dyn Starter>,
    /// The host registers the same plugin again when it reloads a session.
    hub: Arc<Hub>,
}

/// What a session has of this plugin, from one reload to the next.
#[derive(Default)]
pub(crate) struct Hub {
    current: Mutex<Option<Arc<Setup>>>,
    keep: AtomicBool,
}

/// What one registration made.
pub(crate) struct Setup {
    pub(crate) connections: Arc<Connections>,
    pub(crate) resolved: Resolved,
    pub(crate) secrets: SecretsHandle,
    /// Which servers of the editor these are, counted from the first.
    given: u64,
}

impl Hub {
    /// Whether the next reload leaves the servers running whose entries did not change. A
    /// reload that the person asks for starts them all again.
    pub(crate) fn keep_running(&self, keep: bool) {
        self.keep.store(keep, Ordering::SeqCst);
    }

    /// What was registered last. It is in use only once the reload that did so succeeded.
    pub(crate) fn latest(&self) -> Option<Arc<Setup>> {
        self.current
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub(crate) fn set_up(
        &self,
        resolved: Resolved,
        secrets: SecretsHandle,
        starter: Arc<dyn Starter>,
    ) -> Arc<Setup> {
        let keep = self.keep.swap(false, Ordering::SeqCst);
        let version = resolved.given.version();
        let mut current = self.current.lock().unwrap_or_else(PoisonError::into_inner);
        // Others from the editor are no reason to start the rest again.
        let regiven = current
            .as_ref()
            .is_some_and(|before| before.given != version);
        let keep = keep || regiven;
        let connections = match &*current {
            Some(before) => Connections::after(
                &before.connections,
                keep,
                resolved.clone(),
                &secrets,
                starter,
            ),
            None => Connections::new(resolved.clone(), &secrets, starter),
        };
        let setup = Arc::new(Setup {
            connections: Arc::new(connections),
            resolved,
            secrets,
            given: version,
        });
        if regiven && let Some(before) = &*current {
            changes::retire(before, &setup);
        }
        *current = Some(Arc::clone(&setup));
        setup
    }
}

#[async_trait]
impl Plugin for Mcp {
    fn manifest(&self) -> Manifest {
        Manifest::new("mcp", env!("CARGO_PKG_VERSION"), "Connects MCP servers.")
            .with_narrow(NARROW_RULES)
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let resolved = config::resolve(config)?;
        warn_left_out(registry, &resolved);
        warn_project_file(registry, &resolved);
        let ignored = resolved.project_file.ignored.clone();
        let secrets = config.host().secrets();
        let setup = self
            .hub
            .set_up(resolved, secrets, Arc::clone(&self.starter));
        let connections = Arc::clone(&setup.connections);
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
        registry.mcp_sources(Arc::new(Servers(Arc::clone(&connections))));
        registry.slash_command_source(Arc::new(PromptCommands::new(Arc::clone(&connections))));
        registry.slash_command_with(
            Arc::new(McpSlash::new(setup, Arc::clone(&self.hub))),
            SlashCommandOptions::new().topic(HelpTopic::Setup),
        );
        let lifecycle = Arc::new(Lifecycle {
            connections: Arc::clone(&connections),
            ignored,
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

/// Say once which servers of Agent Plugins are missing, with what to do about the first.
fn warn_left_out(registry: &mut Registry, resolved: &Resolved) {
    let Some(first) = resolved.left_out.first() else {
        return;
    };
    let problems: Vec<&str> = resolved
        .left_out
        .iter()
        .map(|warning| warning.problem.as_str())
        .collect();
    registry.warning(
        format!(
            "MCP servers of Agent Plugins were left out: {}",
            problems.join("; ")
        ),
        first.hint.clone(),
    );
}

/// Say what the project's files of other tools have that is not used.
fn warn_project_file(registry: &mut Registry, resolved: &Resolved) {
    let report = &resolved.project_file;
    for warning in &report.warnings {
        registry.warning(warning.problem.clone(), warning.hint.clone());
    }
    if !report.untrusted.is_empty() {
        let files = report.untrusted.iter();
        let files: Vec<String> = files.map(|file| file.display().to_string()).collect();
        let it = if files.len() == 1 {
            "it is"
        } else {
            "they are"
        };
        registry.warning(
            format!(
                "the MCP servers in {} were not loaded because {it} not trusted; \
                 run servo trust grant there to load them",
                joined(&files)
            ),
            "trust the project with servo trust grant, or define the servers in your user config",
        );
    }
}

/// The servers, for a plugin that suggests a change through one.
struct Servers(Arc<Connections>);

impl McpSources for Servers {
    fn find(&self) -> Vec<KnownServer> {
        let there = self.0.servers().filter(|server| {
            let entry = server.entry();
            entry.approved && entry.given.is_none()
        });
        let known = there.map(|server| {
            let tools = server.kept_tools().into_iter();
            let tools = tools.map(|tool| KnownTool::new(tool.name, tool.read_only));
            let command = server.entry().def.command_name();
            KnownServer::new(server.name(), command, tools.collect())
        });
        known.collect()
    }
}

/// Remembers the session directory and stops the servers when the session ends.
struct Lifecycle {
    connections: Arc<Connections>,
    /// What the project's files of other tools have that Servo does not read.
    ignored: Vec<String>,
}

#[async_trait]
impl SessionStartHook for Lifecycle {
    async fn call(
        &self,
        _input: SessionStartInput,
        ctx: &SessionCtx,
    ) -> Result<SessionStartAnswer> {
        for ignored in &self.ignored {
            ctx.notice(NoticeKind::Feedback, ignored);
        }
        // First what every server needs to start: the rest can take longer than a hook has.
        self.connections.set_cwd(ctx.cwd());
        let session = ctx.clone();
        self.connections.confine(move || session.confinement());
        // One that is left over can hold what the new one needs.
        self.connections.reap_stale_pids().await;
        // Started in the background: a hook that waits on a slow server would be
        // timed out and switched off for the session.
        self.connections.warm();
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
