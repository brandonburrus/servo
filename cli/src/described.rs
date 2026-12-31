//! A session that is the agent of a program, as that program described it.
//!
//! Nothing of the owner's is read for one: no config, no project, no skills or hooks. What it has
//! is on a list of its description, so that a plugin or a command that a later version brings is
//! not in it by itself.

mod read;
pub(crate) mod shell;
mod tools;

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{Value, json};
use servo_agent_core::{
    ConfigOverride, Preset, ProjectConfigPolicy, Reach, Sources, is_shell_word, parse_config_key,
};
use servo_agent_sdk::protocol::connection::GivenServer;
use servo_agent_sdk::protocol::rpc::{
    DescribedAgent, DescribedSearch, DescribedShell, DescribedTool, DescribedWeb,
};
use servo_agent_sdk::{CommandSpec, GivenAgent, Plugin};

use crate::args::Fail;
use crate::plugins;
use servo_agent_plugin_agents::PLUGIN_ID as AGENTS;
use servo_agent_plugin_context_files::PLUGIN_ID as CONTEXT_FILES;
use servo_agent_plugin_jobs::ID as JOBS;
use servo_agent_plugin_mcp::ID as MCP;
use servo_agent_plugin_memory::ID as MEMORY;
use servo_agent_plugin_sandbox::PLUGIN_ID as SANDBOX;
use servo_agent_plugin_search::ID as SEARCH;
use servo_agent_plugin_skills::PLUGIN_ID as SKILLS;

/// Where a key that came with a description is looked up. It is no variable of any process.
const KEY: &str = "SERVO_API_KEY";

/// The variables of Servo that hold for such a session too. The others are config.
const VARIABLES: [&str; 3] = ["SERVO_HOME", KEY, "SERVO_MODELS_DEV_URL"];

/// What every such session has, whatever is on its list: the loop with its providers, and what
/// holds it to its limits and keeps it within what its model can take.
const ALWAYS: [&str; 3] = ["core", "budgeting", "compaction"];

/// The commands of Servo that an agent has by their names, with the plugin that has each.
const COMMANDS: [(&str, &str); 4] = [
    ("skill", SKILLS),
    ("ask-user", "core"),
    (read::NAME, "core"),
    (JOB, JOBS),
];

const JOB: &str = "job";

/// The commands of Servo that `agent` has, with the plugin that has each.
fn commands(agent: &DescribedAgent) -> Vec<(&'static str, &'static str)> {
    let named = |(name, _): &&(&str, &str)| agent.commands.iter().any(|on| on == name);
    let mut commands: Vec<_> = COMMANDS.iter().filter(named).copied().collect();
    if agent.memory.is_some() {
        commands.push((MEMORY, MEMORY));
    }
    if !agent.subagents.is_empty() {
        commands.push(("agent", AGENTS));
    }
    if let Some(web) = &agent.web {
        commands.push(("fetch", SEARCH));
        commands.extend(web.search.iter().map(|_| ("search", SEARCH)));
    }
    if agent.has_to_wait() {
        commands.push(("wake", "core"));
    }
    commands
}

/// What the command of an MCP server begins with.
const SERVER: &str = "mcp-";

/// The most tools of an agent, and the most subtools of one.
const TOOLS_MOST: usize = 128;

/// `sources` of a session that is `agent`: its own settings, and nothing of the owner's.
pub(crate) fn sources(mut sources: Sources, agent: &GivenAgent) -> Result<Sources, Fail> {
    sources.user_config = None;
    sources
        .env
        .retain(|name, _| !name.starts_with("SERVO_") || VARIABLES.contains(&name.as_str()));
    let settings = settings(agent.described())?;
    Ok(sources
        .with_project_config(ProjectConfigPolicy::UserOnly)
        .with_overrides(&settings)
        .with_agent(Some(agent.clone())))
}

