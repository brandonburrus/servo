use std::collections::BTreeSet;
use std::ffi::OsString;

use servo_agent_core::{PluginSet, PluginSettings, ProjectConfigPolicy};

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
        let row = listed.iter().find(|row| row.name == verb.name);
        if !is_listed(verb) {
            if row.is_some() {
                problems.push(format!("`{label}` is for apps and is listed all the same"));
            }
            continue;
        }
        match row {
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

    let set = crate::blocking::block_on(PluginSet::load(
        &plugins::builtins(),
        &PluginSettings::default(),
        plugins::REQUIRED,
        "servo",
    ))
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
        parse: args::session_resume,
        help: "",
        needs: NOTHING,
        plugin: None,
        takes: NO_WORDS,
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
        parse: args::session_resume,
        help: "",
        needs: NOTHING,
        plugin: None,
        takes: NO_WORDS,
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
        HelpTopic::SessionSearch,
        HelpTopic::SessionResume,
        HelpTopic::SessionStop,
        HelpTopic::SessionSend,
        HelpTopic::SessionWait,
        HelpTopic::SessionFork,
        HelpTopic::SessionTake,
        HelpTopic::SessionRename,
        HelpTopic::SessionMove,
        HelpTopic::SessionKeep,
        HelpTopic::SessionExport,
        HelpTopic::SessionArchive,
        HelpTopic::SessionUnarchive,
        HelpTopic::SessionRm,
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
        HelpTopic::TrustLs,
        HelpTopic::Worktree,
        HelpTopic::WorktreeLs,
        HelpTopic::WorktreeRm,
        HelpTopic::Permissions,
        HelpTopic::PermissionsCheck,
        HelpTopic::Provider,
        HelpTopic::ProviderLs,
        HelpTopic::ProviderShow,
        HelpTopic::ProviderAdd,
        HelpTopic::ProviderRm,
        HelpTopic::ProviderTest,
        HelpTopic::Plugin,
        HelpTopic::PluginLs,
        HelpTopic::PluginEnable,
        HelpTopic::PluginAdd,
        HelpTopic::PluginUpdate,
        HelpTopic::PluginRm,
        HelpTopic::PluginNew,
        HelpTopic::PluginCheck,
        HelpTopic::PluginDisable,
        HelpTopic::Sandbox,
        HelpTopic::SandboxStatus,
        HelpTopic::Doctor,
        HelpTopic::Mcp,
        HelpTopic::McpLs,
        HelpTopic::McpTools,
        HelpTopic::McpAdd,
        HelpTopic::McpAddJson,
        HelpTopic::McpRm,
        HelpTopic::McpLogin,
        HelpTopic::McpLogout,
        HelpTopic::McpApprove,
        HelpTopic::McpEnable,
        HelpTopic::McpDisable,
        HelpTopic::Skill,
        HelpTopic::SkillLs,
        HelpTopic::SkillLoad,
        HelpTopic::Workflow,
        HelpTopic::WorkflowLs,
        HelpTopic::WorkflowShow,
        HelpTopic::WorkflowCheck,
        HelpTopic::WorkflowSetup,
        HelpTopic::Memory,
        HelpTopic::MemoryLs,
        HelpTopic::MemoryShow,
        HelpTopic::MemorySearch,
        HelpTopic::MemoryRm,
        HelpTopic::GitHub,
        HelpTopic::GitHubSignIn,
        HelpTopic::GitHubStatus,
        HelpTopic::GitHubSignOut,
        HelpTopic::Usage,
        HelpTopic::Storage,
        HelpTopic::StorageTrim,
        HelpTopic::Docs,
        HelpTopic::Completions,
        HelpTopic::Rpc,
        HelpTopic::Acp,
        HelpTopic::App,
        HelpTopic::Web,
        HelpTopic::WebPassword,
        HelpTopic::WebStatus,
        HelpTopic::WebForget,
        HelpTopic::Import,
        HelpTopic::Update,
        HelpTopic::Uninstall,
        HelpTopic::Config,
        HelpTopic::ConfigGet,
        HelpTopic::ConfigSet,
        HelpTopic::ConfigList,
        HelpTopic::ConfigUnset,
        HelpTopic::ConfigEdit,
        HelpTopic::Voice,
        HelpTopic::VoiceRm,
        HelpTopic::Automation,
        HelpTopic::AutomationLs,
        HelpTopic::AutomationShow,
        HelpTopic::AutomationAdd,
        HelpTopic::AutomationEnable,
        HelpTopic::AutomationDisable,
        HelpTopic::AutomationRun,
        HelpTopic::AutomationTest,
        HelpTopic::AutomationLog,
        HelpTopic::AutomationRm,
        HelpTopic::AutomationServe,
    ];
    let mut names = BTreeSet::new();
    for topic in &topics {
        // Exhaustive so a new help topic cannot miss the inventory below.
        let name = match topic {
            HelpTopic::Root => "root",
            HelpTopic::Run => "run",
            HelpTopic::Session => "session",
            HelpTopic::SessionLs => "session ls",
            HelpTopic::SessionSearch => "session search",
            HelpTopic::SessionResume => "session resume",
            HelpTopic::SessionStop => "session stop",
            HelpTopic::SessionSend => "session send",
            HelpTopic::SessionWait => "session wait",
            HelpTopic::SessionFork => "session fork",
            HelpTopic::SessionTake => "session take",
            HelpTopic::SessionRename => "session rename",
            HelpTopic::SessionMove => "session move",
            HelpTopic::SessionKeep => "session keep",
            HelpTopic::SessionExport => "session export",
            HelpTopic::SessionArchive => "session archive",
            HelpTopic::SessionUnarchive => "session unarchive",
            HelpTopic::SessionRm => "session rm",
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
            HelpTopic::TrustLs => "trust ls",
            HelpTopic::Worktree => "worktree",
            HelpTopic::WorktreeLs => "worktree ls",
            HelpTopic::WorktreeRm => "worktree rm",
            HelpTopic::Permissions => "permissions",
            HelpTopic::PermissionsCheck => "permissions check",
            HelpTopic::Provider => "provider",
            HelpTopic::ProviderLs => "provider ls",
            HelpTopic::ProviderShow => "provider show",
            HelpTopic::ProviderAdd => "provider add",
            HelpTopic::ProviderRm => "provider rm",
            HelpTopic::ProviderTest => "provider test",
            HelpTopic::Plugin => "plugin",
            HelpTopic::PluginLs => "plugin ls",
            HelpTopic::PluginEnable => "plugin enable",
            HelpTopic::PluginAdd => "plugin add",
            HelpTopic::PluginUpdate => "plugin update",
            HelpTopic::PluginRm => "plugin rm",
            HelpTopic::PluginNew => "plugin new",
            HelpTopic::PluginCheck => "plugin check",
            HelpTopic::PluginDisable => "plugin disable",
            HelpTopic::Sandbox => "sandbox",
            HelpTopic::SandboxStatus => "sandbox status",
            HelpTopic::Doctor => "doctor",
            HelpTopic::Mcp => "mcp",
            HelpTopic::McpLs => "mcp ls",
            HelpTopic::McpTools => "mcp tools",
            HelpTopic::McpAdd => "mcp add",
            HelpTopic::McpAddJson => "mcp add-json",
            HelpTopic::McpRm => "mcp rm",
            HelpTopic::McpLogin => "mcp login",
            HelpTopic::McpLogout => "mcp logout",
            HelpTopic::McpApprove => "mcp approve",
            HelpTopic::McpEnable => "mcp enable",
            HelpTopic::McpDisable => "mcp disable",
            HelpTopic::Skill => "skill",
            HelpTopic::SkillLs => "skill ls",
            HelpTopic::SkillLoad => "skill load",
            HelpTopic::Workflow => "workflow",
            HelpTopic::WorkflowLs => "workflow ls",
            HelpTopic::WorkflowShow => "workflow show",
            HelpTopic::WorkflowCheck => "workflow check",
            HelpTopic::WorkflowSetup => "workflow setup",
            HelpTopic::Memory => "memory",
            HelpTopic::MemoryLs => "memory ls",
            HelpTopic::MemoryShow => "memory show",
            HelpTopic::MemorySearch => "memory search",
            HelpTopic::MemoryRm => "memory rm",
            HelpTopic::GitHub => "github",
            HelpTopic::GitHubSignIn => "github sign-in",
            HelpTopic::GitHubStatus => "github status",
            HelpTopic::GitHubSignOut => "github sign-out",
            HelpTopic::Usage => "usage",
            HelpTopic::Storage => "storage",
            HelpTopic::StorageTrim => "storage trim",
            HelpTopic::Docs => "docs",
            HelpTopic::Completions => "completions",
            HelpTopic::Rpc => "rpc",
            HelpTopic::Acp => "acp",
            HelpTopic::App => "app",
            HelpTopic::Web => "web",
            HelpTopic::WebPassword => "web password",
            HelpTopic::WebStatus => "web status",
            HelpTopic::WebForget => "web forget",
            HelpTopic::Import => "import",
            HelpTopic::Update => "update",
            HelpTopic::Uninstall => "uninstall",
            HelpTopic::Config => "config",
            HelpTopic::ConfigGet => "config get",
            HelpTopic::ConfigSet => "config set",
            HelpTopic::ConfigList => "config list",
            HelpTopic::ConfigUnset => "config unset",
            HelpTopic::ConfigEdit => "config edit",
            HelpTopic::Voice => "voice",
            HelpTopic::VoiceRm => "voice rm",
            HelpTopic::Automation => "automation",
            HelpTopic::AutomationLs => "automation ls",
            HelpTopic::AutomationShow => "automation show",
            HelpTopic::AutomationAdd => "automation add",
            HelpTopic::AutomationEnable => "automation enable",
            HelpTopic::AutomationDisable => "automation disable",
            HelpTopic::AutomationRun => "automation run",
            HelpTopic::AutomationTest => "automation test",
            HelpTopic::AutomationLog => "automation log",
            HelpTopic::AutomationRm => "automation rm",
            HelpTopic::AutomationServe => "automation serve",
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

/// The command line that asked for `topic`'s page.
fn asked_for(topic: HelpTopic) -> args::Invocation {
    args::Invocation {
        overrides: Vec::new(),
        cwd: None,
        command: Command::Help(topic),
        verb: &BARE,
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
                    Access::AgentBash.denied(&asked_for(topic)).is_none(),
                    "{topic:?} is available"
                );
                assert!(!args::help(topic, Access::AgentBash).is_empty());
            }
            AgentAccess::Denied(denial) => {
                assert_eq!(
                    Access::AgentBash.denied(&asked_for(topic)),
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
        &["completions", "zsh"][..],
        &["help", "completions"][..],
        &["trust", "ls"][..],
        &["trust", "revoke", "/elsewhere"][..],
        &["config", "set", "sandbox.mode", "none"][..],
        &["plugin", "enable", "secrets"][..],
        &["help", "plugin", "enable"][..],
        &["mcp", "add"][..],
        &["mcp", "approve", "x", "--help"][..],
        &["-c", "x=y", "secret", "bogus"][..],
        &["-cx=y", "secret", "bogus"][..],
        &["--cwd", "sub", "secret", "bogus"][..],
        &["--cwd=sub", "-c", "x=y", "trust", "grant"][..],
        // Refused whatever follows, which an entry about `servo run` would miss.
        &["--cwd", "sub", "run", "task"][..],
        &["-c", "x=y", "--cwd=sub", "session", "ls"][..],
        &["--cwd", "sub", "--help"][..],
        &["--cwd"][..],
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
        &["session", "rename", "resume", "x"][..],
        &["run", "secret"][..],
        &["run", "--cwd", "sub", "task"][..],
        &["-c", "x=y", "run", "task"][..],
        &["-c"][..],
    ] {
        assert!(
            denied_before_parse(Access::AgentBash, &raw(argv)).is_none(),
            "{argv:?} should be left to the parser"
        );
    }
}

/// The problem and hint a command line is refused with, at parse.
fn refused(words: &[&str]) -> String {
    args::parse(words.iter().map(OsString::from))
        .expect_err("the line is refused")
        .message()
}

#[test]
fn an_unknown_sub_command_names_the_ones_the_command_has() {
    for (words, message) in [
        (
            &["session", "bogus"][..],
            "session bogus is not a sub-command (the sub-commands are ls, search, resume, \
             stop, send, wait, fork, take, move, export, archive, unarchive, keep, rm, rename, and inspect)",
        ),
        (
            &["secret", "bogus"][..],
            "secret bogus is not a sub-command (the sub-commands are ls, set, get, \
             and rm)",
        ),
        (
            &["mcp", "bogus"][..],
            "mcp bogus is not a sub-command (the sub-commands are ls, tools, add, add-json, \
             rm, login, logout, approve, enable, and disable)",
        ),
        (
            &["sandbox", "bogus"][..],
            "sandbox bogus is not a command (the command is status)",
        ),
        (
            &["skill", "bogus"][..],
            "skill bogus is not a sub-command (the sub-commands are ls and load)",
        ),
        (
            &["trust", "bogus"][..],
            "trust bogus is not a sub-command (the sub-commands are status, grant, \
             revoke, and ls)",
        ),
        (
            &["plugin", "bogus"][..],
            "plugin bogus is not a sub-command (the sub-commands are ls, enable, \
             disable, add, update, rm, new, and check)",
        ),
        (
            &["config", "bogus"][..],
            "config bogus is not a sub-command (the sub-commands are get, set, ls, \
             unset, and edit)",
        ),
        (
            &["session", "inspect", "bogus"][..],
            "session inspect bogus is not a subject (the subjects are --system-prompt, \
             request, and response)",
        ),
        (
            &["session", "inspect"][..],
            "session inspect needs a subject (the subjects are --system-prompt, \
             request, and response; see servo session inspect --help)",
        ),
        (
            &["secret", "--bogus"][..],
            "invalid option '--bogus' (options belong to a sub-command; see servo secret \
             --help)",
        ),
        (
            &["sandbox", "--bogus"][..],
            "invalid option '--bogus' (run servo --help, then servo <command> --help for \
             its options)",
        ),
        (
            &["bogus"][..],
            "bogus is not a command (run servo --help to see the commands)",
        ),
    ] {
        assert_eq!(refused(words), message, "{words:?}");
    }
}

#[test]
fn a_slip_in_a_name_is_answered_with_the_nearest() {
    for (words, hint) in [
        (&["sesion"][..], "did you mean session?"),
        (&["session", "lst"][..], "did you mean ls?"),
        (&["--resme"][..], "did you mean --resume?"),
        (&["run", "--modle", "x"][..], "did you mean --model?"),
        (&["session", "ls", "--jsno"][..], "did you mean --json?"),
    ] {
        let said = refused(words);
        assert!(said.contains(hint), "{words:?}: {said}");
    }
    for words in [&["something"][..], &["--something"][..]] {
        assert!(!refused(words).contains("did you mean"), "{words:?}");
    }
}

#[test]
fn an_agent_refusal_names_the_verbs_it_covers() {
    assert_eq!(
        Denial::PluginToggle.fail().message(),
        "servo plugin enable|disable|add|update|rm|new|check is not available from a bash tool call (ask the user \
         to change plugins; servo plugin ls shows what is on)"
    );
    assert_eq!(
        Denial::McpAdmin.fail().message(),
        "servo mcp add, add-json, rm, login, logout, approve, enable, and disable are not available from a \
         bash tool call (ask the user to change MCP servers; servo mcp ls and servo mcp tools show \
         what is configured)"
    );
}

/// Every way a verb's columns contradict one another or the build.
fn column_problems(verbs: &[Verb]) -> Vec<String> {
    let builtins: Vec<String> = plugins::builtins()
        .iter()
        .map(|plugin| plugin.manifest().id.to_string())
        .collect();
    let mut problems = Vec::new();
    for verb in verbs {
        let label = format!("{:?} `{}`", verb.parent, verb.name);
        if !verb.help.contains("Usage: servo") {
            problems.push(format!("{label} has no help page"));
        }
        if let Some(owner) = verb.plugin {
            if !builtins.iter().any(|id| id == owner.id) {
                problems.push(format!("{label} names no built-in plugin"));
            }
            if owner.off.is_some() && verb.needs.plugins.is_none() {
                problems.push(format!("{label} refuses a plugin it never loads"));
            }
        }
        if verb.needs.plugins.is_some() && verb.needs.trust == Trust::Unread {
            problems.push(format!("{label} loads plugins from config it never reads"));
        }
        if verb.needs.writes_config {
            if matches!(verb.access, AgentAccess::Allowed) {
                problems.push(format!("{label} lets an agent write the user config"));
            }
            if verbs
                .iter()
                .any(|child| child.parent == verb.topic && !child.needs.writes_config)
                && verb.topic != HelpTopic::Root
            {
                problems.push(format!("{label} writes config but not all of it does"));
            }
        }
    }
    problems
}

#[test]
fn every_verb_carries_a_page_and_needs_that_agree() {
    let problems = column_problems(VERBS);
    assert!(problems.is_empty(), "{}", problems.join("\n"));
    for verb in VERBS {
        assert_eq!(
            args::help(verb.topic, Access::Human),
            verb.help,
            "{:?}",
            verb.topic
        );
    }
}

#[test]
fn a_verb_without_a_page_or_with_contradicting_needs_is_reported() {
    let broken = [Verb {
        parent: HelpTopic::Secret,
        name: "wipe",
        aliases: &[],
        topic: HelpTopic::SecretRm,
        access: AgentAccess::Allowed,
        parse: args::session_resume,
        help: "",
        needs: Needs {
            plugins: Some(Load::Full),
            writes_config: true,
            ..NOTHING
        },
        plugin: Some(Owner {
            id: "nope",
            off: None,
        }),
        takes: NO_WORDS,
    }];
    let found = column_problems(&broken).join("\n");
    for expected in [
        "has no help page",
        "names no built-in plugin",
        "from config it never reads",
        "lets an agent write the user config",
    ] {
        assert!(found.contains(expected), "{expected}: {found}");
    }
}

/// One command line per verb, so a verb added without one fails here.
const LINES: &[&str] = &[
    "run task",
    "rpc",
    "acp",
    "acp --setup",
    "app",
    "web",
    "web --port 0",
    "web password --remove",
    "web status --json",
    "web forget --all",
    "web forget one",
    "session ls",
    "session search a",
    "session resume",
    "session stop a",
    "session send a b",
    "session wait a",
    "session fork a",
    "session take a",
    "session rename a b",
    "session inspect --system-prompt",
    "session inspect request a 1",
    "session inspect response a 1",
    "secret ls",
    "secret set a",
    "secret get a",
    "secret rm a",
    "trust status",
    "trust grant",
    "trust revoke",
    "trust ls",
    "worktree ls",
    "worktree rm quiet-otter",
    "permissions check ls",
    "provider ls",
    "provider show a",
    "provider add openai",
    "provider rm a",
    "provider test a",
    "session move 01ABC /elsewhere",
    "session keep 01ABC",
    "session export 01ABC --json --thinking --out session.jsonl",
    "session archive 01ABC 01ABD",
    "session unarchive 01ABC",
    "session rm 01ABC 01ABD --yes",
    "storage trim --dry-run",
    "plugin ls",
    "plugin enable a",
    "plugin disable a",
    "plugin add a/b",
    "plugin update",
    "plugin rm a",
    "plugin new a",
    "plugin check ./a",
    "sandbox status",
    "mcp ls",
    "mcp tools a",
    "mcp add a -- b",
    "mcp add-json a {}",
    "mcp rm a",
    "mcp login a",
    "mcp logout a",
    "mcp approve a",
    "mcp enable github",
    "mcp disable github",
    "skill ls",
    "skill load a",
    "workflow ls",
    "workflow show a",
    "workflow check a",
    "workflow setup a",
    "memory ls",
    "memory show a",
    "memory search a b",
    "memory rm a --everywhere",
    "github sign-in",
    "github status --json",
    "github sign-out",
    "usage",
    "config get a",
    "config set a b",
    "config ls",
    "config unset a",
    "config edit",
    "voice rm",
    "automation ls",
    "automation show a",
    "automation add a",
    "automation enable a",
    "automation disable a",
    "automation run a",
    "automation test a --json",
    "automation log a --limit 3",
    "automation rm a --yes",
    "automation serve",
    "doctor",
    "docs",
    "docs use/sessions",
    "docs --grep sandbox",
    "completions zsh",
    "import --dry-run",
    "update --check",
    "uninstall --dry-run",
];

/// The commands that only hand off to a sub-command when none is named.
const LISTS_BY_DEFAULT: &[(&str, &str)] = &[
    ("session", "session ls"),
    ("session --all", "session ls"),
    ("session --json", "session ls"),
    ("session --running", "session ls"),
    ("session --limit 3", "session ls"),
    ("secret", "secret ls"),
    ("secret --json", "secret ls"),
    ("trust", "trust status"),
    ("worktree", "worktree ls"),
    ("plugin", "plugin ls"),
    ("sandbox --json", "sandbox status"),
    ("mcp", "mcp ls"),
    ("skill", "skill ls"),
    ("workflow", "workflow ls"),
    ("memory", "memory ls"),
    ("github", "github status"),
    ("github --json", "github status"),
    ("config", "config ls"),
    ("config --json", "config ls"),
    ("config --resolved", "config ls"),
    ("automation", "automation ls"),
    ("automation --json", "automation ls"),
];

fn invoked(line: &str) -> args::Invocation {
    let mut invocation = args::parse_invocation(line.split_whitespace().map(OsString::from))
        .unwrap_or_else(|fail| panic!("{line}: {fail}"));
    invocation.browses(false);
    invocation
}

/// The words that name `verb`: `session inspect request`.
fn spelled(verb: &Verb) -> String {
    let mut path = path_to(verb.parent);
    path.push(verb.name);
    path.join(" ")
}

#[test]
fn every_command_line_reports_the_verb_it_ran() {
    for line in LINES {
        let named = spelled(invoked(line).verb);
        assert!(line.starts_with(&named), "{line} ran `{named}`");
    }
    for (line, ran) in LISTS_BY_DEFAULT {
        assert_eq!(spelled(invoked(line).verb), *ran, "{line}");
    }
    // Every verb that does work has a line: a group only hands off, `session
    // inspect` excepted, and `help` answers from the table.
    let covered: BTreeSet<String> = LINES
        .iter()
        .map(|line| spelled(invoked(line).verb))
        .collect();
    for verb in VERBS {
        let hands_off = verb.topic != HelpTopic::SessionInspect
            && VERBS.iter().any(|child| child.parent == verb.topic);
        if hands_off || verb.name == "help" {
            continue;
        }
        assert!(
            covered.contains(&spelled(verb)),
            "no line for {}",
            verb.name
        );
    }
}

#[test]
fn a_command_line_needs_what_its_verb_reads() {
    use ProjectConfigPolicy::{IgnoreUntrusted, RequireTrust, SkipUntrusted};
    let needs = |trust, plugins, runtime, writes_config| Needs {
        trust,
        plugins,
        runtime,
        writes_config,
    };
    let under = Trust::Under;
    let (full, listing) = (Some(Load::Full), Some(Load::Listing));
    for (line, expected) in [
        ("", needs(Trust::Ask, full, true, false)),
        ("session resume", needs(Trust::Ask, full, true, false)),
        ("run task", needs(under(RequireTrust), full, true, false)),
        (
            "session inspect --system-prompt",
            needs(under(RequireTrust), full, true, false),
        ),
        ("session inspect request a 1", NOTHING),
        ("session ls", NOTHING),
        ("trust grant", NOTHING),
        ("secret ls", needs(under(RequireTrust), full, false, false)),
        (
            "sandbox status",
            needs(under(RequireTrust), full, false, false),
        ),
        (
            "plugin ls",
            needs(under(RequireTrust), listing, false, false),
        ),
        (
            "plugin enable a",
            needs(under(RequireTrust), listing, false, true),
        ),
        ("skill ls", needs(under(RequireTrust), listing, true, false)),
        (
            "workflow ls",
            needs(under(RequireTrust), listing, true, false),
        ),
        (
            "usage",
            needs(under(IgnoreUntrusted), listing, false, false),
        ),
        ("mcp ls", needs(under(SkipUntrusted), listing, true, false)),
        (
            "mcp tools a",
            needs(under(SkipUntrusted), listing, true, false),
        ),
        (
            "mcp login a",
            needs(under(SkipUntrusted), listing, true, false),
        ),
        (
            "mcp add a -- b",
            needs(under(SkipUntrusted), listing, false, true),
        ),
        (
            "mcp add-json a -",
            needs(under(SkipUntrusted), listing, false, true),
        ),
        (
            "mcp logout a",
            needs(under(SkipUntrusted), listing, false, false),
        ),
        (
            "mcp rm a",
            needs(under(SkipUntrusted), listing, false, true),
        ),
        (
            "mcp approve a",
            needs(under(SkipUntrusted), listing, false, false),
        ),
        ("config get a", needs(Trust::Unread, None, false, true)),
        // What is in force takes the layers, and writes to none of them.
        (
            "config ls --resolved",
            needs(under(SkipUntrusted), None, false, false),
        ),
        (
            "config get --resolved a",
            needs(under(SkipUntrusted), None, false, false),
        ),
        ("config edit", needs(Trust::Unread, None, false, true)),
        ("doctor", needs(under(SkipUntrusted), None, false, false)),
        // A page or the version answers from the command line alone.
        ("config --help", NOTHING),
        ("run --help", NOTHING),
        ("--version", NOTHING),
    ] {
        assert_eq!(invoked(line).needs(), expected, "{line:?}");
    }
}

#[test]
fn only_a_verb_that_declares_one_gets_an_async_runtime() {
    assert!(crate::runtime(BARE.needs).is_ok());
    let fail = crate::runtime(NOTHING).expect_err("nothing declares a runtime");
    assert!(
        fail.message().contains("declares no async runtime"),
        "{fail}"
    );
}

#[test]
fn the_override_refusal_names_every_command_that_writes_the_user_config() {
    assert_eq!(
        overrides_refused().message(),
        "-c does not apply to servo config, servo import, servo mcp add|add-json|rm|enable|disable, servo plugin \
         enable|disable|add|update|rm, or servo provider add|rm (-c changes one run; these read and write the user config file)"
    );
}

/// Either would let a command act on a session as its owner does.
#[test]
fn a_command_can_neither_send_to_a_session_nor_wait_for_one() {
    for (line, problem) in [
        (
            "session send a b",
            "servo session send is not available from a bash tool call",
        ),
        ("rpc", "servo rpc is not available from a bash tool call"),
        ("acp", "servo acp is not available from a bash tool call"),
        ("web", "servo web is not available from a bash tool call"),
        (
            "session wait a",
            "servo session wait is not available from a bash tool call",
        ),
        (
            "session send --help",
            "servo session send is not available from a bash tool call",
        ),
    ] {
        let words: Vec<OsString> = line.split(' ').map(OsString::from).collect();
        let fail = denied_before_parse(Access::AgentBash, &words).expect(line);
        assert_eq!(fail.to_string(), problem, "{line}");
        assert!(denied_before_parse(Access::Human, &words).is_none());
    }
}
