//! Every command-line verb: the spellings it answers to, how it is parsed, the
//! page it opens, who may run it, and what it loads before it answers.
//!
//! The parser, `servo help <path>`, the agent-bash gate, the `-c` refusal, and
//! the plugin loader all read this table, so a new verb is one entry here, its
//! parser and page in [`crate::args`], and the handler for the command it makes.
//! The page wording is product surface; the inventory tests hold the table and
//! the pages to each other.

use std::ffi::OsString;

use servo_agent_core::ProjectConfigPolicy;
use servo_agent_plugin_sdk::{Registering, nearest};

use crate::args::{
    self, Access, AutomationArgs, Command, ConfigArgs, Fail, GitHubArgs, HelpTopic, McpArgs,
    MemoryArgs, PluginArgs, ProviderArgs, SandboxArgs, SecretArgs, SecretSub, SkillArgs, TrustArgs,
    WorktreeArgs,
};
use crate::completions;
use crate::takes::{
    self, AGENT, APIS, ATTACH, BASE, CWD, EFFORT, FORK, FROM, IMPORT_FROM, JSON, LISTS_SESSIONS,
    MODEL, NAME, NO_WORDS, NO_WORKTREE, ONLY_JSON, PERMISSION_MODE, PERMISSIONS, PLUGIN, PROMPT,
    READ_ONLY, RESUME, SCOPE, SESSIONS, SIMPLE, Takes, Value, always, switch, takes,
};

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
    SessionStop,
    SessionSend,
    SessionWait,
    Secret,
    Trust,
    WorktreeRm,
    Automation,
    PermissionsCheck,
    Provider,
    SessionFork,
    SessionTake,
    SessionMove,
    SessionKeep,
    SessionArchive,
    SessionRm,
    SessionExport,
    SessionSearch,
    StorageTrim,
    Config,
    PluginToggle,
    McpAdmin,
    Voice,
    Memory,
    WorkflowSetup,
    GitHub,
    Completions,
    Rpc,
    Acp,
    App,
    Web,
    Update,
    Import,
    Uninstall,
    Undocumented,
}

impl Denial {
    /// The names of the verbs refused for this reason, in table order.
    fn verbs(self) -> impl Iterator<Item = &'static str> {
        VERBS
            .iter()
            .filter(move |verb| verb.access == AgentAccess::Denied(self))
            .map(|verb| verb.name)
    }

    pub(crate) fn fail(self) -> Fail {
        match self {
            Self::Interactive => Fail::new(
                "servo opens an interactive session, which is not available from a bash tool call",
                "use servo run <task> for a headless task",
            ),
            Self::SessionResume => Fail::new(
                "servo session resume opens the terminal frontend, which is not available from a \
                 bash tool call",
                "use servo run --resume to continue a session headlessly",
            ),
            Self::SessionStop => Fail::new(
                "servo session stop is not available from a bash tool call",
                "ask the user to stop the session; servo session ls --running lists what runs",
            ),
            Self::SessionSend => Fail::new(
                "servo session send is not available from a bash tool call",
                "ask the user to write to the session; an agent of yours reads agent send",
            ),
            Self::SessionWait => Fail::new(
                "servo session wait is not available from a bash tool call",
                "servo session ls --running lists what runs",
            ),
            Self::Secret => Fail::new(
                "servo secret is not available from a bash tool call",
                "ask the user to manage secrets, or use servo run <task>",
            ),
            Self::Trust => Fail::new(
                "servo trust is not available from a bash tool call",
                "ask the user to trust or revoke a project",
            ),
            Self::WorktreeRm => Fail::new(
                "servo worktree rm is not available from a bash tool call",
                "ask the user to remove worktrees; servo worktree ls lists them",
            ),
            Self::Automation => Fail::new(
                format!(
                    "servo automation {} is not available from a bash tool call",
                    self.verbs().collect::<Vec<_>>().join("|")
                ),
                "run automation propose or automation enable to ask the user; automation ls lists \
                 what there is",
            ),
            Self::PermissionsCheck => Fail::new(
                "servo permissions is not available from a bash tool call",
                "ask the user what the permission rules would decide",
            ),
            Self::Provider => Fail::new(
                format!(
                    "servo provider {} is not available from a bash tool call",
                    self.verbs().collect::<Vec<_>>().join("|")
                ),
                "ask the user to change or test providers; servo provider ls lists them",
            ),
            Self::SessionFork => Fail::new(
                "servo session fork is not available from a bash tool call",
                "ask the user to fork the session, which makes a git worktree for it",
            ),
            Self::SessionTake => Fail::new(
                "servo session take is not available from a bash tool call",
                "ask the user to bring the changes of a fork back",
            ),
            Self::SessionMove => Fail::new(
                "servo session move is not available from a bash tool call",
                "ask the user to move the session; it decides which files the session gets",
            ),
            Self::SessionKeep => Fail::new(
                "servo session keep is not available from a bash tool call",
                "ask the user which sessions to keep",
            ),
            Self::SessionArchive => Fail::new(
                format!(
                    "servo session {} is not available from a bash tool call",
                    self.verbs().collect::<Vec<_>>().join("|")
                ),
                "ask the user which sessions to archive or bring back",
            ),
            Self::SessionRm => Fail::new(
                "servo session rm is not available from a bash tool call",
                "ask the user to delete the session",
            ),
            Self::SessionExport => Fail::new(
                "servo session export is not available from a bash tool call",
                "ask the user to export the session",
            ),
            Self::SessionSearch => Fail::new(
                "servo session search is not available from a bash tool call",
                "ask the user to look through earlier sessions",
            ),
            Self::StorageTrim => Fail::new(
                "servo storage trim is not available from a bash tool call",
                "ask the user to free the space; servo storage shows what takes it",
            ),
            Self::Config => Fail::new(
                "servo config is not available from a bash tool call",
                "ask the user to read or change the config",
            ),
            Self::PluginToggle => Fail::new(
                format!(
                    "servo plugin {} is not available from a bash tool call",
                    self.verbs().collect::<Vec<_>>().join("|")
                ),
                "ask the user to change plugins; servo plugin ls shows what is on",
            ),
            Self::McpAdmin => {
                let named: Vec<String> = self
                    .verbs()
                    .enumerate()
                    .map(|(at, name)| match at {
                        0 => format!("servo mcp {name}"),
                        _ => name.to_string(),
                    })
                    .collect();
                Fail::new(
                    format!(
                        "{} are not available from a bash tool call",
                        series(&named, "and")
                    ),
                    "ask the user to change MCP servers; servo mcp ls and servo mcp tools show what is configured",
                )
            }
            Self::Voice => Fail::new(
                "voice input is not available from a bash tool call",
                "ask the user to use it, or to remove its model",
            ),
            Self::Memory => Fail::new(
                "servo memory is not available from a bash tool call",
                "the memory command is: memory --help",
            ),
            Self::WorkflowSetup => Fail::new(
                "servo workflow setup is not available from a bash tool call",
                "start the workflow with workflow start, which sets it up first",
            ),
            Self::GitHub => Fail::new(
                "servo github is not available from a bash tool call",
                "ask a person to sign in to GitHub",
            ),
            Self::Completions => Fail::new(
                "servo completions is not available from a bash tool call",
                "ask the user to set up completions in their shell",
            ),
            Self::Acp => Fail::new(
                "servo acp is not available from a bash tool call",
                "use servo run <task> for a headless task",
            ),
            Self::App => Fail::new(
                "servo app is not available from a bash tool call",
                "ask the user to run it, which opens a window on their screen",
            ),
            Self::Web => Fail::new(
                "servo web is not available from a bash tool call",
                "ask the user to run it; its link signs a browser in as them",
            ),
            Self::Rpc => Fail::new(
                "servo rpc is not available from a bash tool call",
                "use servo run <task> for a headless task",
            ),
            Self::Update => Fail::new(
                "servo update is not available from a bash tool call",
                "ask the user to update servo",
            ),
            Self::Import => Fail::new(
                "servo import is not available from a bash tool call",
                "ask the user to run it, or /import",
            ),
            Self::Uninstall => Fail::new(
                "servo uninstall is not available from a bash tool call",
                "ask the user to remove servo",
            ),
            Self::Undocumented => Fail::new(
                "servo help is not available from a bash tool call",
                "ask the user to check the command's documentation",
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

/// How a verb treats project config.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Trust {
    /// Reads no project config.
    Unread,
    /// Reads it under this policy.
    Under(ProjectConfigPolicy),
    /// Asks a person about an untrusted project first, then reads under the
    /// answer.
    Ask,
}

/// How a verb's plugin set is registered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Load {
    /// Every program a plugin names has to be able to run.
    Full,
    /// The same, for a session that reloads.
    Again(Registering),
    /// For listing, toggling, and reading: a missing program is not fatal.
    Listing,
}

/// What a command line loads before it answers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Needs {
    pub(crate) trust: Trust,
    /// `None` for a verb that registers no plugin set of its own.
    pub(crate) plugins: Option<Load>,
    /// Whether the command drives async work.
    pub(crate) runtime: bool,
    /// The verb reads or writes the user config file itself, so `-c`, which
    /// changes one run, does not apply to it.
    pub(crate) writes_config: bool,
}