/// The whole config of `agent`.
fn settings(agent: &DescribedAgent) -> Result<Vec<ConfigOverride>, Fail> {
    let wanted = wanted_plugins(agent);
    let off = plugins::others(&wanted.iter().map(|id| &**id).collect::<Vec<_>>());
    let set = |key: &[&str], value: Value| ConfigOverride {
        key: key.iter().map(|part| (*part).to_owned()).collect(),
        value,
    };
    // Whoever answers for the owner is a program, so nothing is let through without it, but for
    // what a sandbox holds to a folder that nobody else has.
    let is_scratch = |shell: &DescribedShell| shell.workspace.is_none() && !shell.unsandboxed;
    let mode = match agent.shell.as_ref().is_some_and(is_scratch) {
        true => "all",
        false => "manual",
    };
    let mut settings = vec![
        set(&["model", "default"], json!(agent.model)),
        // A program starts it and shows nobody a list of sessions.
        set(&["session", "auto_title"], json!(false)),
        set(&["session", "output_instructions"], json!("")),
        set(&["update", "check"], json!(false)),
        set(&["permissions", "mode"], json!(mode)),
    ];
    if !agent.skills.is_empty() {
        settings.push(set(&[SKILLS, "global_dirs"], json!(agent.skills)));
        settings.push(set(&[SKILLS, "project_dirs"], json!([])));
    }
    if agent.context_files {
        let off = json!({"enabled": false});
        for (key, value) in [
            ("files", json!(["AGENTS.md"])),
            ("read_nested", json!(false)),
            ("rule_files", off.clone()),
            ("instruction_files", off.clone()),
            ("claude_rules", off),
        ] {
            settings.push(set(&[CONTEXT_FILES, key], value));
        }
    }
    if let Some((provider, _)) = agent.model.split_once('/') {
        let is_said = |key: &str| {
            let key = format!("providers.{provider}.{key}");
            agent.settings.contains_key(&key)
        };
        // One that Servo knows needs nothing said of it.
        if Preset::named(provider).is_some() && !is_said("base_url") && !is_said("preset") {
            settings.push(set(&["providers", provider, "preset"], json!(provider)));
        }
        if agent.key.is_some() {
            settings.push(set(&["providers", provider, "api_key_env"], json!(KEY)));
        }
    }
    for (key, value) in &agent.settings {
        settings.push(ConfigOverride {
            key: parse_config_key(key).map_err(|error| refused(error.to_string()))?,
            value: value.clone(),
        });
    }
    let of_sandbox = shell::settings(agent.shell.as_ref()).into_iter();
    settings.extend(of_sandbox.map(|(key, value)| set(&["sandbox", key], value)));
    // Last, so that no setting turns a plugin on, or keeps a session that nobody has.
    settings.push(set(&["session", "on_disconnect"], json!("stop")));
    settings.extend(off);
    Ok(settings)
}

fn wanted_plugins(agent: &DescribedAgent) -> BTreeSet<&'static str> {
    let theirs = commands(agent).into_iter().map(|(_, id)| id);
    let others = [
        (SANDBOX, agent.shell.is_some()),
        (MCP, !agent.mcp_servers.is_empty()),
        (CONTEXT_FILES, agent.context_files),
    ];
    let others = others.into_iter().filter(|(_, on)| *on).map(|(id, _)| id);
    ALWAYS.into_iter().chain(theirs).chain(others).collect()
}

