//! Every command-line verb, the spellings it answers to, and the page it opens.
//!
//! The parser and `servo help <path>` both resolve a word through this table, so a
//! spelling the parser accepts is a spelling the table declares and the inventory
//! test below can check: there is no way to ship an alias that help does not list.
//! The help pages themselves stay written out in [`crate::args`], because their
//! wording is product surface; the test holds the two to each other.

use std::ffi::OsString;

use crate::args::{Access, Fail, HelpTopic};

/// Whether a verb is available to a bash tool call.
///
/// Every verb carries this decision in the table below. A new verb chooses
/// explicitly whether an agent may invoke it; there is no default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AgentAccess {
    Allowed,
    Denied(Denial),
}

/// Why a verb is unavailable to a bash tool call, and the refusal it prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Denial {
    Interactive,
    SessionResume,
    Secret,
    Trust,
    Config,
    PluginToggle,
    McpAdmin,
    Undocumented,
}

impl Denial {
    pub(crate) fn fail(self) -> Fail {
        match self {
            Self::Interactive => Fail::new(
                "`servo` opens an interactive session, which is not available from a bash tool call",
                "use `servo run <task>` for a headless task",
            ),
            Self::SessionResume => Fail::new(
                "`servo session resume` opens the terminal frontend, which is not available from a \
                 bash tool call",
                "use `servo run --resume` to continue a session headlessly",
            ),
            Self::Secret => Fail::new(
                "`servo secret` is not available from a bash tool call",
                "ask a person to manage secrets, or use `servo run <task>`",
            ),
            Self::Trust => Fail::new(
                "`servo trust` is not available from a bash tool call",
                "ask a person to trust or revoke a project",
            ),
            Self::Config => Fail::new(
                "`servo config` is not available from a bash tool call",
                "ask a person to read or change the config",
            ),
            Self::PluginToggle => Fail::new(
                "`servo plugin enable|disable` is not available from a bash tool call",
                "ask a person to change plugins; `servo plugin ls` shows what is on",
            ),
            Self::McpAdmin => Fail::new(
                "`servo mcp add`, `rm`, `login`, and `approve` are not available from a bash tool call",
                "ask a person to change MCP servers; `servo mcp ls` and `servo mcp tools` show what is configured",
            ),
            Self::Undocumented => Fail::new(
                "`servo help` is not available from a bash tool call",
                "ask a person to check the command's documentation",
            ),
        }
    }
}

impl AgentAccess {
    /// The refusal for this decision under `access`, if any.
    pub(crate) fn refusal(self, access: Access) -> Option<Fail> {
        match self {
            Self::Allowed => None,
            Self::Denied(denial) => (access == Access::AgentBash).then(|| denial.fail()),
        }
    }
}

/// One verb: a command (`servo plugin`) or a sub-command (`servo plugin ls`).
pub(crate) struct Verb {
    /// The page that lists this verb: [`HelpTopic::Root`] for `servo <verb>`.
    pub(crate) parent: HelpTopic,
    /// The canonical spelling, the one help leads with.
    pub(crate) name: &'static str,
    /// Other spellings that run the same operation, in the order help names them.
    pub(crate) aliases: &'static [&'static str],
    /// The page `servo help <path>` and `servo <path> --help` open.
    pub(crate) topic: HelpTopic,
    /// Whether a bash tool call may invoke this verb or read its page.
    pub(crate) access: AgentAccess,
}

const fn verb(
    parent: HelpTopic,
    name: &'static str,
    aliases: &'static [&'static str],
    topic: HelpTopic,
    access: AgentAccess,
) -> Verb {
    Verb {
        parent,
        name,
        aliases,
        topic,
        access,
    }
}

/// The `ls` family: listing is spelled both ways wherever a command lists.
const LIST: &[&str] = &["list"];
/// The `rm` family: removing a stored thing by name.
const REMOVE: &[&str] = &["remove", "delete"];