impl Needs {
    /// The trust policy of a verb that reads project config without asking.
    pub(crate) fn policy(self) -> Result<ProjectConfigPolicy, Fail> {
        match self.trust {
            Trust::Under(policy) => Ok(policy),
            Trust::Unread | Trust::Ask => Err(Fail::new(
                "this command declares no trust policy",
                "this is a bug in servo",
            )),
        }
    }

    /// How a verb that registers a plugin set registers it.
    pub(crate) fn plugin_set(self) -> Result<Load, Fail> {
        self.plugins.ok_or_else(|| {
            Fail::new(
                "this command declares no plugin set",
                "this is a bug in servo",
            )
        })
    }
}

/// A command that answers from its arguments, or from stores it opens itself.
pub(crate) const NOTHING: Needs = Needs {
    trust: Trust::Unread,
    plugins: None,
    runtime: false,
    writes_config: false,
};

const fn under(policy: ProjectConfigPolicy, plugins: Load) -> Needs {
    Needs {
        trust: Trust::Under(policy),
        plugins: Some(plugins),
        ..NOTHING
    }
}

/// The terminal surface, which asks about an untrusted project before it loads.
const SURFACE: Needs = Needs {
    trust: Trust::Ask,
    plugins: Some(Load::Full),
    runtime: true,
    ..NOTHING
};
/// A run, and the prompt one would send.
const RUN: Needs = Needs {
    runtime: true,
    ..under(ProjectConfigPolicy::RequireTrust, Load::Full)
};
/// One plugin's command, which needs that plugin able to work.
const PLUGIN_COMMAND: Needs = under(ProjectConfigPolicy::RequireTrust, Load::Full);
/// Listing and toggling plugins, which has to work on a config that needs repair.
pub(crate) const PLUGIN_ADMIN: Needs = under(ProjectConfigPolicy::RequireTrust, Load::Listing);
const PLUGIN_TOGGLE: Needs = Needs {
    writes_config: true,
    ..PLUGIN_ADMIN
};
/// Installing and removing Agent Plugins, which no project has a say in.
const PACKAGES: Needs = Needs {
    writes_config: true,
    ..NOTHING
};
const CATALOG: Needs = Needs {
    runtime: true,
    ..PLUGIN_ADMIN
};
/// A report reads stored records and the user's prices, so a project that is not
/// trusted is left out rather than refused: there is nothing in it to ask about.
const USAGE_REPORT: Needs = under(ProjectConfigPolicy::IgnoreUntrusted, Load::Listing);
/// The storage settings are the person's alone, so nothing of a project is asked about.
const STORAGE: Needs = Needs {
    trust: Trust::Under(ProjectConfigPolicy::IgnoreUntrusted),
    ..NOTHING
};
/// `servo mcp` skips and reports an untrusted project's servers.
const MCP_APPROVE: Needs = under(ProjectConfigPolicy::SkipUntrusted, Load::Listing);
const MCP_CONNECT: Needs = Needs {
    runtime: true,
    ..MCP_APPROVE
};
const MCP_EDIT: Needs = Needs {
    writes_config: true,
    ..MCP_APPROVE
};
const USER_CONFIG: Needs = Needs {
    writes_config: true,
    ..NOTHING
};
/// A worktree is the person's own, so an untrusted project's settings are left out.
const WORKTREE_ADMIN: Needs = under(ProjectConfigPolicy::SkipUntrusted, Load::Listing);
/// Automations are the person's own, and no project has a say in them.
const AUTOMATIONS_ADMIN: Needs = under(ProjectConfigPolicy::UserOnly, Load::Listing);
/// A check reads config as a session in this folder would, an untrusted project's
/// restrictions included, and may have to resolve files.
const PERMISSION_CHECK: Needs = Needs {
    runtime: true,
    ..under(ProjectConfigPolicy::SkipUntrusted, Load::Listing)
};
/// Testing a provider needs the plugins that implement its API and hold its key.
/// None of what it reads can come from a project, so an untrusted one is left out.
const PROVIDER_TEST: Needs = Needs {
    runtime: true,
    ..under(ProjectConfigPolicy::SkipUntrusted, Load::Full)
};
/// The sign-in to GitHub, which no project has a say in.
const GITHUB_ACCOUNT: Needs = Needs {
    runtime: true,
    ..under(ProjectConfigPolicy::UserOnly, Load::Listing)
};
const PROVIDER_LIST: Needs = under(ProjectConfigPolicy::SkipUntrusted, Load::Listing);
const PROVIDER_EDIT: Needs = Needs {
    writes_config: true,
    ..PROVIDER_TEST
};
/// `servo doctor` collects every plugin problem itself instead of loading a set.
const DIAGNOSIS: Needs = Needs {
    trust: Trust::Under(ProjectConfigPolicy::SkipUntrusted),
    ..NOTHING
};

/// `servo config ls|get --resolved` reads every layer, `-c` among them, where the same
/// verbs without the flag read the user file.
pub(crate) const RESOLVED_CONFIG: Needs = DIAGNOSIS;

/// The plugin a verb is the command line of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Owner {
    pub(crate) id: &'static str,
    /// What the verb says when the settings turned the plugin off, or `None`
    /// for a verb that answers without it.
    pub(crate) off: Option<&'static str>,
}

const SECRETS: Option<Owner> = Some(Owner {
    id: "secrets",
    off: Some("the secrets plugin is disabled, so no secret store is available"),
});
const SKILLS: Option<Owner> = Some(Owner {
    id: servo_agent_plugin_skills::PLUGIN_ID,
    off: Some("the skills plugin is off, so there are no skills to list or load"),
});
const WORKFLOWS: Option<Owner> = Some(Owner {
    id: servo_agent_plugin_workflows::ID,
    off: Some("the workflows plugin is off, so there are no workflows to list or check"),
});
const MEMORY: Option<Owner> = Some(Owner {
    id: servo_agent_plugin_memory::ID,
    off: Some("the memory plugin is off, so there are no memories"),
});
const GITHUB: Option<Owner> = Some(Owner {
    id: servo_agent_plugin_github::ID,
    off: Some("the github plugin is off, so nothing here uses GitHub"),
});
pub(crate) const BUDGETING: Option<Owner> = Some(Owner {
    id: servo_agent_plugin_budgeting::PLUGIN_ID,
    off: Some("the budgeting plugin is off, so there is no usage report"),
});
/// `servo mcp` keeps working with the plugin off.
const MCP: Option<Owner> = Some(Owner {
    id: "mcp",
    off: None,
});
const WORKTREE: Option<Owner> = Some(Owner {
    id: servo_agent_plugin_worktree::ID,
    off: Some("the worktree plugin is off, so servo lists and removes no worktrees"),
});
pub(crate) const AUTOMATIONS: Option<Owner> = Some(Owner {
    id: servo_agent_plugin_automations::PLUGIN_ID,
    off: Some("the automations plugin is off, so none of your automations runs"),
});
const SANDBOX: Option<Owner> = Some(Owner {
    id: servo_agent_plugin_sandbox::PLUGIN_ID,
    off: None,
});

/// One verb: a command (`servo plugin`) or a sub-command (`servo plugin ls`).
#[derive(Debug)]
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
    /// Reads the rest of the command line after the verb.
    pub(crate) parse: args::Parse,
    /// The text of the verb's page.
    pub(crate) help: &'static str,
    /// What the command loads before it answers.
    pub(crate) needs: Needs,
    /// The plugin the verb fronts, when it fronts one.
    pub(crate) plugin: Option<Owner>,
    /// The words and flags that follow the verb, for shell completions.
    pub(crate) takes: Takes,
}

/// A verb is its place in the command line.
impl PartialEq for Verb {
    fn eq(&self, other: &Self) -> bool {
        self.parent == other.parent && self.name == other.name
    }
}

impl Eq for Verb {}

/// The `ls` family: listing is spelled both ways wherever a command lists.
const LIST: &[&str] = &["list"];
/// The `rm` family: removing a stored thing by name.
const REMOVE: &[&str] = &["remove", "delete"];

const ALLOWED: AgentAccess = AgentAccess::Allowed;

