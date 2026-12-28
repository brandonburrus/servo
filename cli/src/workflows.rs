//! What the workflows plugin gets from the other plugins and from the trust store.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use crate::args::Fail;
use async_trait::async_trait;
use servo_agent_core::{
    MACOS_SANDBOX_MODE, PluginSettings, ProjectContent, Sources, TrustStore, default_sandbox_mode,
    plugin_config,
};
use servo_agent_plugin_agents::PLUGIN_ID as AGENTS;
use servo_agent_plugin_skills::{PLUGIN_ID as SKILLS, preload_from};
use servo_agent_sdk::{
    ChildSpec, Error, HostContext, PluginConfig, Result, StepAgent, WorkflowHost, WorkflowSupport,
};

/// The host side of workflows, for plugins that register with `settings` in `host`.
pub(crate) fn support(
    settings: &PluginSettings,
    host: &HostContext,
    sources: &Sources,
) -> WorkflowSupport {
    let config = |id: &str| {
        let disabled = settings
            .get(id)
            .and_then(|block| block.get("disabled"))
            .is_some_and(|disabled| *disabled == true);
        (!disabled).then(|| plugin_config(settings, id, host))
    };
    let trusted = sources
        .review()
        .map(|review| review.workflows().clone())
        .unwrap_or_default();
    WorkflowSupport::new(Arc::new(Steps {
        agents: config(AGENTS),
        skills: config(SKILLS),
        trusted: Mutex::new(trusted),
        cwd: sources.cwd.clone(),
        store: TrustStore::for_env(&sources.env).ok(),
        sources: sources.clone(),
    }))
}

struct Steps {
    /// `None` when the plugin is off, as for `skills`.
    agents: Option<PluginConfig>,
    skills: Option<PluginConfig>,
    /// The workflows that the project was trusted with.
    trusted: Mutex<BTreeSet<String>>,
    cwd: PathBuf,
    store: Option<TrustStore>,
    sources: Sources,
}

fn off(plugin: &str) -> Error {
    Error::Invalid(format!("the {plugin} plugin is off"))
}

#[async_trait]
impl WorkflowHost for Steps {
    async fn agent(&self, step: &StepAgent) -> Result<ChildSpec> {
        let config = self.agents.as_ref().ok_or_else(|| off(AGENTS))?;
        let mut spec = servo_agent_plugin_agents::step(config, step)?;
        if spec.skills.is_empty() {
            return Ok(spec);
        }
        let config = self.skills.as_ref().ok_or_else(|| off(SKILLS))?;
        let known = servo_agent_plugin_skills::skills(config)?;
        // The host has an agent read a skill by its name, and those in the folder of the
        // workflow have none that a session knows.
        let mut read = Vec::new();
        let mut named = Vec::new();
        for name in std::mem::take(&mut spec.skills) {
            let own = match &step.folder {
                Some(folder) => preload_from(folder.join("skills"), &name).await,
                None => None,
            };
            match own {
                Some(Ok(text)) => read.push(text),
                Some(Err(problem)) => {
                    return Err(Error::Invalid(format!("the skill {name}: {problem}")));
                }
                None if known.iter().any(|(it, _)| *it == name) => named.push(name),
                None => return Err(Error::Invalid(format!("no skill is called {name}"))),
            }
        }
        spec.skills = named;
        read.extend(spec.instructions.take());
        spec.instructions = (!read.is_empty()).then(|| read.join("\n\n"));
        Ok(spec)
    }

    fn files(&self, step: &StepAgent) -> Vec<PathBuf> {
        let config = self.agents.as_ref();
        let defined = config.and_then(|it| servo_agent_plugin_agents::definition_file(it, step));
        let (definition, mut names) = defined.unzip();
        let names = names.get_or_insert_default();
        names.extend(step.skills.iter().cloned());
        let mut files: Vec<PathBuf> = definition.into_iter().collect();
        for name in names {
            let own = step.folder.as_ref();
            let own = own.map(|folder| folder.join("skills").join(&name).join("SKILL.md"));
            let other = || {
                let config = self.skills.as_ref()?;
                servo_agent_plugin_skills::skill_file(config, &name)
            };
            files.extend(own.filter(|own| own.is_file()).or_else(other));
        }
        files
    }

    fn at_once(&self) -> usize {
        let config = self.agents.as_ref();
        config
            .and_then(|config| servo_agent_plugin_agents::at_once(config).ok())
            .unwrap_or(1)
    }

    fn is_trusted(&self, name: &str) -> bool {
        let trusted = self.trusted.lock().unwrap_or_else(PoisonError::into_inner);
        trusted.contains(name)
    }

    fn trust(&self, name: &str) -> Result<()> {
        let refused = |error: servo_agent_core::TrustError| Error::Invalid(error.to_string());
        let store = self
            .store
            .as_ref()
            .ok_or_else(|| Error::Invalid("there is no trust store to write to".to_owned()))?;
        let content = ProjectContent::resolve(&self.cwd).map_err(refused)?;
        store.trust_workflow(&content, name).map_err(refused)?;
        let mut trusted = self.trusted.lock().unwrap_or_else(PoisonError::into_inner);
        trusted.insert(name.to_owned());
        Ok(())
    }

    fn sandbox(&self) -> Option<&str> {
        let mode = default_sandbox_mode();
        // The only one that a build of Servo has by itself.
        (mode == MACOS_SANDBOX_MODE).then_some(mode)
    }

    fn turn_sandbox_on(&self) -> Result<()> {
        let mode = self
            .sandbox()
            .ok_or_else(|| Error::Invalid("this machine has no sandbox to turn on".to_owned()))?;
        let toggle = |_: &str, _: bool| Err(Fail::new("it is no plugin", "set sandbox.mode"));
        crate::config::set(&self.sources, "sandbox.mode", mode, toggle)
            .map(|_| ())
            .map_err(|fail| Error::Invalid(fail.message().to_owned()))
    }
}

#[cfg(test)]
mod tests;
