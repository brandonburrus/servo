//! The names this machine holds: sessions, models, skills, and the rest.
//!
//! Each is read where the command that takes it reads it, without the network, the
//! keychain, or a prompt. A project that is not trusted adds nothing: its config is
//! left out, since a Tab is no moment to ask about it.

use std::path::{Path, PathBuf};

use servo_agent_core::{
    LoadedConfig, PRESETS, ProjectConfigPolicy, PromptSetup, Sources, TrustStore, config_key_text,
    plugin_config, read_user_config, storage,
};
use servo_agent_plugin_sdk::{HostContext, SessionMeta};

use super::{Candidate, Context};
use crate::args::HelpTopic;
use crate::takes::Value;
use crate::{app, automation, docs, packages, plugins, servo_paths, sessions, verbs, worktree_cmd};

/// The names of the kind `value` that may complete `typed`, or `None` where they
/// cannot be read.
pub(super) fn find(value: Value, typed: &str, context: &Context) -> Option<Vec<Candidate>> {
    enter(context.cwd.as_deref())?;
    let read = Read { context };
    match value {
        Value::Session => sessions(typed),
        Value::Archived => archived(),
        Value::Model => Some(words(read.setup()?.runtime.named_models())),
        Value::Provider => Some(words(read.setup()?.runtime.named_providers())),
        Value::Preset => described(
            PRESETS
                .iter()
                .map(|preset| (preset.name.to_owned(), preset.title.to_owned())),
        ),
        Value::Effort => read.efforts(),
        Value::Agent => described(read.plugin("agents", servo_agent_plugin_agents::definitions)?),
        Value::Skill => described(read.plugin(
            servo_agent_plugin_skills::PLUGIN_ID,
            servo_agent_plugin_skills::skills,
        )?),
        Value::Workflow => described(read.plugin(servo_agent_plugin_workflows::ID, |config| {
            Ok::<_, ()>(servo_agent_plugin_workflows::workflows(config.host()))
        })?),
        Value::Memory => {
            let host = app::host_context(&read.sources()?);
            let memories = servo_agent_plugin_memory::Memories::open(&host)?;
            let listed = memories.list().ok()?.into_iter();
            described(listed.map(|memory| (memory.name, memory.about)))
        }
        Value::McpServer => {
            let resolved = read.plugin("mcp", servo_agent_plugin_mcp::resolve)?;
            described(
                resolved
                    .servers
                    .into_iter()
                    .map(|(name, entry)| (name, entry.def.transport.kind().to_owned())),
            )
        }
        Value::Plugin => {
            let manifests = plugins::builtins();
            let manifests = manifests.iter().map(|plugin| plugin.manifest());
            let builtin = manifests
                .filter(|manifest| !plugins::REQUIRED.contains(&manifest.id.as_ref()))
                .map(|manifest| (manifest.id.to_string(), manifest.description.to_string()));
            described(builtin.chain(packages::installed(&read.sources()?)))
        }
        Value::Package => described(packages::installed(&read.sources()?)),
        Value::Worktree => {
            let verb = verbs::page(HelpTopic::WorktreeRm)?;
            described(worktree_cmd::removable(verb, &context.overrides).ok()?)
        }
        Value::Automation => Some(words(automation::names().ok()?)),
        Value::Secret => read.secrets(),
        Value::ConfigKey => {
            let config = read_user_config(&read.sources()?).ok()?;
            let keys = config.entries().into_iter();
            Some(words(keys.map(|(key, _)| config_key_text(&key))))
        }
        Value::Project => {
            let store = TrustStore::for_env(&read.sources()?.env).ok()?;
            let roots = store.roots().ok()?;
            let roots = roots.iter().filter_map(|root| root.as_path().to_str());
            Some(words(roots))
        }
        Value::Page => described(docs::pages()),
        // Settled before anything stored is asked for.
        Value::Text | Value::File | Value::Dir | Value::OneOf(_) | Value::Command => None,
    }
}

fn words(names: impl IntoIterator<Item = impl Into<String>>) -> Vec<Candidate> {
    names
        .into_iter()
        .map(|name| Candidate::new(name, ""))
        .collect()
}

fn described(names: impl IntoIterator<Item = (String, String)>) -> Option<Vec<Candidate>> {
    let names = names.into_iter();
    Some(
        names
            .map(|(name, about)| Candidate::new(name, about))
            .collect(),
    )
}