const fn denied(denial: Denial) -> AgentAccess {
    AgentAccess::Denied(denial)
}

/// Bare `servo`, which has no word to resolve: the terminal frontend.
pub(crate) static BARE: Verb = Verb {
    parent: HelpTopic::Root,
    name: "",
    aliases: &[],
    topic: HelpTopic::Root,
    access: denied(Denial::Interactive),
    parse: |_| Ok(Command::Tui(Box::default())),
    help: args::ROOT_HELP,
    needs: SURFACE,
    plugin: None,
    takes: takes(
        &[],
        &[
            always(&["-c"], Value::Text),
            CWD,
            always(&["--on"], Value::Text),
            RESUME,
            SESSIONS,
            PROMPT,
            PERMISSIONS,
            MODEL,
            EFFORT,
            takes::WORKTREE,
            NO_WORKTREE,
            BASE,
            FORK,
            AGENT,
            ATTACH,
            NAME,
            READ_ONLY,
            SIMPLE,
            PLUGIN,
            switch(&["--version", "-V"]),
        ],
    ),
};

/// Every verb the command line has. A new one is added here first.
pub(crate) const VERBS: &[Verb] = &[
    Verb {
        parent: HelpTopic::Root,
        name: "run",
        aliases: &[],
        topic: HelpTopic::Run,
        access: ALLOWED,
        parse: args::run_args,
        help: args::RUN_HELP,
        needs: RUN,
        plugin: None,
        takes: takes(
            &[Value::Text],
            &[
                CWD,
                JSON,
                ATTACH,
                switch(&["--no-stream", "-N"]),
                always(&["--output-schema", "-O"], Value::File),
                always(&["--max-requests"], Value::Text),
                always(&["--max-tokens"], Value::Text),
                always(&["--max-cost"], Value::Text),
                always(&["--max-time", "-t"], Value::Text),
                always(
                    &["--bash-verbosity", "-v"],
                    Value::OneOf(&["description", "command", "output"]),
                ),
                switch(&["--quiet", "-q"]),
                AGENT,
                always(&["--workflow"], Value::Workflow),
                always(&["--input"], Value::Text),
                MODEL,
                EFFORT,
                RESUME,
                switch(&["--no-session"]),
                takes::WORKTREE,
                NO_WORKTREE,
                BASE,
                FORK,
                READ_ONLY,
                SIMPLE,
                PLUGIN,
                switch(&["--trust"]),
                always(&["--allow"], Value::Text),
                always(&["--deny"], Value::Text),
                always(&["--approve"], Value::OneOf(&["never", "always"])),
                PERMISSIONS,
                always(&["--on-ask"], Value::OneOf(&["refuse", "fail", "wait"])),
                FROM,
                NAME,
                switch(&["--detach", "-d"]),
            ],
        ),
    },
    Verb {
        parent: HelpTopic::Root,
        name: "session",
        aliases: &[],
        topic: HelpTopic::Session,
        access: ALLOWED,
        parse: args::session,
        help: args::SESSION_HELP,
        needs: NOTHING,
        plugin: None,
        takes: LISTS_SESSIONS,
    },
    Verb {
        parent: HelpTopic::Root,
        name: "github",
        aliases: &[],
        topic: HelpTopic::GitHub,
        access: denied(Denial::GitHub),
        parse: |line| args::group(line, "status", &["json"]),
        help: args::GITHUB_HELP,
        needs: GITHUB_ACCOUNT,
        plugin: GITHUB,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Root,
        name: "secret",
        aliases: &[],
        topic: HelpTopic::Secret,
        access: denied(Denial::Secret),
        parse: |line| args::group(line, "ls", &["json"]),
        help: args::SECRET_HELP,
        needs: PLUGIN_COMMAND,
        plugin: SECRETS,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Root,
        name: "trust",
        aliases: &[],
        topic: HelpTopic::Trust,
        access: denied(Denial::Trust),
        parse: |line| args::group(line, "status", &["json"]),
        help: args::TRUST_HELP,
        needs: NOTHING,
        plugin: None,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Root,
        name: "worktree",
        aliases: &[],
        topic: HelpTopic::Worktree,
        access: ALLOWED,
        parse: |line| args::group(line, "ls", &["json"]),
        help: args::WORKTREE_HELP,
        needs: WORKTREE_ADMIN,
        plugin: WORKTREE,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Worktree,
        name: "ls",
        aliases: LIST,
        topic: HelpTopic::WorktreeLs,
        access: ALLOWED,
        parse: |line| args::json_only(line, |json| Command::Worktree(WorktreeArgs::Ls { json })),
        help: args::WORKTREE_LS_HELP,
        needs: WORKTREE_ADMIN,
        plugin: WORKTREE,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Worktree,
        name: "rm",
        aliases: REMOVE,
        topic: HelpTopic::WorktreeRm,
        access: denied(Denial::WorktreeRm),
        parse: args::worktree_rm,
        help: args::WORKTREE_RM_HELP,
        needs: WORKTREE_ADMIN,
        plugin: WORKTREE,
        takes: takes(&[Value::Worktree], &[switch(&["--yes", "-y"])]),
    },
    Verb {
        parent: HelpTopic::Root,
        name: "automation",
        aliases: &[],
        topic: HelpTopic::Automation,
        access: ALLOWED,
        parse: |line| args::group(line, "ls", &["json"]),
        help: args::AUTOMATION_HELP,
        needs: AUTOMATIONS_ADMIN,
        plugin: AUTOMATIONS,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Automation,
        name: "ls",
        aliases: LIST,
        topic: HelpTopic::AutomationLs,
        access: ALLOWED,
        parse: |line| {
            args::json_only(line, |json| {
                Command::Automation(AutomationArgs::Ls { json })
            })
        },
        help: args::AUTOMATION_LS_HELP,
        needs: AUTOMATIONS_ADMIN,
        plugin: AUTOMATIONS,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Automation,
        name: "show",
        aliases: &[],
        topic: HelpTopic::AutomationShow,
        access: ALLOWED,
        parse: args::automation_show,
        help: args::AUTOMATION_SHOW_HELP,
        needs: AUTOMATIONS_ADMIN,
        plugin: AUTOMATIONS,
        takes: takes(&[Value::Automation], &[JSON]),
    },
    Verb {
        parent: HelpTopic::Automation,
        name: "add",
        aliases: &[],
        topic: HelpTopic::AutomationAdd,
        access: denied(Denial::Automation),
        parse: |line| args::automation_named(line, |name| AutomationArgs::Add { name }),
        help: args::AUTOMATION_ADD_HELP,
        needs: AUTOMATIONS_ADMIN,
        plugin: AUTOMATIONS,
        takes: takes(&[Value::Text], &[]),
    },
    Verb {
        parent: HelpTopic::Automation,
        name: "enable",
        aliases: &[],
        topic: HelpTopic::AutomationEnable,
        access: denied(Denial::Automation),
        parse: |line| args::automation_named(line, |name| AutomationArgs::Enable { name }),
        help: args::AUTOMATION_ENABLE_HELP,
        needs: AUTOMATIONS_ADMIN,
        plugin: AUTOMATIONS,
        takes: takes(&[Value::Automation], &[]),
    },
    Verb {
        parent: HelpTopic::Automation,
        name: "disable",
        aliases: &[],
        topic: HelpTopic::AutomationDisable,
        access: denied(Denial::Automation),
        parse: |line| args::automation_named(line, |name| AutomationArgs::Disable { name }),
        help: args::AUTOMATION_DISABLE_HELP,
        needs: AUTOMATIONS_ADMIN,
        plugin: AUTOMATIONS,
        takes: takes(&[Value::Automation], &[]),
    },
    Verb {
        parent: HelpTopic::Automation,
        name: "run",
        aliases: &[],
        topic: HelpTopic::AutomationRun,
        access: denied(Denial::Automation),
        parse: |line| args::automation_named(line, |name| AutomationArgs::Run { name }),
        help: args::AUTOMATION_RUN_HELP,
        needs: AUTOMATIONS_ADMIN,
        plugin: AUTOMATIONS,
        takes: takes(&[Value::Automation], &[]),
    },
    Verb {
        parent: HelpTopic::Automation,
        name: "test",
        aliases: &[],
        topic: HelpTopic::AutomationTest,
        access: denied(Denial::Automation),
        parse: args::automation_test,
        help: args::AUTOMATION_TEST_HELP,
        needs: AUTOMATIONS_ADMIN,
        plugin: AUTOMATIONS,
        takes: takes(&[Value::Automation], &[JSON]),
    },
    Verb {
        parent: HelpTopic::Automation,
        name: "log",
        aliases: &[],
        topic: HelpTopic::AutomationLog,
        access: denied(Denial::Automation),
        parse: args::automation_log,
        help: args::AUTOMATION_LOG_HELP,
        needs: AUTOMATIONS_ADMIN,
        plugin: AUTOMATIONS,
        takes: takes(
            &[Value::Automation],
            &[always(&["--limit", "-l"], Value::Text), JSON],
        ),
    },
    Verb {
        parent: HelpTopic::Automation,
        name: "rm",
        aliases: REMOVE,
        topic: HelpTopic::AutomationRm,
        access: denied(Denial::Automation),
        parse: args::automation_rm,
        help: args::AUTOMATION_RM_HELP,
        needs: AUTOMATIONS_ADMIN,
        plugin: AUTOMATIONS,
        takes: takes(&[Value::Automation], &[switch(&["--yes", "-y"])]),
    },
    Verb {
        parent: HelpTopic::Automation,
        name: "serve",
        aliases: &[],
        topic: HelpTopic::AutomationServe,
        access: denied(Denial::Automation),
        parse: |line| args::no_arguments(line, Command::Automation(AutomationArgs::Serve)),
        help: args::AUTOMATION_SERVE_HELP,
        needs: AUTOMATIONS_ADMIN,
        plugin: AUTOMATIONS,
        takes: NO_WORDS,
    },
    Verb {
        parent: HelpTopic::Root,
        name: "permissions",
        aliases: &[],
        topic: HelpTopic::Permissions,
        access: denied(Denial::PermissionsCheck),
        parse: |line| args::group(line, "check", &[]),
        help: args::PERMISSIONS_HELP,
        needs: NOTHING,
        plugin: None,
        takes: NO_WORDS,
    },
    Verb {
        parent: HelpTopic::Permissions,
        name: "check",
        aliases: &[],
        topic: HelpTopic::PermissionsCheck,
        access: denied(Denial::PermissionsCheck),
        parse: args::permissions_check,
        help: args::PERMISSIONS_CHECK_HELP,
        needs: PERMISSION_CHECK,
        plugin: None,
        takes: takes(
            &[Value::Text],
            &[always(&["--mode", "-P"], PERMISSION_MODE), JSON],
        ),
    },
    Verb {
        parent: HelpTopic::Root,
        name: "provider",
        aliases: &[],
        topic: HelpTopic::Provider,
        access: ALLOWED,
        parse: |line| args::group(line, "ls", &[]),
        help: args::PROVIDER_HELP,
        needs: PROVIDER_LIST,
        plugin: None,
        takes: NO_WORDS,
    },
    Verb {
        parent: HelpTopic::Provider,
        name: "ls",
        aliases: LIST,
        topic: HelpTopic::ProviderLs,
        access: ALLOWED,
        parse: args::provider_ls,
        help: args::PROVIDER_LS_HELP,
        needs: PROVIDER_LIST,
        plugin: None,
        takes: NO_WORDS,
    },
    Verb {
        parent: HelpTopic::Provider,
        name: "show",
        aliases: &[],
        topic: HelpTopic::ProviderShow,
        access: ALLOWED,
        parse: |line| args::provider_named(line, |name| ProviderArgs::Show { name }),
        help: args::PROVIDER_SHOW_HELP,
        needs: PROVIDER_LIST,
        plugin: None,
        takes: takes(&[Value::Provider], &[]),
    },
    Verb {
        parent: HelpTopic::Provider,
        name: "add",
        aliases: &[],
        topic: HelpTopic::ProviderAdd,
        access: denied(Denial::Provider),
        parse: args::provider_add,
        help: args::PROVIDER_ADD_HELP,
        needs: PROVIDER_EDIT,
        plugin: None,
        takes: takes(
            &[Value::Preset],
            &[
                NAME,
                always(&["--api"], APIS),
                always(&["--model", "-m"], Value::Text),
                switch(&["--default"]),
                switch(&["--reviewer"]),
                always(&["--key-env", "-k"], Value::Text),
                switch(&["--key-stdin"]),
                switch(&["--no-check"]),
            ],
        ),
    },
    Verb {
        parent: HelpTopic::Provider,
        name: "rm",
        aliases: REMOVE,
        topic: HelpTopic::ProviderRm,
        access: denied(Denial::Provider),
        parse: |line| args::provider_named(line, |name| ProviderArgs::Rm { name }),
        help: args::PROVIDER_RM_HELP,
        needs: PROVIDER_EDIT,
        plugin: None,
        takes: takes(&[Value::Provider], &[]),
    },
    Verb {
        parent: HelpTopic::Provider,
        name: "test",
        aliases: &[],
        topic: HelpTopic::ProviderTest,
        access: denied(Denial::Provider),
        parse: args::provider_test,
        help: args::PROVIDER_TEST_HELP,
        needs: PROVIDER_TEST,
        plugin: None,
        takes: takes(&[Value::Provider], &[switch(&["--probe"])]),
    },
    Verb {
        parent: HelpTopic::Root,
        name: "plugin",
        aliases: &[],
        topic: HelpTopic::Plugin,
        access: ALLOWED,
        parse: |line| args::group(line, "ls", &["json"]),
        help: args::PLUGIN_HELP,
        needs: PLUGIN_ADMIN,
        plugin: None,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Root,
        name: "sandbox",
        aliases: &[],
        topic: HelpTopic::Sandbox,
        access: ALLOWED,
        parse: |line| args::group(line, "status", &["json"]),
        help: args::SANDBOX_HELP,
        needs: PLUGIN_COMMAND,
        plugin: SANDBOX,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Root,
        name: "mcp",
        aliases: &[],
        topic: HelpTopic::Mcp,
        access: ALLOWED,
        parse: |line| args::group(line, "ls", &["json"]),
        help: args::MCP_HELP,
        needs: MCP_CONNECT,
        plugin: MCP,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Root,
        name: "skill",
        aliases: &[],
        topic: HelpTopic::Skill,
        access: ALLOWED,
        parse: |line| args::group(line, "ls", &["json"]),
        help: args::SKILL_HELP,
        needs: CATALOG,
        plugin: SKILLS,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Root,
        name: "workflow",
        aliases: &[],
        topic: HelpTopic::Workflow,
        access: ALLOWED,
        parse: |line| args::group(line, "ls", &["json"]),
        help: args::WORKFLOW_HELP,
        needs: CATALOG,
        plugin: WORKFLOWS,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Root,
        name: "memory",
        aliases: &[],
        topic: HelpTopic::Memory,
        access: denied(Denial::Memory),
        parse: |line| args::group(line, "ls", &["json"]),
        help: args::MEMORY_HELP,
        needs: PLUGIN_ADMIN,
        plugin: MEMORY,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Root,
        name: "usage",
        aliases: &[],
        topic: HelpTopic::Usage,
        access: ALLOWED,
        parse: args::usage_args,
        help: args::USAGE_HELP,
        needs: USAGE_REPORT,
        plugin: BUDGETING,
        takes: takes(
            &[],
            &[
                always(&["--session", "-s"], Value::Session),
                switch(&["--here", "-H"]),
                always(&["--since", "-D"], Value::Text),
                JSON,
            ],
        ),
    },
    Verb {
        parent: HelpTopic::Root,
        name: "storage",
        aliases: &[],
        topic: HelpTopic::Storage,
        access: ALLOWED,
        parse: args::storage,
        help: args::STORAGE_HELP,
        needs: STORAGE,
        plugin: None,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Storage,
        name: "trim",
        aliases: &[],
        topic: HelpTopic::StorageTrim,
        access: denied(Denial::StorageTrim),
        parse: args::storage_trim,
        help: args::STORAGE_TRIM_HELP,
        needs: STORAGE,
        plugin: None,
        takes: takes(
            &[Value::OneOf(crate::storage::KINDS)],
            &[
                switch(&["--dry-run"]),
                switch(&["--yes", "-y"]),
                always(&["--older-than"], Value::Text),
                always(&["--session", "-s"], Value::Session),
            ],
        ),
    },
    Verb {
        parent: HelpTopic::Root,
        name: "config",
        aliases: &[],
        topic: HelpTopic::Config,
        access: denied(Denial::Config),
        parse: |line| args::group(line, "ls", &["json", "resolved"]),
        help: args::CONFIG_HELP,
        needs: USER_CONFIG,
        plugin: None,
        takes: takes(&[], &[JSON, switch(&["--resolved"])]),
    },
    Verb {
        parent: HelpTopic::Root,
        name: "voice",
        aliases: &[],
        topic: HelpTopic::Voice,
        access: denied(Denial::Voice),
        parse: args::voice,
        help: args::VOICE_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[], &[]),
    },
    Verb {
        parent: HelpTopic::Voice,
        name: "rm",
        aliases: REMOVE,
        topic: HelpTopic::VoiceRm,
        access: denied(Denial::Voice),
        parse: |line| args::no_arguments(line, Command::VoiceRm),
        help: args::VOICE_RM_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[], &[]),
    },
    Verb {
        parent: HelpTopic::Root,
        name: "doctor",
        aliases: &[],
        topic: HelpTopic::Doctor,
        access: ALLOWED,
        parse: args::doctor_args,
        help: args::DOCTOR_HELP,
        needs: DIAGNOSIS,
        plugin: None,
        takes: takes(&[], &[JSON, switch(&["--diagnostic", "-d"])]),
    },
    Verb {
        parent: HelpTopic::Root,
        name: "docs",
        aliases: &[],
        topic: HelpTopic::Docs,
        access: ALLOWED,
        parse: args::docs_args,
        help: args::DOCS_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[Value::Page], &[always(&["--grep", "-g"], Value::Text)]),
    },
    Verb {
        parent: HelpTopic::Root,
        name: "completions",
        aliases: &[],
        topic: HelpTopic::Completions,
        access: denied(Denial::Completions),
        parse: args::completions_args,
        help: args::COMPLETIONS_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[Value::OneOf(completions::SHELLS)], &[]),
    },
    Verb {
        parent: HelpTopic::Root,
        name: "rpc",
        aliases: &[],
        topic: HelpTopic::Rpc,
        access: denied(Denial::Rpc),
        parse: args::rpc,
        help: args::RPC_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[], &[PLUGIN]),
    },
    Verb {
        parent: HelpTopic::Root,
        name: "acp",
        aliases: &[],
        topic: HelpTopic::Acp,
        access: denied(Denial::Acp),
        parse: args::acp_args,
        help: args::ACP_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[], &[switch(&["--setup"])]),
    },
    Verb {
        parent: HelpTopic::Root,
        name: "app",
        aliases: &[],
        topic: HelpTopic::App,
        access: denied(Denial::App),
        parse: |line| args::no_arguments(line, Command::App),
        help: args::APP_HELP,
        needs: NOTHING,
        plugin: None,
        takes: NO_WORDS,
    },
    Verb {
        parent: HelpTopic::Root,
        name: "web",
        aliases: &[],
        topic: HelpTopic::Web,
        access: denied(Denial::Web),
        parse: args::web,
        help: args::WEB_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[], &[always(&["--port"], Value::Text), PLUGIN]),
    },
    Verb {
        parent: HelpTopic::Web,
        name: "password",
        aliases: &[],
        topic: HelpTopic::WebPassword,
        access: denied(Denial::Web),
        parse: args::web_password,
        help: args::WEB_PASSWORD_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[], &[switch(&["--remove"])]),
    },
    Verb {
        parent: HelpTopic::Web,
        name: "status",
        aliases: &[],
        topic: HelpTopic::WebStatus,
        access: denied(Denial::Web),
        parse: args::web_status,
        help: args::WEB_STATUS_HELP,
        needs: NOTHING,
        plugin: None,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Web,
        name: "forget",
        aliases: &[],
        topic: HelpTopic::WebForget,
        access: denied(Denial::Web),
        parse: args::web_forget,
        help: args::WEB_FORGET_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[Value::Text], &[switch(&["--all"])]),
    },
    Verb {
        parent: HelpTopic::Root,
        name: "import",
        aliases: &[],
        topic: HelpTopic::Import,
        access: denied(Denial::Import),
        parse: args::import,
        help: args::IMPORT_HELP,
        needs: PROVIDER_EDIT,
        plugin: None,
        takes: takes(
            &[IMPORT_FROM],
            &[switch(&["--dry-run"]), switch(&["--yes", "-y"])],
        ),
    },
    Verb {
        parent: HelpTopic::Root,
        name: "update",
        aliases: &[],
        topic: HelpTopic::Update,
        access: denied(Denial::Update),
        parse: args::update,
        help: args::UPDATE_HELP,
        needs: Needs {
            runtime: true,
            ..NOTHING
        },
        plugin: None,
        takes: takes(
            &[],
            &[
                switch(&["--check"]),
                always(&["--version", "-V"], Value::Text),
                switch(&["--yes", "-y"]),
                JSON,
            ],
        ),
    },
    Verb {
        parent: HelpTopic::Root,
        name: "uninstall",
        aliases: &[],
        topic: HelpTopic::Uninstall,
        access: denied(Denial::Uninstall),
        parse: args::uninstall,
        help: args::UNINSTALL_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(
            &[],
            &[
                switch(&["--data"]),
                switch(&["--dry-run"]),
                switch(&["--yes", "-y"]),
            ],
        ),
    },
    Verb {
        parent: HelpTopic::Root,
        name: "help",
        aliases: &[],
        topic: HelpTopic::Root,
        access: ALLOWED,
        parse: args::help_args,
        help: args::ROOT_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[Value::Command], &[]),
    },
    Verb {
        parent: HelpTopic::Session,
        name: "ls",
        aliases: LIST,
        topic: HelpTopic::SessionLs,
        access: ALLOWED,
        parse: args::session_ls,
        help: args::SESSION_LS_HELP,
        needs: NOTHING,
        plugin: None,
        takes: LISTS_SESSIONS,
    },
    Verb {
        parent: HelpTopic::Session,
        name: "search",
        aliases: &[],
        topic: HelpTopic::SessionSearch,
        access: denied(Denial::SessionSearch),
        parse: args::session_search,
        help: args::SESSION_SEARCH_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(
            &[Value::Text],
            &[
                switch(&["--here", "-H"]),
                always(&["--since", "-D"], Value::Text),
                always(&["--limit", "-l"], Value::Text),
                JSON,
            ],
        ),
    },
    Verb {
        parent: HelpTopic::Session,
        name: "resume",
        aliases: &[],
        topic: HelpTopic::SessionResume,
        access: denied(Denial::SessionResume),
        parse: args::session_resume,
        help: args::SESSION_RESUME_HELP,
        needs: SURFACE,
        plugin: None,
        takes: takes(
            &[Value::Session],
            &[
                MODEL,
                EFFORT,
                PERMISSIONS,
                PROMPT,
                FORK,
                AGENT,
                ATTACH,
                READ_ONLY,
                SIMPLE,
                PLUGIN,
                BASE,
                always(&["--on"], Value::Text),
            ],
        ),
    },
    Verb {
        parent: HelpTopic::Session,
        name: "stop",
        aliases: &[],
        topic: HelpTopic::SessionStop,
        access: denied(Denial::SessionStop),
        parse: args::session_stop,
        help: args::SESSION_STOP_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[Value::Session], &[switch(&["--all", "-a"])]),
    },
    Verb {
        parent: HelpTopic::Session,
        name: "send",
        aliases: &[],
        topic: HelpTopic::SessionSend,
        access: denied(Denial::SessionSend),
        parse: args::session_send,
        help: args::SESSION_SEND_HELP,
        needs: RUN,
        plugin: None,
        takes: takes(
            &[Value::Session, Value::Text],
            &[switch(&["--steer"]), ATTACH, FROM, switch(&["--wait"])],
        ),
    },
    Verb {
        parent: HelpTopic::Session,
        name: "wait",
        aliases: &[],
        topic: HelpTopic::SessionWait,
        access: denied(Denial::SessionWait),
        parse: args::session_wait,
        help: args::SESSION_WAIT_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(
            &[Value::Session],
            &[
                always(&["--timeout", "-t"], Value::Text),
                switch(&["--progress"]),
                JSON,
            ],
        ),
    },
    Verb {
        parent: HelpTopic::Session,
        name: "fork",
        aliases: &[],
        topic: HelpTopic::SessionFork,
        access: denied(Denial::SessionFork),
        parse: args::session_fork,
        help: args::SESSION_FORK_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(
            &[Value::Session],
            &[
                always(&["--at"], Value::Text),
                switch(&["--here", "-H"]),
                always(&["--files"], Value::OneOf(&["turn", "now"])),
            ],
        ),
    },
    Verb {
        parent: HelpTopic::Session,
        name: "take",
        aliases: &[],
        topic: HelpTopic::SessionTake,
        access: denied(Denial::SessionTake),
        parse: args::session_take,
        help: args::SESSION_TAKE_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(
            &[Value::Session],
            &[switch(&["--yes", "-y"]), switch(&["--undo"])],
        ),
    },
    Verb {
        parent: HelpTopic::Session,
        name: "move",
        aliases: &[],
        topic: HelpTopic::SessionMove,
        access: denied(Denial::SessionMove),
        parse: args::session_move,
        help: args::SESSION_MOVE_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[Value::Session, Value::Dir], &[]),
    },
    Verb {
        parent: HelpTopic::Session,
        name: "export",
        aliases: &[],
        topic: HelpTopic::SessionExport,
        access: denied(Denial::SessionExport),
        parse: args::session_export,
        help: args::SESSION_EXPORT_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(
            &[Value::Session],
            &[
                always(&["--out", "-o"], Value::File),
                JSON,
                switch(&["--thinking"]),
            ],
        ),
    },
    Verb {
        parent: HelpTopic::Session,
        name: "archive",
        aliases: &[],
        topic: HelpTopic::SessionArchive,
        access: denied(Denial::SessionArchive),
        parse: args::session_archive,
        help: args::SESSION_ARCHIVE_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[Value::Session], &[]),
    },
    Verb {
        parent: HelpTopic::Session,
        name: "unarchive",
        aliases: &[],
        topic: HelpTopic::SessionUnarchive,
        access: denied(Denial::SessionArchive),
        parse: args::session_unarchive,
        help: args::SESSION_UNARCHIVE_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[Value::Archived], &[]),
    },
    Verb {
        parent: HelpTopic::Session,
        name: "keep",
        aliases: &[],
        topic: HelpTopic::SessionKeep,
        access: denied(Denial::SessionKeep),
        parse: args::session_keep,
        help: args::SESSION_KEEP_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[Value::Session], &[switch(&["--off"])]),
    },
    Verb {
        parent: HelpTopic::Session,
        name: "rm",
        aliases: &["remove", "delete"],
        topic: HelpTopic::SessionRm,
        access: denied(Denial::SessionRm),
        parse: args::session_rm,
        help: args::SESSION_RM_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[Value::Session], &[switch(&["--yes", "-y"])]),
    },
    Verb {
        parent: HelpTopic::Session,
        name: "rename",
        aliases: &[],
        topic: HelpTopic::SessionRename,
        access: ALLOWED,
        parse: args::session_rename,
        help: args::SESSION_RENAME_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[Value::Session], &[switch(&["--current"])]),
    },
    Verb {
        parent: HelpTopic::Session,
        name: "inspect",
        aliases: &[],
        topic: HelpTopic::SessionInspect,
        access: ALLOWED,
        parse: args::session_inspect,
        help: args::SESSION_INSPECT_HELP,
        needs: RUN,
        plugin: None,
        takes: takes(&[], &[switch(&["--system-prompt"]), JSON]),
    },
    Verb {
        parent: HelpTopic::SessionInspect,
        name: "request",
        aliases: &[],
        topic: HelpTopic::SessionInspectRequest,
        access: ALLOWED,
        parse: args::inspect_event,
        help: args::SESSION_INSPECT_REQUEST_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[Value::Session], &[]),
    },
    Verb {
        parent: HelpTopic::SessionInspect,
        name: "response",
        aliases: &[],
        topic: HelpTopic::SessionInspectResponse,
        access: ALLOWED,
        parse: args::inspect_event,
        help: args::SESSION_INSPECT_RESPONSE_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[Value::Session], &[JSON]),
    },
    Verb {
        parent: HelpTopic::Secret,
        name: "ls",
        aliases: LIST,
        topic: HelpTopic::SecretLs,
        access: denied(Denial::Secret),
        parse: |line| args::json_only(line, |json| Command::Secret(SecretArgs::Ls { json })),
        help: args::SECRET_LS_HELP,
        needs: PLUGIN_COMMAND,
        plugin: SECRETS,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Secret,
        name: "set",
        aliases: &[],
        topic: HelpTopic::SecretSet,
        access: denied(Denial::Secret),
        parse: |line| args::secret_named(line, SecretSub::Set),
        help: args::SECRET_SET_HELP,
        needs: PLUGIN_COMMAND,
        plugin: SECRETS,
        takes: takes(&[Value::Secret], &[]),
    },
    Verb {
        parent: HelpTopic::Secret,
        name: "get",
        aliases: &[],
        topic: HelpTopic::SecretGet,
        access: denied(Denial::Secret),
        parse: |line| args::secret_named(line, SecretSub::Get),
        help: args::SECRET_GET_HELP,
        needs: PLUGIN_COMMAND,
        plugin: SECRETS,
        takes: takes(&[Value::Secret], &[]),
    },
    Verb {
        parent: HelpTopic::Secret,
        name: "rm",
        aliases: REMOVE,
        topic: HelpTopic::SecretRm,
        access: denied(Denial::Secret),
        parse: |line| args::secret_named(line, SecretSub::Rm),
        help: args::SECRET_RM_HELP,
        needs: PLUGIN_COMMAND,
        plugin: SECRETS,
        takes: takes(&[Value::Secret], &[]),
    },
    Verb {
        parent: HelpTopic::Trust,
        name: "status",
        aliases: &[],
        topic: HelpTopic::TrustStatus,
        access: denied(Denial::Trust),
        parse: |line| args::json_only(line, |json| Command::Trust(TrustArgs::Status { json })),
        help: args::TRUST_STATUS_HELP,
        needs: NOTHING,
        plugin: None,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Trust,
        name: "grant",
        aliases: &[],
        topic: HelpTopic::TrustGrant,
        access: denied(Denial::Trust),
        parse: |line| args::no_arguments(line, Command::Trust(TrustArgs::Grant)),
        help: args::TRUST_GRANT_HELP,
        needs: NOTHING,
        plugin: None,
        takes: NO_WORDS,
    },
    Verb {
        parent: HelpTopic::Trust,
        name: "revoke",
        aliases: &[],
        topic: HelpTopic::TrustRevoke,
        access: denied(Denial::Trust),
        parse: args::trust_revoke_args,
        help: args::TRUST_REVOKE_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[Value::Project], &[]),
    },
    Verb {
        parent: HelpTopic::Trust,
        name: "ls",
        aliases: LIST,
        topic: HelpTopic::TrustLs,
        access: denied(Denial::Trust),
        parse: |line| args::json_only(line, |json| Command::Trust(TrustArgs::Ls { json })),
        help: args::TRUST_LS_HELP,
        needs: NOTHING,
        plugin: None,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Plugin,
        name: "ls",
        aliases: LIST,
        topic: HelpTopic::PluginLs,
        access: ALLOWED,
        parse: |line| args::json_only(line, |json| Command::Plugin(PluginArgs::Ls { json })),
        help: args::PLUGIN_LS_HELP,
        needs: PLUGIN_ADMIN,
        plugin: None,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Plugin,
        name: "enable",
        aliases: &[],
        topic: HelpTopic::PluginEnable,
        access: denied(Denial::PluginToggle),
        parse: |line| args::plugin_named(line, |name, json| PluginArgs::Enable { name, json }),
        help: args::PLUGIN_ENABLE_HELP,
        needs: PLUGIN_TOGGLE,
        plugin: None,
        takes: takes(&[Value::Plugin], &[JSON]),
    },
    Verb {
        parent: HelpTopic::Plugin,
        name: "disable",
        aliases: &[],
        topic: HelpTopic::PluginDisable,
        access: denied(Denial::PluginToggle),
        parse: |line| args::plugin_named(line, |name, json| PluginArgs::Disable { name, json }),
        help: args::PLUGIN_DISABLE_HELP,
        needs: PLUGIN_TOGGLE,
        plugin: None,
        takes: takes(&[Value::Plugin], &[JSON]),
    },
    Verb {
        parent: HelpTopic::Plugin,
        name: "add",
        aliases: &[],
        topic: HelpTopic::PluginAdd,
        access: denied(Denial::PluginToggle),
        parse: args::plugin_add,
        help: args::PLUGIN_ADD_HELP,
        needs: PACKAGES,
        plugin: None,
        takes: takes(
            &[Value::Dir, Value::Text],
            &[switch(&["--yes", "-y"]), switch(&["--install-packages"])],
        ),
    },
    Verb {
        parent: HelpTopic::Plugin,
        name: "update",
        aliases: &[],
        topic: HelpTopic::PluginUpdate,
        access: denied(Denial::PluginToggle),
        parse: args::plugin_update,
        help: args::PLUGIN_UPDATE_HELP,
        needs: PACKAGES,
        plugin: None,
        takes: takes(
            &[Value::Package],
            &[
                switch(&["--latest"]),
                switch(&["--yes", "-y"]),
                switch(&["--install-packages"]),
            ],
        ),
    },
    Verb {
        parent: HelpTopic::Plugin,
        name: "rm",
        aliases: REMOVE,
        topic: HelpTopic::PluginRm,
        access: denied(Denial::PluginToggle),
        parse: args::plugin_rm,
        help: args::PLUGIN_RM_HELP,
        needs: PACKAGES,
        plugin: None,
        takes: takes(&[Value::Package], &[switch(&["--yes", "-y"])]),
    },
    Verb {
        parent: HelpTopic::Plugin,
        name: "new",
        aliases: &[],
        topic: HelpTopic::PluginNew,
        access: denied(Denial::PluginToggle),
        parse: args::plugin_new,
        help: args::PLUGIN_NEW_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(
            &[Value::Text],
            &[switch(&["--python"]), switch(&["--rust"])],
        ),
    },
    Verb {
        parent: HelpTopic::Plugin,
        name: "check",
        aliases: &[],
        topic: HelpTopic::PluginCheck,
        access: denied(Denial::PluginToggle),
        parse: args::plugin_check,
        help: args::PLUGIN_CHECK_HELP,
        needs: NOTHING,
        plugin: None,
        takes: takes(&[Value::Dir], &[switch(&["--write"])]),
    },
    Verb {
        parent: HelpTopic::Sandbox,
        name: "status",
        aliases: &[],
        topic: HelpTopic::SandboxStatus,
        access: ALLOWED,
        parse: |line| args::json_only(line, |json| Command::Sandbox(SandboxArgs::Status { json })),
        help: args::SANDBOX_STATUS_HELP,
        needs: PLUGIN_COMMAND,
        plugin: SANDBOX,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Mcp,
        name: "ls",
        aliases: LIST,
        topic: HelpTopic::McpLs,
        access: ALLOWED,
        parse: |line| args::json_only(line, |json| Command::Mcp(McpArgs::Ls { json })),
        help: args::MCP_LS_HELP,
        needs: MCP_CONNECT,
        plugin: MCP,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Mcp,
        name: "tools",
        aliases: &[],
        topic: HelpTopic::McpTools,
        access: ALLOWED,
        parse: args::mcp_tools,
        help: args::MCP_TOOLS_HELP,
        needs: MCP_CONNECT,
        plugin: MCP,
        takes: takes(&[Value::McpServer], &[JSON]),
    },
    Verb {
        parent: HelpTopic::Mcp,
        name: "add",
        aliases: &[],
        topic: HelpTopic::McpAdd,
        access: denied(Denial::McpAdmin),
        parse: args::mcp_add,
        help: args::MCP_ADD_HELP,
        needs: MCP_EDIT,
        plugin: MCP,
        takes: takes(
            &[Value::Text],
            &[
                SCOPE,
                always(&["--description"], Value::Text),
                always(&["--env", "-e"], Value::Text),
                always(&["--env-secret"], Value::Text),
                always(&["--type", "-t"], Value::OneOf(&["stdio", "http", "sse"])),
                always(&["--url", "-u"], Value::Text),
                switch(&["--insecure"]),
                always(&["--header", "-H"], Value::Text),
                always(&["--header-secret"], Value::Text),
                always(&["--oauth-client-id"], Value::Text),
                always(&["--oauth-client-secret"], Value::Secret),
                always(&["--oauth-scope"], Value::Text),
                always(&["--oauth-callback-port"], Value::Text),
            ],
        ),
    },
    Verb {
        parent: HelpTopic::Mcp,
        name: "add-json",
        aliases: &[],
        topic: HelpTopic::McpAddJson,
        access: denied(Denial::McpAdmin),
        parse: args::mcp_add_json,
        help: args::MCP_ADD_JSON_HELP,
        needs: MCP_EDIT,
        plugin: MCP,
        takes: takes(&[Value::Text, Value::Text], &[SCOPE]),
    },
    Verb {
        parent: HelpTopic::Mcp,
        name: "rm",
        aliases: REMOVE,
        topic: HelpTopic::McpRm,
        access: denied(Denial::McpAdmin),
        parse: args::mcp_rm,
        help: args::MCP_RM_HELP,
        needs: MCP_EDIT,
        plugin: MCP,
        takes: takes(&[Value::McpServer], &[SCOPE]),
    },
    Verb {
        parent: HelpTopic::Mcp,
        name: "login",
        aliases: &[],
        topic: HelpTopic::McpLogin,
        access: denied(Denial::McpAdmin),
        parse: |line| args::mcp_named(line, |name| McpArgs::Login { name }),
        help: args::MCP_LOGIN_HELP,
        needs: MCP_CONNECT,
        plugin: MCP,
        takes: takes(&[Value::McpServer], &[]),
    },
    Verb {
        parent: HelpTopic::Mcp,
        name: "logout",
        aliases: &[],
        topic: HelpTopic::McpLogout,
        access: denied(Denial::McpAdmin),
        parse: |line| args::mcp_named(line, |name| McpArgs::Logout { name }),
        help: args::MCP_LOGOUT_HELP,
        needs: MCP_APPROVE,
        plugin: MCP,
        takes: takes(&[Value::McpServer], &[]),
    },
    Verb {
        parent: HelpTopic::Mcp,
        name: "approve",
        aliases: &[],
        topic: HelpTopic::McpApprove,
        access: denied(Denial::McpAdmin),
        parse: |line| args::mcp_named(line, |name| McpArgs::Approve { name }),
        help: args::MCP_APPROVE_HELP,
        needs: MCP_APPROVE,
        plugin: MCP,
        takes: takes(&[Value::McpServer], &[]),
    },
    Verb {
        parent: HelpTopic::Mcp,
        name: "enable",
        aliases: &[],
        topic: HelpTopic::McpEnable,
        access: denied(Denial::McpAdmin),
        parse: args::mcp_enable,
        help: args::MCP_ENABLE_HELP,
        needs: MCP_EDIT,
        plugin: MCP,
        takes: takes(&[Value::McpServer], &[SCOPE]),
    },
    Verb {
        parent: HelpTopic::Mcp,
        name: "disable",
        aliases: &[],
        topic: HelpTopic::McpDisable,
        access: denied(Denial::McpAdmin),
        parse: args::mcp_disable,
        help: args::MCP_DISABLE_HELP,
        needs: MCP_EDIT,
        plugin: MCP,
        takes: takes(&[Value::McpServer], &[SCOPE]),
    },
    Verb {
        parent: HelpTopic::Skill,
        name: "ls",
        aliases: LIST,
        topic: HelpTopic::SkillLs,
        access: ALLOWED,
        parse: |line| args::json_only(line, |json| Command::Skill(SkillArgs::Ls { json })),
        help: args::SKILL_LS_HELP,
        needs: CATALOG,
        plugin: SKILLS,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Skill,
        name: "load",
        aliases: &[],
        topic: HelpTopic::SkillLoad,
        access: ALLOWED,
        parse: args::skill_load,
        help: args::SKILL_LOAD_HELP,
        needs: CATALOG,
        plugin: SKILLS,
        takes: takes(&[Value::Skill], &[]),
    },
    Verb {
        parent: HelpTopic::Workflow,
        name: "ls",
        aliases: LIST,
        topic: HelpTopic::WorkflowLs,
        access: ALLOWED,
        parse: args::workflow_ls,
        help: args::WORKFLOW_LS_HELP,
        needs: CATALOG,
        plugin: WORKFLOWS,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Workflow,
        name: "show",
        aliases: &[],
        topic: HelpTopic::WorkflowShow,
        access: ALLOWED,
        parse: args::workflow_show,
        help: args::WORKFLOW_SHOW_HELP,
        needs: CATALOG,
        plugin: WORKFLOWS,
        takes: takes(&[Value::Workflow], &[JSON]),
    },
    Verb {
        parent: HelpTopic::Workflow,
        name: "check",
        aliases: &[],
        topic: HelpTopic::WorkflowCheck,
        access: ALLOWED,
        parse: args::workflow_check,
        help: args::WORKFLOW_CHECK_HELP,
        needs: CATALOG,
        plugin: WORKFLOWS,
        takes: takes(&[Value::Workflow], &[JSON]),
    },
    Verb {
        parent: HelpTopic::Workflow,
        name: "setup",
        aliases: &[],
        topic: HelpTopic::WorkflowSetup,
        access: denied(Denial::WorkflowSetup),
        parse: args::workflow_setup,
        help: args::WORKFLOW_SETUP_HELP,
        needs: RUN,
        plugin: WORKFLOWS,
        takes: takes(&[Value::Workflow], &[]),
    },
    Verb {
        parent: HelpTopic::GitHub,
        name: "sign-in",
        aliases: &[],
        topic: HelpTopic::GitHubSignIn,
        access: denied(Denial::GitHub),
        parse: |line| args::no_arguments(line, Command::GitHub(GitHubArgs::SignIn)),
        help: args::GITHUB_SIGN_IN_HELP,
        needs: GITHUB_ACCOUNT,
        plugin: GITHUB,
        takes: takes(&[], &[]),
    },
    Verb {
        parent: HelpTopic::GitHub,
        name: "status",
        aliases: &[],
        topic: HelpTopic::GitHubStatus,
        access: denied(Denial::GitHub),
        parse: |line| args::json_only(line, |json| Command::GitHub(GitHubArgs::Status { json })),
        help: args::GITHUB_STATUS_HELP,
        needs: GITHUB_ACCOUNT,
        plugin: GITHUB,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::GitHub,
        name: "sign-out",
        aliases: &[],
        topic: HelpTopic::GitHubSignOut,
        access: denied(Denial::GitHub),
        parse: |line| args::no_arguments(line, Command::GitHub(GitHubArgs::SignOut)),
        help: args::GITHUB_SIGN_OUT_HELP,
        needs: GITHUB_ACCOUNT,
        plugin: GITHUB,
        takes: takes(&[], &[]),
    },
    Verb {
        parent: HelpTopic::Memory,
        name: "ls",
        aliases: LIST,
        topic: HelpTopic::MemoryLs,
        access: denied(Denial::Memory),
        parse: |line| args::json_only(line, |json| Command::Memory(MemoryArgs::Ls { json })),
        help: args::MEMORY_LS_HELP,
        needs: PLUGIN_ADMIN,
        plugin: MEMORY,
        takes: ONLY_JSON,
    },
    Verb {
        parent: HelpTopic::Memory,
        name: "show",
        aliases: &[],
        topic: HelpTopic::MemoryShow,
        access: denied(Denial::Memory),
        parse: |line| {
            args::memory_named(line, |name, everywhere, json| MemoryArgs::Show {
                name,
                everywhere,
                json,
            })
        },
        help: args::MEMORY_SHOW_HELP,
        needs: PLUGIN_ADMIN,
        plugin: MEMORY,
        takes: takes(&[Value::Memory], &[switch(&["--everywhere"]), JSON]),
    },
    Verb {
        parent: HelpTopic::Memory,
        name: "rm",
        aliases: REMOVE,
        topic: HelpTopic::MemoryRm,
        access: denied(Denial::Memory),
        parse: |line| {
            args::memory_named(line, |name, everywhere, json| MemoryArgs::Rm {
                name,
                everywhere,
                json,
            })
        },
        help: args::MEMORY_RM_HELP,
        needs: PLUGIN_ADMIN,
        plugin: MEMORY,
        takes: takes(&[Value::Memory], &[switch(&["--everywhere"]), JSON]),
    },
    Verb {
        parent: HelpTopic::Memory,
        name: "search",
        aliases: &[],
        topic: HelpTopic::MemorySearch,
        access: denied(Denial::Memory),
        parse: args::memory_search,
        help: args::MEMORY_SEARCH_HELP,
        needs: PLUGIN_ADMIN,
        plugin: MEMORY,
        takes: takes(&[Value::Text], &[JSON]),
    },
    Verb {
        parent: HelpTopic::Config,
        name: "get",
        aliases: &[],
        topic: HelpTopic::ConfigGet,
        access: denied(Denial::Config),
        parse: args::config_get,
        help: args::CONFIG_GET_HELP,
        needs: USER_CONFIG,
        plugin: None,
        takes: takes(&[Value::ConfigKey], &[switch(&["--resolved"])]),
    },
    Verb {
        parent: HelpTopic::Config,
        name: "set",
        aliases: &[],
        topic: HelpTopic::ConfigSet,
        access: denied(Denial::Config),
        parse: args::config_set,
        help: args::CONFIG_SET_HELP,
        needs: USER_CONFIG,
        plugin: None,
        takes: takes(&[Value::ConfigKey], &[]),
    },
    Verb {
        parent: HelpTopic::Config,
        name: "ls",
        aliases: LIST,
        topic: HelpTopic::ConfigList,
        access: denied(Denial::Config),
        parse: args::config_ls,
        help: args::CONFIG_LIST_HELP,
        needs: USER_CONFIG,
        plugin: None,
        takes: takes(&[], &[JSON, switch(&["--resolved"])]),
    },
    Verb {
        parent: HelpTopic::Config,
        name: "unset",
        aliases: &[],
        topic: HelpTopic::ConfigUnset,
        access: denied(Denial::Config),
        parse: args::config_unset,
        help: args::CONFIG_UNSET_HELP,
        needs: USER_CONFIG,
        plugin: None,
        takes: takes(&[Value::ConfigKey], &[]),
    },
    Verb {
        parent: HelpTopic::Config,
        name: "edit",
        aliases: &[],
        topic: HelpTopic::ConfigEdit,
        access: denied(Denial::Config),
        parse: |line| args::no_arguments(line, Command::Config(ConfigArgs::Edit)),
        help: args::CONFIG_EDIT_HELP,
        needs: USER_CONFIG,
        plugin: None,
        takes: NO_WORDS,
    },
];

