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
mod tests {
    use std::collections::BTreeSet;
    use std::ffi::OsString;

    use servo_agent_core::{PluginSet, PluginSettings};

    use super::*;
    use crate::args::{self, Access, Command};
    use crate::plugins;

    /// Spellings that name one operation wherever a command has any of them: a verb
    /// that lists answers to both, and one that removes a stored thing to all three.
    const FAMILIES: &[&[&str]] = &[&["ls", "list"], &["rm", "remove", "delete"]];
    /// The same rule for the name a slash command is typed by.
    const SLASH_FAMILIES: &[&[&str]] = &[&["quit", "exit"]];

    fn parsed(words: &[&str]) -> Option<Command> {
        args::parse(words.iter().map(OsString::from)).ok()
    }

    /// The words that reach `topic`'s page from the root: `["session", "inspect"]`.
    fn path_to(topic: HelpTopic) -> Vec<&'static str> {
        let Some(verb) = VERBS
            .iter()
            .find(|verb| verb.topic == topic && topic != HelpTopic::Root)
        else {
            return Vec::new();
        };
        let mut path = path_to(verb.parent);
        path.push(verb.name);
        path
    }

    /// One problem per spelling of a family that `spellings` leaves out, when it
    /// holds any other spelling of that family.
    fn family_gaps(owner: &str, spellings: &[&str], families: &[&[&str]]) -> Vec<String> {
        let mut gaps = Vec::new();
        for family in families {
            let Some(held) = family.iter().find(|word| spellings.contains(word)) else {
                continue;
            };
            for wanted in family.iter().filter(|word| !spellings.contains(word)) {
                gaps.push(format!("{owner} answers to `{held}` but not `{wanted}`"));
            }
        }
        gaps
    }

    /// A page's text with its line breaks and runs of spaces collapsed, so a sentence
    /// that wraps still reads as one.
    fn unwrapped(page: &str) -> String {
        page.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// How a help row names its aliases: `(alias: list)`, `(aliases: remove, delete)`.
    fn alias_note(aliases: &[&str]) -> Option<String> {
        match aliases {
            [] => None,
            [only] => Some(format!("(alias: {only})")),
            many => Some(format!("(aliases: {})", many.join(", "))),
        }
    }

    /// The line a leaf page carries: ``Aliases: `remove`, `delete`.``
    fn alias_line(aliases: &[&str]) -> String {
        let spelled: Vec<String> = aliases.iter().map(|alias| format!("`{alias}`")).collect();
        format!("Aliases: {}.", spelled.join(", "))
    }

    /// One row of a help page's command list, its continuation lines joined on.
    struct Row {
        name: String,
        text: String,
    }

    /// The rows under a page's `Commands:`, `Sub-commands:`, or `Subjects:` heading.
    /// A row starts two columns in; anything deeper continues the one before it. Flag
    /// rows (`--system-prompt`) and `(none)` are not verbs.
    fn rows(page: &str) -> Vec<Row> {
        let mut rows: Vec<Row> = Vec::new();
        let mut inside = false;
        for line in page.lines() {
            if matches!(line, "Commands:" | "Sub-commands:" | "Subjects:") {
                inside = true;
                continue;
            }
            if !inside {
                continue;
            }
            if !line.starts_with("  ") {
                break;
            }
            if let Some(continued) = line.strip_prefix("   ") {
                if let Some(row) = rows.last_mut() {
                    row.text.push(' ');
                    row.text.push_str(continued.trim());
                }
                continue;
            }
            let text = line.trim().to_owned();
            let name = text
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .to_owned();
            rows.push(Row { name, text });
        }
        rows.retain(|row| !row.name.starts_with(['(', '-']));
        rows
    }

    /// A row without its usage (`<id>`, `[options]`, `[--at <turn>]`), which leaves
    /// the name, the help line, and the alias note.
    fn without_usage(text: &str) -> String {
        let mut depth = 0usize;
        let mut kept = String::new();
        for c in text.chars() {
            match c {
                '[' | '<' => depth += 1,
                ']' | '>' => depth = depth.saturating_sub(1),
                _ if depth == 0 => kept.push(c),
                _ => {}
            }
        }
        kept.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Every way `verbs` breaks the conventions: a family spelling that is missing, a
    /// spelling that does not open its page, a verb help does not list (or lists with
    /// no help line, or without its aliases), and a listed verb the table lacks.
    fn problems(verbs: &[Verb]) -> Vec<String> {
        let mut problems = Vec::new();
        let mut parents = BTreeSet::new();
        for verb in verbs {
            let path = path_to(verb.parent);
            let label = std::iter::once("servo")
                .chain(path.iter().copied())
                .chain([verb.name])
                .collect::<Vec<_>>()
                .join(" ");
            let mut spellings = vec![verb.name];
            spellings.extend(verb.aliases);
            problems.extend(family_gaps(&format!("`{label}`"), &spellings, FAMILIES));

            for spelling in &spellings {
                let mut asked = vec!["help"];
                asked.extend(&path);
                asked.push(spelling);
                if parsed(&asked) != Some(Command::Help(verb.topic)) {
                    problems.push(format!(
                        "`servo {}` does not open its page",
                        asked.join(" ")
                    ));
                }
                if verb.topic != HelpTopic::Root {
                    let mut flagged = path.clone();
                    flagged.push(spelling);
                    flagged.push("--help");
                    if parsed(&flagged) != Some(Command::Help(verb.topic)) {
                        problems.push(format!(
                            "`servo {}` does not open its page",
                            flagged.join(" ")
                        ));
                    }
                }
            }

            parents.insert(verb.parent as usize);
            let listed = rows(&args::help(verb.parent, Access::Human));
            match listed.iter().find(|row| row.name == verb.name) {
                None => problems.push(format!("`{label}` is not listed on its parent's page")),
                Some(row) => {
                    let note = alias_note(verb.aliases);
                    match &note {
                        Some(note) if !row.text.contains(note.as_str()) => {
                            problems.push(format!("`{label}` is listed without its `{note}` note"))
                        }
                        None if row.text.contains("(alias") => {
                            problems.push(format!("`{label}` is listed with aliases it lacks"));
                        }
                        _ => {}
                    }
                    let plain = without_usage(&row.text);
                    let help_line = plain
                        .strip_prefix(verb.name)
                        .unwrap_or(&plain)
                        .replace(note.as_deref().unwrap_or_default(), "");
                    if help_line.trim().is_empty() {
                        problems.push(format!("`{label}` has no help line"));
                    }
                }
            }
            if !verb.aliases.is_empty()
                && !unwrapped(&args::help(verb.topic, Access::Human))
                    .contains(&alias_line(verb.aliases))
            {
                problems.push(format!("`{label}`'s own page does not carry its aliases"));
            }
        }

        // The other direction: a page that lists a verb the table does not declare.
        for verb in verbs {
            if !parents.contains(&(verb.parent as usize)) {
                continue;
            }
            parents.remove(&(verb.parent as usize));
            let declared: BTreeSet<&str> = verbs
                .iter()
                .filter(|other| other.parent == verb.parent)
                .map(|other| other.name)
                .collect();
            for row in rows(&args::help(verb.parent, Access::Human)) {
                if !declared.contains(row.name.as_str()) {
                    problems.push(format!(
                        "help lists `{}` but the verb table has no such verb",
                        row.name
                    ));
                }
            }
        }
        problems
    }

    /// S378: the one inventory of every command-line verb and slash command. A verb
    /// the table lacks cannot be typed, so what the table says is what exists; this
    /// holds that to the conventions and to help, and does the same for the slash
    /// commands of the build this binary links.
    ///
    /// Ceiling: a slash command's sub-verbs (`/plugin list`) live in its own
    /// `run`, so only its name, aliases, and summary are inventoried here; each
    /// command's tests pin its sub-verb spellings. A defaulted `SlashCommand::verbs()`
    /// would let this enumerate them.
    #[test]
    fn every_command_has_its_conventional_aliases_and_a_help_line() {
        let mut problems = problems(VERBS);

        let set = PluginSet::load(
            &plugins::builtins(),
            &PluginSettings::default(),
            plugins::REQUIRED,
            "servo",
        )
        .expect("the build loads");
        let commands = plugins::commands(&set);
        assert!(
            !commands.is_empty(),
            "the build has slash commands to inventory"
        );
        for command in commands {
            let mut spellings = vec![command.name()];
            spellings.extend(command.aliases());
            let label = format!("`/{}`", command.name());
            problems.extend(family_gaps(&label, &spellings, SLASH_FAMILIES));
            if command.summary().trim().is_empty() {
                problems.push(format!("{label} has no summary for `/help`"));
            }
        }

        assert!(
            problems.is_empty(),
            "the command surface breaks its conventions:\n{}",
            problems.join("\n")
        );
    }

    /// A verb added with `remove` alone is the failure S378 exists to catch.
    #[test]
    fn a_verb_without_its_family_is_reported_with_what_it_lacks() {
        let lone = [Verb {
            parent: HelpTopic::Secret,
            name: "remove",
            aliases: &[],
            topic: HelpTopic::SecretRm,
            access: AgentAccess::Denied(Denial::Secret),
        }];
        let found = problems(&lone);
        for lacking in ["`rm`", "`delete`"] {
            assert!(
                found
                    .iter()
                    .any(|problem| problem.contains(lacking)
                        && problem.contains("answers to `remove`")),
                "{lacking} is reported: {found:?}"
            );
        }
    }

    /// A verb the parser would take but help never lists, and a help row with no
    /// verb behind it, are both undocumented spellings.
    #[test]
    fn a_verb_help_does_not_list_is_reported() {
        let unlisted = [Verb {
            parent: HelpTopic::Secret,
            name: "wipe",
            aliases: &[],
            topic: HelpTopic::SecretRm,
            access: AgentAccess::Denied(Denial::Secret),
        }];
        let found = problems(&unlisted);
        assert!(
            found
                .iter()
                .any(|problem| problem.contains("`servo secret wipe` is not listed")),
            "{found:?}"
        );
        assert!(
            found
                .iter()
                .any(|problem| problem.contains("help lists `ls` but the verb table")),
            "a listed verb with no table row is reported: {found:?}"
        );
    }

    #[test]
    fn a_family_is_held_to_whole_or_not_at_all() {
        assert!(family_gaps("x", &["ls", "list"], FAMILIES).is_empty());
        assert!(family_gaps("x", &["status"], FAMILIES).is_empty());
        assert_eq!(
            family_gaps("x", &["rm", "remove"], FAMILIES),
            ["x answers to `rm` but not `delete`"]
        );
        assert_eq!(
            family_gaps("/quit", &["quit"], SLASH_FAMILIES),
            ["/quit answers to `quit` but not `exit`"]
        );
    }

    #[test]
    fn a_help_row_is_read_with_its_continuation_and_without_its_usage() {
        let page = "Usage: servo session <cmd>\n\nSub-commands:\n  \
                    ls [options]       List sessions (alias: list)\n  \
                    fork <id> [--at <turn>]\n                     Copy a session\n\nOptions:\n";
        let listed = rows(page);
        assert_eq!(listed.len(), 2);
        assert_eq!(
            without_usage(&listed[0].text),
            "ls List sessions (alias: list)"
        );
        assert_eq!(listed[1].name, "fork");
        assert_eq!(without_usage(&listed[1].text), "fork Copy a session");
        assert_eq!(
            alias_note(&["remove", "delete"]).unwrap(),
            "(aliases: remove, delete)"
        );
        assert_eq!(alias_line(&["list"]), "Aliases: `list`.");
    }

    fn all_help_topics() -> Vec<HelpTopic> {
        let topics = vec![
            HelpTopic::Root,
            HelpTopic::Run,
            HelpTopic::Session,
            HelpTopic::SessionLs,
            HelpTopic::SessionResume,
            HelpTopic::SessionFork,
            HelpTopic::SessionRename,
            HelpTopic::SessionInspect,
            HelpTopic::SessionInspectRequest,
            HelpTopic::SessionInspectResponse,
            HelpTopic::Secret,
            HelpTopic::SecretLs,
            HelpTopic::SecretSet,
            HelpTopic::SecretGet,
            HelpTopic::SecretRm,
            HelpTopic::Trust,
            HelpTopic::TrustStatus,
            HelpTopic::TrustGrant,
            HelpTopic::TrustRevoke,
            HelpTopic::Plugin,
            HelpTopic::PluginLs,
            HelpTopic::PluginEnable,
            HelpTopic::PluginDisable,
            HelpTopic::Sandbox,
            HelpTopic::SandboxStatus,
            HelpTopic::Doctor,
            HelpTopic::Mcp,
            HelpTopic::McpLs,
            HelpTopic::McpTools,
            HelpTopic::McpAdd,
            HelpTopic::McpRm,
            HelpTopic::McpLogin,
            HelpTopic::McpApprove,
            HelpTopic::Skill,
            HelpTopic::SkillLs,
            HelpTopic::SkillLoad,
            HelpTopic::Usage,
            HelpTopic::Config,
            HelpTopic::ConfigGet,
            HelpTopic::ConfigSet,
            HelpTopic::ConfigList,
            HelpTopic::ConfigUnset,
            HelpTopic::ConfigEdit,
        ];
        let mut names = BTreeSet::new();
        for topic in &topics {
            // Exhaustive so a new help topic cannot miss the inventory below.
            let name = match topic {
                HelpTopic::Root => "root",
                HelpTopic::Run => "run",
                HelpTopic::Session => "session",
                HelpTopic::SessionLs => "session ls",
                HelpTopic::SessionResume => "session resume",
                HelpTopic::SessionFork => "session fork",
                HelpTopic::SessionRename => "session rename",
                HelpTopic::SessionInspect => "session inspect",
                HelpTopic::SessionInspectRequest => "session inspect request",
                HelpTopic::SessionInspectResponse => "session inspect response",
                HelpTopic::Secret => "secret",
                HelpTopic::SecretLs => "secret ls",
                HelpTopic::SecretSet => "secret set",
                HelpTopic::SecretGet => "secret get",
                HelpTopic::SecretRm => "secret rm",
                HelpTopic::Trust => "trust",
                HelpTopic::TrustStatus => "trust status",
                HelpTopic::TrustGrant => "trust grant",
                HelpTopic::TrustRevoke => "trust revoke",
                HelpTopic::Plugin => "plugin",
                HelpTopic::PluginLs => "plugin ls",
                HelpTopic::PluginEnable => "plugin enable",
                HelpTopic::PluginDisable => "plugin disable",
                HelpTopic::Sandbox => "sandbox",
                HelpTopic::SandboxStatus => "sandbox status",
                HelpTopic::Doctor => "doctor",
                HelpTopic::Mcp => "mcp",
                HelpTopic::McpLs => "mcp ls",
                HelpTopic::McpTools => "mcp tools",
                HelpTopic::McpAdd => "mcp add",
                HelpTopic::McpRm => "mcp rm",
                HelpTopic::McpLogin => "mcp login",
                HelpTopic::McpApprove => "mcp approve",
                HelpTopic::Skill => "skill",
                HelpTopic::SkillLs => "skill ls",
                HelpTopic::SkillLoad => "skill load",
                HelpTopic::Usage => "usage",
                HelpTopic::Config => "config",
                HelpTopic::ConfigGet => "config get",
                HelpTopic::ConfigSet => "config set",
                HelpTopic::ConfigList => "config list",
                HelpTopic::ConfigUnset => "config unset",
                HelpTopic::ConfigEdit => "config edit",
            };
            assert!(names.insert(name), "duplicate help topic: {name}");
        }
        topics
    }

    #[test]
    fn every_help_topic_has_one_verb_access_decision() {
        for topic in all_help_topics() {
            let owners: Vec<&Verb> = VERBS.iter().filter(|verb| verb.topic == topic).collect();
            assert_eq!(
                owners.len(),
                1,
                "help topic {topic:?} must be owned by exactly one verb, found {}",
                owners.len()
            );
            assert_eq!(topic_access(topic), Some(owners[0].access));
        }
        for verb in VERBS {
            assert!(
                all_help_topics().contains(&verb.topic),
                "verb `{}` opens an unknown help topic",
                verb.name
            );
        }
    }

    #[test]
    fn help_pages_and_help_commands_follow_each_topics_access_decision() {
        for topic in all_help_topics() {
            let decision = topic_access(topic).expect("every topic has a verb");
            let human_page = args::help(topic, Access::Human);
            assert!(!human_page.is_empty(), "{topic:?} has no page");
            match decision {
                AgentAccess::Allowed => {
                    assert!(
                        Access::AgentBash.denied(&Command::Help(topic)).is_none(),
                        "{topic:?} is available"
                    );
                    assert!(!args::help(topic, Access::AgentBash).is_empty());
                }
                AgentAccess::Denied(denial) => {
                    assert_eq!(
                        Access::AgentBash.denied(&Command::Help(topic)),
                        Some(denial.fail()),
                        "{topic:?} must be refused"
                    );
                    assert_eq!(
                        args::help(topic, Access::AgentBash),
                        "",
                        "{topic:?} must not leak a hidden page"
                    );
                }
            }
        }
    }

    fn raw(words: &[&str]) -> Vec<OsString> {
        words.iter().map(OsString::from).collect()
    }

    #[test]
    fn an_agent_bash_call_is_refused_before_parsing_a_denied_verb_path() {
        for argv in [
            &["session", "resume", "--help"][..],
            &["help", "session", "resume"][..],
            &["secret", "bogus"][..],
            &["help", "secret"][..],
            &["trust", "status"][..],
            &["config", "set", "sandbox.mode", "none"][..],
            &["plugin", "enable", "secrets"][..],
            &["help", "plugin", "enable"][..],
            &["mcp", "add"][..],
            &["mcp", "approve", "x", "--help"][..],
            &["-c", "x=y", "secret", "bogus"][..],
            &["-cx=y", "secret", "bogus"][..],
            &["--", "secret", "bogus"][..],
            &["--", "help", "session", "resume"][..],
            &["help", "--", "session", "resume"][..],
            &["session", "--", "resume"][..],
        ] {
            let fail = denied_before_parse(Access::AgentBash, &raw(argv))
                .unwrap_or_else(|| panic!("{argv:?} should be refused before parsing"));
            assert!(
                fail.to_string()
                    .contains("not available from a bash tool call"),
                "{argv:?}: {fail}"
            );
            assert!(
                denied_before_parse(Access::Human, &raw(argv)).is_none(),
                "a person may run {argv:?}"
            );
        }
    }

    #[test]
    fn the_before_parse_gate_leaves_allowed_and_possible_commands_to_the_parser() {
        for argv in [
            &["session", "ls", "--help"][..],
            &["plugin", "ls"][..],
            &["mcp", "ls"][..],
            &["mcp", "tools", "x"][..],
            &["run", "--approve", "never", "task"][..],
            &["help", "usage"][..],
            &["--help"][..],
            &["--version"][..],
            &["session", "fork", "resume"][..],
            &["run", "secret"][..],
            &["-c", "x=y", "run", "task"][..],
            &["-c"][..],
        ] {
            assert!(
                denied_before_parse(Access::AgentBash, &raw(argv)).is_none(),
                "{argv:?} should be left to the parser"
            );
        }
    }
}
