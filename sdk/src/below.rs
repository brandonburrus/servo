//! How an agent is told of as one that another can start.
//!
//! It works in the session of the one above it, so some things can only be that one's. What
//! would not hold below is an error, because whoever wrote it relies on it.

use super::built_in::Kind;
use super::error::{Error, Result};
use super::options::Limits;
use super::{Key, Parts, SKILL};
use servo_agent_protocol::rpc::{DescribedAgent, DescribedSubagent};

/// Tell `told`, which is what Servo is told of `above`, of the agent `below`.
pub(super) fn describe(below: &Parts, above: &Parts, told: &mut DescribedAgent) -> Result<()> {
    let only_above = |what: &str| -> Result<()> {
        Err(Error::Invalid(format!(
            "the agent {} has {what} of its own, which only the agent above it can have",
            below.name
        )))
    };
    check(below, above).or_else(&only_above)?;
    let mut commands = Commands {
        told,
        names: Vec::new(),
    };
    for tool in &below.tools {
        let name = &tool.told().name;
        match above.tools.iter().find(|it| it.told().name == *name) {
            Some(same) if same.is(tool) => commands.shares(name),
            Some(_) => return only_above(&format!("another tool {name}")),
            None => {
                // One that two of them have is told once.
                let there = commands.told.tools.iter().any(|it| it.name == *name);
                match (there, above.tool_below(name)) {
                    (true, Some(same)) if !same.is(tool) => {
                        return only_above(&format!("another tool {name}"));
                    }
                    (true, _) => commands.shares(name),
                    (false, _) => {
                        commands.told.tools.push(tool.told().clone());
                        commands.adds(name);
                    }
                }
            }
        }
    }
    for part in &below.built_in {
        match &part.0 {
            Kind::Memory(memory) => {
                let same = |it: &Kind| matches!(it, Kind::Memory(above) if above == memory);
                if !above.built_in.iter().any(|it| same(&it.0)) {
                    return only_above("a memory");
                }
                commands.shares("memory");
            }
            Kind::Jobs => {
                if commands.told.has_command(super::built_in::JOB) {
                    commands.shares(super::built_in::JOB);
                } else {
                    let all = &mut commands.told.commands;
                    all.push(super::built_in::JOB.to_owned());
                    commands.adds(super::built_in::JOB);
                }
            }
            Kind::Web(web) => {
                let names = ["fetch"].into_iter();
                let names = names.chain(web.0.search.iter().map(|_| "search"));
                match &commands.told.web {
                    Some(there) if *there == web.0 => names.for_each(|it| commands.shares(it)),
                    Some(_) => return only_above("another Web"),
                    None => {
                        commands.told.web = Some(web.0.clone());
                        names.for_each(|it| commands.adds(it));
                    }
                }
            }
            Kind::Mcp(server) => {
                let is_plain = |part: &str| {
                    let fits = |it: char| it.is_ascii_lowercase() || it.is_ascii_digit();
                    !part.is_empty() && part.chars().all(fits)
                };
                if !server.0.name.split('-').all(is_plain) {
                    // Servo makes a command from any other name, which is not known here.
                    return Err(Error::Invalid(format!(
                        "the MCP server {:?} of the agent {} needs a name of lower-case letters, \
                         digits, and hyphens",
                        server.0.name, below.name
                    )));
                }
                let name = format!("mcp-{}", server.0.name);
                let servers = &mut commands.told.mcp_servers;
                match servers.iter().find(|it| it.name == server.0.name) {
                    Some(there) if *there == server.0 => commands.shares(&name),
                    Some(_) => return only_above(&format!("another MCP server {}", server.0.name)),
                    None => {
                        servers.push(server.0.clone());
                        commands.adds(&name);
                    }
                }
            }
            Kind::ContextFiles => return only_above("context files"),
        }
    }
    if !below.skills.is_empty() {
        commands.shares(SKILL);
    }
    let mut defined = DescribedSubagent::new(&below.name, &below.about, &below.instructions)
        .with_commands(Some(commands.names))
        .with_limits(below.limits.map(Limits::spend).unwrap_or_default())
        .with_read_only(below.shell.as_ref().is_some_and(|it| it.read_only));
    defined.model = Some(below.model.clone()).filter(|model| !model.is_empty());
    told.subagents.push(defined);
    Ok(())
}

/// What `below` has that holds for a whole session, where that is not what `above` has.
fn check(below: &Parts, above: &Parts) -> std::result::Result<(), &'static str> {
    let handlers = &below.handlers;
    let has_time = below.limits.and_then(|it| it.time).is_some();
    let is_key = match (&below.key, &above.key) {
        (Key::Usual, _) => true,
        (Key::Variable(one), Key::Variable(other)) => one == other,
        (Key::Given(one), Key::Given(other)) => one == other,
        _ => false,
    };
    let has_settings = below
        .settings
        .iter()
        .all(|(key, value)| above.settings.get(key) == Some(value));
    let is_shell = below.shell.as_ref().is_none_or(|shell| {
        let other = above.shell();
        shell.is_within(&other)
    });
    let rules = [
        (below.agents.is_empty(), "agents"),
        (below.hooks.is_empty(), "hooks"),
        (handlers.permission.is_none(), "an on_permission handler"),
        (handlers.question.is_none(), "an on_question handler"),
        (!has_time, "a limit of time"),
        (is_key, "a key"),
        (has_settings, "settings or permissions"),
        (is_shell, "a shell"),
        (below.home.is_none() || below.home == above.home, "a home"),
        (
            below.program.is_none() || below.program == above.program,
            "a servo",
        ),
        (
            below.skills.is_empty() || below.skills == above.skills,
            "skills",
        ),
    ];
    match rules.into_iter().find(|(holds, _)| !holds) {
        Some((_, what)) => Err(what),
        None => Ok(()),
    }
}

/// The commands that one agent below another has.
struct Commands<'a> {
    told: &'a mut DescribedAgent,
    names: Vec<String>,
}

impl Commands<'_> {
    /// It has `name`, which is there already.
    fn shares(&mut self, name: &str) {
        self.names.push(name.to_owned());
    }

    /// It has `name`, which the agent above it does not.
    fn adds(&mut self, name: &str) {
        self.names.push(name.to_owned());
        self.told.only_below.push(name.to_owned());
    }
}