/// The verb `word` names under `parent`, by its own spelling or by an alias.
pub(crate) fn resolve(parent: HelpTopic, word: &str) -> Option<&'static Verb> {
    VERBS
        .iter()
        .find(|verb| verb.parent == parent && (verb.name == word || verb.aliases.contains(&word)))
}

/// The command that Servo's own apps start and no person types, and the Mac app and the web
/// interface until the owner makes them public. Neither the index nor a shell completion offers
/// them, though they run and `--help` after one opens its page.
const UNLISTED: &[HelpTopic] = &[HelpTopic::Rpc, HelpTopic::App, HelpTopic::Web];

/// Whether `verb` belongs on the page of its parent.
pub(crate) fn is_listed(verb: &Verb) -> bool {
    !UNLISTED.contains(&verb.topic)
}

/// The verb whose page is `topic`.
pub(crate) fn page(topic: HelpTopic) -> Option<&'static Verb> {
    VERBS.iter().find(|verb| verb.topic == topic)
}

/// The access decision a help page inherits from its verb.
pub(crate) fn topic_access(topic: HelpTopic) -> Option<AgentAccess> {
    page(topic).map(|verb| verb.access)
}

/// The sub-commands listed on `parent`'s page, in table order.
pub(crate) fn children(parent: HelpTopic) -> impl Iterator<Item = &'static Verb> {
    VERBS
        .iter()
        .filter(move |verb| verb.parent == parent && verb.topic != HelpTopic::Root)
}

