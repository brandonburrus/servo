//! The definitions of agents, the owner's and a trusted project's.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use servo_agent_core::{
    LoadedConfig, ProjectConfigPolicy, ProjectRoot, Sources, plugin_config, replace_file,
};
use servo_agent_plugin_agents as agents;
use servo_agent_plugin_sdk::protocol::rpc::{
    AgentText, AgentWritten, DefinedAgents, DeleteAgent, ListAgents, ReadAgent, WriteAgent,
};
use servo_agent_plugin_sdk::{
    ConfigScope, EmptyResult, Error, ErrorCode, LOCKS_DIR, PluginConfig, RpcError,
};

use super::workspaces::{Result, beside};
use super::{App, failure, refusal};
use crate::app;

/// The folder below the Servo home, and below a project's `.servo`, that holds them.
const FOLDER: &str = "agents";

/// Where the definitions that an app changes are.
pub(super) struct Place {
    /// The project, unless they are the owner's.
    sources: Option<Sources>,
    /// What has to be a folder itself, and no link to one, on the way to them.
    pub(super) inside: Vec<PathBuf>,
    pub(super) folder: PathBuf,
}

impl App {
    /// What a session in `cwd` knows of agents, and the folders that an app changes.
    fn agents_in(&self, cwd: Option<&Path>) -> Result<(PluginConfig, Vec<PathBuf>)> {
        self.defined_in(FOLDER, cwd)
    }

    /// The settings of the plugin `of` for a session in `cwd`, and the folders of that name that an app changes.
    pub(super) fn defined_in(
        &self,
        of: &str,
        cwd: Option<&Path>,
    ) -> Result<(PluginConfig, Vec<PathBuf>)> {
        let mut sources = self.sources(cwd, ProjectConfigPolicy::IgnoreUntrusted)?;
        let loaded = LoadedConfig::read_reviewed(&mut sources);
        let setup = loaded
            .map_err(|error| failure(&error.into()))?
            .prompt_setup();
        let host = app::host_context(&sources);
        let mut editable = vec![self.home.join(of)];
        editable.extend(host.project_root().map(|root| root.join(".servo").join(of)));
        Ok((plugin_config(&setup.plugins, of, &host), editable))
    }

    /// The folder called `of` of the owner or of a project.
    pub(super) fn place(&self, of: &str, scope: ConfigScope, cwd: Option<&Path>) -> Result<Place> {
        if scope != ConfigScope::Project {
            return Ok(Place {
                sources: None,
                inside: Vec::new(),
                folder: self.home.join(of),
            });
        }
        let sources = self.sources_trusted(cwd)?;
        let root = ProjectRoot::resolve(&sources.cwd)
            .map_err(|error| refusal(Error::Invalid(error.to_string())))?;
        let servo = root.as_path().join(".servo");
        let folder = servo.join(of);
        Ok(Place {
            sources: Some(sources),
            inside: vec![servo, folder.clone()],
            folder,
        })
    }

    /// Change the file at `file` from `old` to `new`.
    pub(super) fn replace(
        &self,
        place: &Place,
        file: &Path,
        old: &Option<String>,
        new: Option<&str>,
    ) -> Result<()> {
        let mut on_the_way = place.inside.iter().map(PathBuf::as_path).chain([file]);
        if let Some(link) = on_the_way.find(|path| path.is_symlink()) {
            return Err(RpcError::of(
                ErrorCode::Denied,
                format!("{} is a link, which is not followed", link.display()),
                "change the file that it leads to in an editor",
            ));
        }
        let locks = self.home.join(LOCKS_DIR);
        let done = replace_file(place.sources.as_ref(), &locks, file, old, new);
        match done.map_err(|error| failure(&error.into()))? {
            true => Ok(()),
            false => Err(changed(file)),
        }
    }
}

pub(super) async fn list(app: Arc<App>, asked: ListAgents) -> Result<DefinedAgents> {
    beside(move || {
        let (config, editable) = app.agents_in(asked.cwd.as_deref())?;
        agents::defined(&config, &editable).map_err(refusal)
    })
    .await
}

pub(super) async fn read(app: Arc<App>, asked: ReadAgent) -> Result<AgentText> {
    beside(move || {
        let (config, editable) = app.agents_in(asked.cwd.as_deref())?;
        let found = agents::defined_at(&config, &editable, &asked.path).map_err(refusal)?;
        found.ok_or_else(|| missing(&asked.path))
    })
    .await
}

pub(super) async fn write(app: Arc<App>, asked: WriteAgent) -> Result<AgentWritten> {
    beside(move || {
        let place = app.place(FOLDER, asked.scope, asked.cwd.as_deref())?;
        // Said first, since the name becomes part of a path.
        agents::written(None, &asked).map_err(unwritten)?;
        let (file, old) = agents::file_of(&place.folder, &asked.name).map_err(|error| {
            refusal(Error::Other(format!(
                "the agents could not be read: {error}"
            )))
        })?;
        if old.as_deref().map(agents::hash_of) != asked.hash {
            return Err(changed(&file));
        }
        let new = agents::written(old.as_deref(), &asked).map_err(unwritten)?;
        app.replace(&place, &file, &old, Some(&new))?;
        Ok(AgentWritten::new(file, agents::hash_of(&new)))
    })
    .await
}

pub(super) async fn delete(app: Arc<App>, asked: DeleteAgent) -> Result<EmptyResult> {
    beside(move || {
        let file = &asked.path;
        let is_in = |place: &Place| file.parent() == Some(place.folder.as_path());
        let mut place = app.place(FOLDER, ConfigScope::User, None)?;
        if !is_in(&place) && asked.cwd.is_some() {
            place = app.place(FOLDER, ConfigScope::Project, asked.cwd.as_deref())?;
        }
        if !is_in(&place) || file.extension().is_none_or(|kind| kind != "md") {
            return Err(RpcError::of(
                ErrorCode::Denied,
                format!("{} is no definition that an app can delete", file.display()),
                "delete it yourself, or name one that agents.list calls editable",
            ));
        }
        let old = std::fs::read_to_string(file).map_err(|_| missing(file))?;
        if agents::hash_of(&old) != asked.hash {
            return Err(changed(file));
        }
        app.replace(&place, file, &Some(old), None)?;
        Ok(EmptyResult::new())
    })
    .await
}

fn unwritten(problem: String) -> RpcError {
    let problem = format!("the agent was not written: {problem}");
    refusal(Error::Invalid(problem))
}

fn missing(file: &Path) -> RpcError {
    RpcError::of(
        ErrorCode::NotFound,
        format!("{} is no definition of an agent here", file.display()),
        "list the agents again",
    )
}

/// The refusal for a file that is not as the app read it, or is there and was not read.
pub(super) fn changed(file: &Path) -> RpcError {
    RpcError::of(
        ErrorCode::Changed,
        format!("{} is not as it was read", file.display()),
        "read it again, and make the change to what it says now",
    )
}
