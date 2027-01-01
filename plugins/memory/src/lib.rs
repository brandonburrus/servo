//! Memory: short notes that outlast a session.
//!
//! The model keeps them with the `memory` command, a new session starts with one line for
//! each, and the owner looks through them in `/memory`. They are files in the Servo home,
//! never in the project, and no sandboxed command can open them.
//!
//! A note permits nothing. It reaches the model in the role of what nobody vouches for, and
//! only the model's own command line can write one, in a turn that the owner started.

use std::sync::Arc;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    GivenAgent, HelpTopic, Manifest, MemoryStore, NarrowRule, OpeningText, Plugin, PluginConfig,
    Registry, Result, SessionCtx, SessionOps, SlashCommandOptions, ToolAfterAnswer, ToolAfterHook,
    ToolAfterInput, ToolAfterPatch, WorkOrigin,
};

use crate::command::MemoryCommand;
use crate::page::{ToApprove, Waits};
use crate::serves::Serves;
use crate::settings::Raw;
use crate::slash::MemorySlash;
use crate::state::Sessions;
use crate::store::Store;

mod app;
mod arguments;
mod branch;
mod choose;
mod command;
mod day;
mod files;
mod note;
mod page;
mod pages;
mod remind;
mod serves;
mod settings;
mod shell;
mod slash;
mod state;
mod store;

pub use shell::{Listed, Memories};

/// The plugin id, which is also the config entry it is switched off under.
pub const ID: &str = "memory";

/// What only the owner decides: a project could otherwise turn approval off.
const NARROW: &[NarrowRule] = &[
    NarrowRule::user_only("approve"),
    NarrowRule::user_only("remind"),
];

/// The plugin handle for the composition root.
#[must_use]
pub fn plugin() -> Arc<dyn Plugin> {
    Arc::new(MemoryPlugin)
}

/// What the parts of the plugin share.
#[derive(Debug)]
pub(crate) struct Memory {
    store: Store,
    sessions: Sessions,
    /// Whether the model's changes wait for the owner.
    approve: bool,
    waiting: Waits,
}

#[derive(Debug)]
struct MemoryPlugin;

#[async_trait]
impl Plugin for MemoryPlugin {
    fn manifest(&self) -> Manifest {
        let mut manifest = Manifest::new(
            ID,
            env!("CARGO_PKG_VERSION"),
            "Keeps short notes from one session to the next.",
        );
        manifest.narrow = NARROW.into();
        manifest
    }

    async fn register(&self, registry: &mut Registry, config: &PluginConfig) -> Result<()> {
        let settings = Raw::read(config)?;
        let host = config.host();
        let Some(home) = host.servo_home() else {
            return Ok(());
        };
        if let Some(agent) = host.extension::<GivenAgent>() {
            if let Some(of) = &agent.described().memory {
                add(registry, Store::of_agent(home, of), &settings);
            }
            return Ok(());
        }
        let topic = SlashCommandOptions::new().topic(HelpTopic::Memory);
        // A project that the owner did not trust gets nothing from memory and adds nothing.
        if host.project_refused() {
            registry.slash_command_with(Arc::new(MemorySlash::Refused), topic);
            return Ok(());
        }
        let Some(project) = host.project_identity() else {
            return Ok(());
        };
        let memory = add(registry, Store::new(home, Some(project)), &settings);
        registry.slash_command_with(Arc::new(MemorySlash::On(Arc::clone(&memory))), topic);
        registry.prompt_adornment(Arc::new(ToApprove(Arc::clone(&memory))));
        registry.service::<dyn MemoryStore>(Arc::new(Serves {
            memory,
            approve: settings.approve.reflections(),
        }));
        Ok(())
    }

    #[cfg(feature = "schema")]
    fn config_schema(&self) -> Option<serde_json::Value> {
        Some(servo_agent_plugin_sdk::settings_schema::<Raw>())
    }
}

/// Give the model the notes of `store`, and the command for them.
fn add(registry: &mut Registry, store: Store, settings: &Raw) -> Arc<Memory> {
    let memory = Arc::new(Memory {
        store,
        sessions: Sessions::default(),
        approve: settings.approve.models(),
        waiting: Waits::default(),
    });
    memory.waiting.count(&memory.store);
    registry.command(Arc::new(MemoryCommand(Arc::clone(&memory))));
    registry.opening_text(Arc::new(Opening(Arc::clone(&memory))));
    if settings.remind {
        let reminds = Arc::new(remind::Reminds(Arc::clone(&memory)));
        registry.hook_model_request(reminds.clone());
        registry.hook_user_message(reminds);
    }
    registry.hook_tool_after(Arc::new(Says(Arc::clone(&memory))));
    memory
}

/// One line for each note, at the start of a conversation.
struct Opening(Arc<Memory>);

#[async_trait]
impl OpeningText for Opening {
    fn name(&self) -> &str {
        ID
    }

    async fn text(&self, session: Arc<dyn SessionOps>) -> Option<String> {
        // A session can start hundreds of agents, and each can still run the command.
        if matches!(
            session.work_origin(),
            Some(WorkOrigin::Agent | WorkOrigin::Nested)
        ) {
            return None;
        }
        // Somebody else can have a say in what such a run does and answers.
        if session.is_offline() {
            return None;
        }
        let memory = Arc::clone(&self.0);
        let read = tokio::task::spawn_blocking(move || {
            let store = &memory.store;
            let entries = store.all().ok()?;
            let uses = store.uses().unwrap_or_default();
            let opening = choose::opening(&entries, &uses, store::now(), store.is_alone());
            let (text, listed) = opening.unzip();
            let listed = listed.unwrap_or_default();
            memory.sessions.started(session.as_ref(), &entries, &listed);
            let _ = store.use_now(listed.iter().map(|entry| &entry.key), false);
            text
        });
        read.await.ok().flatten()
    }
}

/// Records with the result of a call what it did to the notes, so that the transcript can say
/// it, also after a resume.
struct Says(Arc<Memory>);

#[async_trait]
impl ToolAfterHook for Says {
    async fn call(&self, input: ToolAfterInput, ctx: &SessionCtx) -> Result<ToolAfterAnswer> {
        let output = input.output;
        let said = ctx
            .session()
            .and_then(|session| self.0.sessions.take(session.as_ref(), &output.call_id));
        Ok(match said {
            Some(said) => ToolAfterAnswer::Continue {
                patch: Some(ToolAfterPatch::new(output.text).with_annotation(said)),
            },
            None => ToolAfterAnswer::unchanged(),
        })
    }
}

#[cfg(test)]
mod tests;