/// The command under `parent` that `word` was most likely meant to be. One that is not listed
/// is not told.
pub(crate) fn meant(parent: HelpTopic, word: &str) -> Option<&'static str> {
    nearest(
        word,
        children(parent)
            .filter(|verb| is_listed(verb))
            .map(|verb| verb.name),
    )
}

/// `a`, `a and b`, or `a, b, and c`, with `last` as the word before the last item.
pub(crate) fn series(items: &[String], last: &str) -> String {
    match items {
        [] => String::new(),
        [only] => only.clone(),
        [first, second] => format!("{first} {last} {second}"),
        [first @ .., end] => format!("{}, {last} {end}", first.join(", ")),
    }
}

/// The refusal for `-c` on a command that reads or writes the user config file,
/// naming every command that does.
pub(crate) fn overrides_refused() -> Fail {
    let mut commands: Vec<&Verb> = children(HelpTopic::Root).collect();
    commands.sort_by_key(|verb| verb.name);
    let named: Vec<String> = commands
        .into_iter()
        .filter_map(|command| {
            if command.needs.writes_config {
                return Some(format!("servo {}", command.name));
            }
            let writers: Vec<&str> = children(command.topic)
                .filter(|verb| verb.needs.writes_config)
                .map(|verb| verb.name)
                .collect();
            (!writers.is_empty()).then(|| format!("servo {} {}", command.name, writers.join("|")))
        })
        .collect();
    Fail::new(
        format!("-c does not apply to {}", series(&named, "or")),
        "-c changes one run; these read and write the user config file",
    )
}

/// Refuse a denied verb path from the raw command line, before argument
/// parsing can answer with help or usage that names hidden sub-commands.
///
/// Only the root options that apply to any verb (`-c key=value`, `-cvalue`) may
/// precede the verb. `--cwd` there is refused whatever follows: a permission entry
/// about `servo run` reads the words a command starts with, and this would hide
/// them. Once a word resolves through [`VERBS`], a denied verb stops the scan
/// immediately; an unknown spelling or a flag leaves parsing to report the usage
/// error.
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
            if word == "--cwd" || word.starts_with("--cwd=") {
                return Some(crate::args::cwd_refused());
            }
            if word == "-c" {
                args.get(index)?;
                index += 1;
                continue;
            }
            if word.starts_with("-c") {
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