/// Every verb the command line has. A new one is added here first.
pub(crate) const VERBS: &[Verb] = &[
    verb(
        HelpTopic::Root,
        "run",
        &[],
        HelpTopic::Run,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::Root,
        "session",
        &[],
        HelpTopic::Session,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::Root,
        "secret",
        &[],
        HelpTopic::Secret,
        AgentAccess::Denied(Denial::Secret),
    ),
    verb(
        HelpTopic::Root,
        "trust",
        &[],
        HelpTopic::Trust,
        AgentAccess::Denied(Denial::Trust),
    ),
    verb(
        HelpTopic::Root,
        "plugin",
        &[],
        HelpTopic::Plugin,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::Root,
        "sandbox",
        &[],
        HelpTopic::Sandbox,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::Root,
        "mcp",
        &[],
        HelpTopic::Mcp,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::Root,
        "skill",
        &[],
        HelpTopic::Skill,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::Root,
        "usage",
        &[],
        HelpTopic::Usage,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::Root,
        "config",
        &[],
        HelpTopic::Config,
        AgentAccess::Denied(Denial::Config),
    ),
    verb(
        HelpTopic::Root,
        "doctor",
        &[],
        HelpTopic::Doctor,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::Root,
        "help",
        &[],
        HelpTopic::Root,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::Session,
        "ls",
        LIST,
        HelpTopic::SessionLs,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::Session,
        "resume",
        &[],
        HelpTopic::SessionResume,
        AgentAccess::Denied(Denial::SessionResume),
    ),
    verb(
        HelpTopic::Session,
        "fork",
        &[],
        HelpTopic::SessionFork,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::Session,
        "rename",
        &[],
        HelpTopic::SessionRename,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::Session,
        "inspect",
        &[],
        HelpTopic::SessionInspect,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::SessionInspect,
        "request",
        &[],
        HelpTopic::SessionInspectRequest,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::SessionInspect,
        "response",
        &[],
        HelpTopic::SessionInspectResponse,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::Secret,
        "ls",
        LIST,
        HelpTopic::SecretLs,
        AgentAccess::Denied(Denial::Secret),
    ),
    verb(
        HelpTopic::Secret,
        "set",
        &[],
        HelpTopic::SecretSet,
        AgentAccess::Denied(Denial::Secret),
    ),
    verb(
        HelpTopic::Secret,
        "get",
        &[],
        HelpTopic::SecretGet,
        AgentAccess::Denied(Denial::Secret),
    ),
    verb(
        HelpTopic::Secret,
        "rm",
        REMOVE,
        HelpTopic::SecretRm,
        AgentAccess::Denied(Denial::Secret),
    ),
    verb(
        HelpTopic::Trust,
        "status",
        &[],
        HelpTopic::TrustStatus,
        AgentAccess::Denied(Denial::Trust),
    ),
    verb(
        HelpTopic::Trust,
        "grant",
        &[],
        HelpTopic::TrustGrant,
        AgentAccess::Denied(Denial::Trust),
    ),
    verb(
        HelpTopic::Trust,
        "revoke",
        &[],
        HelpTopic::TrustRevoke,
        AgentAccess::Denied(Denial::Trust),
    ),
    verb(
        HelpTopic::Plugin,
        "ls",
        LIST,
        HelpTopic::PluginLs,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::Plugin,
        "enable",
        &[],
        HelpTopic::PluginEnable,
        AgentAccess::Denied(Denial::PluginToggle),
    ),
    verb(
        HelpTopic::Plugin,
        "disable",
        &[],
        HelpTopic::PluginDisable,
        AgentAccess::Denied(Denial::PluginToggle),
    ),
    verb(
        HelpTopic::Sandbox,
        "status",
        &[],
        HelpTopic::SandboxStatus,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::Mcp,
        "ls",
        LIST,
        HelpTopic::McpLs,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::Mcp,
        "tools",
        &[],
        HelpTopic::McpTools,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::Mcp,
        "add",
        &[],
        HelpTopic::McpAdd,
        AgentAccess::Denied(Denial::McpAdmin),
    ),
    verb(
        HelpTopic::Mcp,
        "rm",
        REMOVE,
        HelpTopic::McpRm,
        AgentAccess::Denied(Denial::McpAdmin),
    ),
    verb(
        HelpTopic::Mcp,
        "login",
        &[],
        HelpTopic::McpLogin,
        AgentAccess::Denied(Denial::McpAdmin),
    ),
    verb(
        HelpTopic::Mcp,
        "approve",
        &[],
        HelpTopic::McpApprove,
        AgentAccess::Denied(Denial::McpAdmin),
    ),
    verb(
        HelpTopic::Skill,
        "ls",
        LIST,
        HelpTopic::SkillLs,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::Skill,
        "load",
        &[],
        HelpTopic::SkillLoad,
        AgentAccess::Allowed,
    ),
    verb(
        HelpTopic::Config,
        "get",
        &[],
        HelpTopic::ConfigGet,
        AgentAccess::Denied(Denial::Config),
    ),
    verb(
        HelpTopic::Config,
        "set",
        &[],
        HelpTopic::ConfigSet,
        AgentAccess::Denied(Denial::Config),
    ),
    verb(
        HelpTopic::Config,
        "ls",
        LIST,
        HelpTopic::ConfigList,
        AgentAccess::Denied(Denial::Config),
    ),
    verb(
        HelpTopic::Config,
        "unset",
        &[],
        HelpTopic::ConfigUnset,
        AgentAccess::Denied(Denial::Config),
    ),
    verb(
        HelpTopic::Config,
        "edit",
        &[],
        HelpTopic::ConfigEdit,
        AgentAccess::Denied(Denial::Config),
    ),
];