/// Whether `agent` can be built, asked before anything is started for it.
pub(crate) fn check(agent: &DescribedAgent) -> Result<(), Fail> {
    if agent.model.is_empty() {
        return Err(refused("the agent has no model"));
    }
    let provider = agent.model.split_once('/').map(|(provider, _)| provider);
    if let Some(known) = provider.and_then(Preset::named)
        && known.needs_key()
        && agent.key.is_none()
        && !agent
            .settings
            .keys()
            .any(|key| key.starts_with(&format!("providers.{}.", known.name)))
    {
        return Err(Fail::new(
            format!("the agent has no key for {}", known.title),
            format!(
                "set {} for the program, or give the agent the key in code",
                known.key_env.first().unwrap_or(&KEY)
            ),
        ));
    }
    if let Some(name) = provider
        && Preset::named(name).is_none()
        && !agent
            .settings
            .keys()
            .any(|key| key.starts_with(&format!("providers.{name}.")))
    {
        return Err(Fail::new(
            format!("Servo does not know the provider {name}"),
            format!("give the agent the setting providers.{name}.base_url"),
        ));
    }
    for name in &agent.commands {
        if !COMMANDS.iter().any(|(command, _)| command == name) {
            let names: Vec<&str> = COMMANDS.iter().map(|(name, _)| *name).collect();
            return Err(Fail::new(
                format!("an agent cannot have the command {name}"),
                format!("the commands of Servo for one are {}", names.join(", ")),
            ));
        }
    }
    if let Some(folder) = agent.skills.iter().find(|folder| !folder.is_dir()) {
        let problem = format!("there is no folder {} for skills", folder.display());
        return Err(refused(problem));
    }
    if let Some(shell) = &agent.shell {
        shell::check(shell)?;
        shell::check_skills(shell, &agent.skills)?;
    } else if agent.commands.iter().any(|name| name == JOB) {
        return Err(Fail::new(
            "an agent without a shell cannot have jobs, which run any program",
            "give the agent a shell, or leave its jobs out",
        ));
    }
    let workspace = agent.shell.as_ref().map(|shell| &shell.workspace);
    if agent.context_files && workspace.is_none_or(Option::is_none) {
        return Err(Fail::new(
            "an agent without a workspace has no context files to read",
            "give the agent a shell in a workspace, or put the text into its instructions",
        ));
    }
    check_subagents(agent)?;
    check_web(agent.web.as_ref())?;
    check_servers(&agent.mcp_servers)?;
    check_tools(&agent.tools, None)?;
    let is_the_shells = |tool: &&DescribedTool| agent.shell.is_some() && is_shell_word(&tool.name);
    if let Some(tool) = agent.tools.iter().find(is_the_shells) {
        return Err(Fail::new(
            format!(
                "the shell of the agent has a {} of its own, so the tool could not be called",
                tool.name
            ),
            "give the tool another name",
        ));
    }
    if !agent.mcp_servers.is_empty()
        && let Some(tool) = agent
            .tools
            .iter()
            .find(|tool| tool.name.starts_with(SERVER))
    {
        return Err(refused(format!(
            "the name of the tool {} is one for an MCP server",
            tool.name
        )));
    }
    let commands = commands(agent);
    // Wherever commands are listed `wake` goes by its name, with what there is to wait for.
    let taken = |tool: &&DescribedTool| {
        tool.name == "wake" || commands.iter().any(|(name, _)| *name == tool.name)
    };
    if let Some(tool) = agent.tools.iter().find(taken) {
        let problem = format!(
            "the name of the tool {} is one of Servo's commands",
            tool.name
        );
        return Err(refused(problem));
    }
    settings(agent).map(drop)
}

/// Whether each of the agents below `agent` can be started.
fn check_subagents(agent: &DescribedAgent) -> Result<(), Fail> {
    let provider = |model: &str| {
        model
            .split_once('/')
            .map(|(provider, _)| provider.to_owned())
    };
    let mut names = BTreeSet::new();
    for below in &agent.subagents {
        let name = &below.name;
        if !CommandSpec::is_valid_name(name) {
            return Err(Fail::new(
                format!("an agent cannot be named {name:?}"),
                "a name has 2 to 32 lower-case letters, digits, and hyphens, and begins with a \
                 letter",
            ));
        }
        if !names.insert(name) {
            return Err(refused(format!("there are two agents named {name}")));
        }
        if below.about.trim().is_empty() || below.instructions.trim().is_empty() {
            return Err(refused(format!(
                "the agent {name} needs both what it is for and its instructions"
            )));
        }
        if below.read_only && agent.shell.as_ref().is_none_or(|shell| shell.unsandboxed) {
            return Err(refused(format!(
                "the agent {name} is read-only, which only the sandbox of a shell can hold it to"
            )));
        }
        let Some(model) = &below.model else {
            continue;
        };
        let Some(other) = provider(model) else {
            return Err(Fail::new(
                format!("the model {model} of the agent {name} has no provider"),
                "write it as provider/model",
            ));
        };
        let is_set_up = provider(&agent.model).is_some_and(|its| its == other)
            || agent
                .settings
                .keys()
                .any(|key| key.starts_with(&format!("providers.{other}.")));
        if !is_set_up {
            return Err(Fail::new(
                format!(
                    "the agent {name} runs on {other}, and the key of the agent above it is for \
                     another provider"
                ),
                "give both a model of one provider",
            ));
        }
    }
    Ok(())
}

fn check_web(web: Option<&DescribedWeb>) -> Result<(), Fail> {
    let hosts = web.and_then(|web| web.allow_hosts.as_deref());
    shell::check_hosts(hosts.unwrap_or_default())?;
    match web.and_then(|web| web.search.as_ref()) {
        Some(search) => servo_agent_plugin_search::check(search).map_err(refused),
        None => Ok(()),
    }
}