/// The sessions of this checkout that are not archived, newest first, or those of every folder once what is
/// typed begins none of them.
fn sessions(typed: &str) -> Option<Vec<Candidate>> {
    let (store, cwd) = sessions::store().ok()?;
    let mut here = store.list_here(&cwd).ok()?.entries;
    if typed.is_empty() {
        let archived = storage::marks(&store, &here).archived;
        here.retain(|meta| !archived.contains(&meta.id));
    }
    let begins = |id: &str| id.starts_with(typed);
    let listed = match typed.is_empty() || here.iter().any(|meta| begins(meta.id.as_str())) {
        true => here,
        false => store.list(None).ok()?.entries,
    };
    titled(listed)
}

/// The archived sessions of every folder.
fn archived() -> Option<Vec<Candidate>> {
    let (store, _) = sessions::store().ok()?;
    let mut listed = store.list(None).ok()?.entries;
    let archived = storage::marks(&store, &listed).archived;
    // Only a session as a whole is brought back.
    listed.retain(|meta| meta.parent_id.is_none() && archived.contains(&meta.id));
    titled(listed)
}

fn titled(sessions: Vec<SessionMeta>) -> Option<Vec<Candidate>> {
    described(
        sessions
            .into_iter()
            .map(|meta| (meta.id.to_string(), meta.title.unwrap_or_default())),
    )
}

/// Stand where `--cwd` puts the command that is being typed.
fn enter(cwd: Option<&Path>) -> Option<()> {
    let Some(cwd) = cwd else {
        return Some(());
    };
    servo_paths::fix().ok()?;
    std::env::set_current_dir(cwd).ok()
}

/// A path with a leading `~`, which a shell hands over as it was typed.
pub(super) fn expanded(path: &str) -> PathBuf {
    let home = std::env::var_os("HOME").filter(|home| !home.is_empty());
    match (path.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with('/') => {
            PathBuf::from(home).join(rest.trim_start_matches('/'))
        }
        _ => PathBuf::from(path),
    }
}

/// The config names are looked up in.
struct Read<'c> {
    context: &'c Context,
}

impl Read<'_> {
    fn sources(&self) -> Option<Sources> {
        let policy = ProjectConfigPolicy::IgnoreUntrusted;
        let given = self.context.overrides.as_slice().into();
        app::sources_at(None, policy, &given).ok()
    }

    fn reviewed(&self) -> Option<(PromptSetup, HostContext)> {
        let mut sources = self.sources()?;
        let setup = LoadedConfig::read_reviewed(&mut sources)
            .ok()?
            .prompt_setup();
        let host = app::host_context(&sources);
        Some((setup, host))
    }

    fn setup(&self) -> Option<PromptSetup> {
        Some(self.reviewed()?.0)
    }

    /// The levels the model takes, whoever lists them, or those the config declares
    /// when it is not whole enough to start a session.
    fn efforts(&self) -> Option<Vec<Candidate>> {
        let model = self.context.model.as_deref();
        let mut sources = self.sources()?;
        let loaded = LoadedConfig::read_reviewed(&mut sources).ok()?;
        let known = loaded.config(None).ok().and_then(|config| {
            let model = match model.map(str::trim).filter(|spec| !spec.is_empty()) {
                Some(spec) => config.resolve_again(spec, &sources.env, "--model").ok()?.0,
                None => config.model.clone(),
            };
            Some(config.reasoning_profile(&model).supported)
        });
        let efforts = known.unwrap_or_else(|| loaded.prompt_setup().runtime.efforts(model));
        Some(words(efforts.iter().map(ToString::to_string)))
    }

    /// What `ask` reads from the settings of the plugin `id`.
    fn plugin<T, E>(
        &self,
        id: &str,
        ask: impl FnOnce(&servo_agent_plugin_sdk::PluginConfig) -> Result<T, E>,
    ) -> Option<T> {
        let (setup, host) = self.reviewed()?;
        ask(&plugin_config(&setup.plugins, id, &host)).ok()
    }

    /// The names in the local index, which is read without the keychain.
    fn secrets(&self) -> Option<Vec<Candidate>> {
        let verb = verbs::page(HelpTopic::SecretLs)?;
        let (_, set) = app::load(verb, &self.sources()?).ok()?;
        let entries = set.secret_store()?.list().ok()?;
        Some(words(entries.into_iter().map(|entry| entry.name)))
    }
}