/// The verb `word` names under `parent`, by its own spelling or by an alias.
pub(crate) fn resolve(parent: HelpTopic, word: &str) -> Option<&'static Verb> {
    VERBS
        .iter()
        .find(|verb| verb.parent == parent && (verb.name == word || verb.aliases.contains(&word)))
}

/// The access decision a help page inherits from its verb.
pub(crate) fn topic_access(topic: HelpTopic) -> Option<AgentAccess> {
    VERBS
        .iter()
        .find(|verb| verb.topic == topic)
        .map(|verb| verb.access)
}

/// Refuse a denied verb path from the raw command line, before argument
/// parsing can answer with help or usage that names hidden sub-commands.
///
/// Only root options (`-c key=value`, `-cvalue`) may precede the verb. Once a
/// word resolves through [`VERBS`], a denied verb stops the scan immediately;
/// an unknown spelling or a flag leaves parsing to report the usage error.
pub(crate) fn denied_before_parse(access: Access, args: &[OsString]) -> Option<Fail> {
    if access != Access::AgentBash {
        return None;
    }
    let mut index = 0;
    let mut options_ended = false;
    let first = loop {
        let arg = args.get(index)?;
        index += 1;
        let word = arg.to_str()?;
        if !options_ended {
            if word == "--" {
                options_ended = true;
                continue;
            }
            if word == "-c" {
                args.get(index)?;
                index += 1;
                continue;
            }
            if word.starts_with("-c") && word.len() > 2 {
                continue;
            }
            if word.starts_with('-') {
                return None;
            }
        }
        break word;
    };
    let mut parent = HelpTopic::Root;
    let mut word = first;
    loop {
        let verb = resolve(parent, word)?;
        if let AgentAccess::Denied(denial) = verb.access {
            return Some(denial.fail());
        }
        parent = verb.topic;
        let next = loop {
            let arg = args.get(index)?;
            index += 1;
            let next = arg.to_str()?;
            if next == "--" && !options_ended {
                options_ended = true;
                continue;
            }
            break next;
        };
        if next.starts_with('-') {
            return None;
        }
        word = next;
    }
}

#[cfg(test)]
mod tests;