fn check_servers(servers: &[GivenServer]) -> Result<(), Fail> {
    let mut names = BTreeSet::new();
    for server in servers {
        let name = servo_agent_plugin_mcp::check_given(server).map_err(|why| {
            refused(format!(
                "the MCP server {} cannot be used: {why}",
                server.name
            ))
        })?;
        if !names.insert(name.clone()) {
            return Err(refused(format!("there are two MCP servers named {name}")));
        }
    }
    Ok(())
}

/// Whether `tools` can be commands, or the subcommands of `of`.
fn check_tools(tools: &[DescribedTool], of: Option<&str>) -> Result<(), Fail> {
    if tools.len() > TOOLS_MOST {
        return Err(refused(format!("there are more than {TOOLS_MOST} tools")));
    }
    let mut names = BTreeSet::new();
    for tool in tools {
        let name = match of {
            Some(of) => format!("{of} {}", tool.name),
            None => tool.name.clone(),
        };
        if !CommandSpec::is_valid_name(&tool.name) {
            return Err(Fail::new(
                format!("a tool cannot be named {name:?}"),
                "a name has 2 to 32 lower-case letters, digits, and hyphens, and begins with a \
                 letter",
            ));
        }
        if !names.insert(&tool.name) {
            return Err(refused(format!("there are two tools named {name}")));
        }
        if tool.about.trim().is_empty() {
            return Err(refused(format!(
                "the tool {name} does not say what it is for"
            )));
        }
        if tool.subtools.is_empty() {
            tools::Input::of(&tool.input)
                .map_err(|why| refused(format!("the input of the tool {name} {why}")))?;
        } else if of.is_some() {
            return Err(refused(format!(
                "the subtool {name} has subtools of its own"
            )));
        } else {
            check_tools(&tool.subtools, Some(&tool.name))?;
        }
    }
    Ok(())
}

fn refused(problem: impl Into<String>) -> Fail {
    Fail::new(problem.into(), "correct the description of the agent")
}

/// What `agent` holds that nobody may read, beside its key.
pub(crate) fn secrets(agent: &GivenAgent) -> Option<String> {
    match agent.described().web.as_ref()?.search.as_ref()? {
        DescribedSearch::Exa { key }
        | DescribedSearch::Firecrawl { key }
        | DescribedSearch::Tavily { key } => Some(key.reveal().to_owned()),
        _ => None,
    }
}

/// The plugin with the commands that only such a session has.
pub(crate) fn plugin(agent: &GivenAgent) -> Arc<dyn Plugin> {
    Arc::new(tools::Tools(agent.clone()))
}

/// What a session is that `agent` describes, beside its config.
#[derive(Clone, Debug)]
pub(crate) struct Offered {
    pub(crate) instructions: String,
    names: BTreeSet<String>,
    has_servers: bool,
    has_shell: bool,
    unsandboxed: bool,
    read_only: bool,
}

impl Offered {
    pub(crate) fn of(agent: &GivenAgent) -> Self {
        let agent = agent.described();
        let tools = agent.tools.iter().map(|tool| tool.name.clone());
        let names = commands(agent).into_iter();
        let names = names.map(|(name, _)| name.to_owned());
        Self {
            instructions: agent.instructions.clone(),
            names: names.chain(tools).collect(),
            has_servers: !agent.mcp_servers.is_empty(),
            has_shell: agent.shell.is_some(),
            unsandboxed: agent.shell.as_ref().is_some_and(|shell| shell.unsandboxed),
            read_only: agent.shell.as_ref().is_some_and(|shell| shell.read_only),
        }
    }

    /// Whether the command `name` is on its list.
    pub(crate) fn has(&self, name: &str) -> bool {
        self.names.contains(name) || self.has_servers && name.starts_with(SERVER)
    }

    /// Whether it can look into long output that was saved.
    pub(crate) fn can_read(&self) -> bool {
        self.reach() != Reach::Commands || self.has(read::NAME)
    }

    /// Whether a sandbox holds its shell to what was opened.
    pub(crate) fn has_sandbox(&self) -> bool {
        self.has_shell && !self.unsandboxed
    }

    /// Whether it cannot write in its workspace.
    pub(crate) fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// What a line of its `bash` can run.
    pub(crate) fn reach(&self) -> Reach {
        match self.has_shell {
            true => Reach::CommandsAndShell,
            false => Reach::Commands,
        }
    }
}

#[cfg(test)]
mod tests;
