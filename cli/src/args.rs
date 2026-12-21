//! The command line, parsed by hand.
//!
//! `lexopt` only tells us which token came next; the grammar below is the
//! product surface, so it is written out rather than generated. Every failure
//! here is a usage error: two lines, `error:` in red over a dim `hint:`, exit 2.

use std::ffi::OsString;
use std::fmt;
use std::path::PathBuf;

use lexopt::prelude::*;
use servo_agent_core::{BASH_ENV, ConfigError, ConfigOverride};
use servo_agent_plugin_budgeting::usage::Day;
use servo_agent_plugin_mcp::{AddRequest, McpError, parse_scope};
use servo_agent_sdk::ApprovalPolicy;
use servo_agent_sdk::ConfigScope;
use servo_agent_sdk::WorktreeChoice;
use servo_agent_sdk::{CommandLevel, ReasoningEffort};

use crate::style;
use crate::verbs;

/// What the user asked for, fully resolved.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Command {
    /// Bare `servo`: the terminal frontend.
    Tui,
    Run(RunArgs),
    Session(SessionArgs),
    Secret(SecretArgs),
    Trust(TrustArgs),
    Plugin(PluginArgs),
    Sandbox(SandboxArgs),
    Doctor(DoctorArgs),
    Mcp(McpArgs),
    Skill(SkillArgs),
    Usage(UsageArgs),
    Config(ConfigArgs),
    /// `-h`, `--help`, or `help [command]`: which text to print.
    Help(HelpTopic),
    /// `-V`, `--version`: where this build came from.
    Version,
}

/// One whole command line: the `-c` overrides before the command, and the
/// command.
#[derive(Debug, PartialEq)]
pub(crate) struct Invocation {
    /// `-c key=value`, in the order given: values for this run only.
    pub(crate) overrides: Vec<ConfigOverride>,
    pub(crate) command: Command,
}

/// Who is invoking this process, as far as the command line can tell.
///
/// The bash tool sets `SERVO_BASH` on every command it spawns, and the CLI reads
/// it to hide and refuse interfaces meant for a person. It is an implicit
/// guardrail, not a security boundary: a command can unset the variable before
/// running `servo` again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Access {
    /// A person at a terminal or a script they started.
    #[default]
    Human,
    /// A command spawned by servo's bash tool.
    AgentBash,
}

impl Access {
    /// Read the marker the bash tool set, if any.
    pub(crate) fn from_env() -> Self {
        Self::from_marker(std::env::var_os(BASH_ENV).as_deref())
    }

    /// The environment answer, kept separate so tests do not mutate the process.
    fn from_marker(marker: Option<&std::ffi::OsStr>) -> Self {
        match marker {
            Some(_) => Self::AgentBash,
            None => Self::Human,
        }
    }

    /// The refusal for a command that is not available under this access.
    ///
    /// Checked before configuration, credentials, or a runtime are read, so an
    /// agent reaching for an interactive surface gets an immediate error rather
    /// than a failed startup.
    pub(crate) fn denied(self, command: &Command) -> Option<Fail> {
        if self != Self::AgentBash {
            return None;
        }
        match command {
            Command::Tui => Some(verbs::Denial::Interactive.fail()),
            Command::Run(args) => match args {
                // A command must not be able to widen its own session's sandbox.
                RunArgs {
                    approve: Some(ApprovalPolicy::Always),
                    ..
                } => Some(Fail::new(
                    "`--approve always` is not available from a bash tool call",
                    "drop the flag; refused commands are not rerun",
                )),
                // A checkout outside the workspace is host-side work the sandbox
                // refuses, and the flag is how a command would reach around it.
                RunArgs {
                    worktree: WorktreeChoice::New(_),
                    ..
                } => Some(Fail::new(
                    "`--worktree` is not available from a bash tool call",
                    "drop the flag; the run works in this directory",
                )),
                _ => None,
            },
            Command::Session(session) => match session {
                SessionArgs::Resume { .. } => Some(verbs::Denial::SessionResume.fail()),
                SessionArgs::Ls { .. }
                | SessionArgs::Fork { .. }
                | SessionArgs::Rename { .. }
                | SessionArgs::Inspect(_) => None,
            },
            Command::Secret(_) => Some(verbs::Denial::Secret.fail()),
            Command::Trust(_) => Some(verbs::Denial::Trust.fail()),
            Command::Plugin(plugin) => match plugin {
                PluginArgs::Ls { .. } => None,
                PluginArgs::Enable { .. } | PluginArgs::Disable { .. } => {
                    Some(verbs::Denial::PluginToggle.fail())
                }
            },
            Command::Sandbox(SandboxArgs::Status { .. }) => None,
            Command::Mcp(mcp) => match mcp {
                McpArgs::Ls { .. } | McpArgs::Tools { .. } => None,
                McpArgs::Add(_)
                | McpArgs::Rm { .. }
                | McpArgs::Login { .. }
                | McpArgs::Approve { .. } => Some(verbs::Denial::McpAdmin.fail()),
            },
            Command::Skill(skill) => match skill {
                SkillArgs::Ls { .. } | SkillArgs::Load { .. } => None,
            },
            Command::Usage(_) => None,
            Command::Doctor(_) => None,
            Command::Config(_) => Some(verbs::Denial::Config.fail()),
            Command::Help(topic) => verbs::topic_access(*topic)
                .unwrap_or(verbs::AgentAccess::Denied(verbs::Denial::Undocumented))
                .refusal(Self::AgentBash),
            Command::Version => None,
        }
    }

    /// The refusal for `-c` overrides under this access: a command must not be
    /// able to run `servo` with its own sandbox or provider settings.
    pub(crate) fn denies_overrides(self, overrides: &[ConfigOverride]) -> Option<Fail> {
        (self == Self::AgentBash && !overrides.is_empty()).then(|| {
            Fail::new(
                "`-c` is not available from a bash tool call",
                "drop the override; a run takes the config a person set",
            )
        })
    }

    /// Environment overrides that redirect a run's config, home, or provider
    /// endpoint are refused under a bash tool call for the same reason as `-c`.
    /// Only commands that start a run read them, so read-only surfaces such as
    /// `doctor` and `usage` stay available to the agent.
    pub(crate) fn denies_env_overrides(self, command: &Command) -> Option<Fail> {
        self.denies_env_overrides_with(command, |name| std::env::var_os(name))
    }

    fn denies_env_overrides_with(
        self,
        command: &Command,
        get: impl Fn(&str) -> Option<std::ffi::OsString>,
    ) -> Option<Fail> {
        if self != Self::AgentBash || !matches!(command, Command::Run(_)) {
            return None;
        }
        const DENIED: [&str; 7] = [
            "SERVO_BASE_URL",
            "SERVO_CONFIG",
            "SERVO_HOME",
            "SERVO_MODEL",
            "SERVO_API_KEY_ENV",
            "SERVO_LOG_LEVEL",
            "SERVO_THEME",
        ];
        let found = DENIED
            .iter()
            .find(|name| get(name).is_some_and(|value| !value.is_empty()))?;
        Some(Fail::new(
            format!("`${found}` is not available from a bash tool call"),
            "unset the variable; a run takes the config a person set",
        ))
    }
}

/// `servo session`: what to do with stored sessions.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SessionArgs {
    Ls {
        all: bool,
        json: bool,
    },
    Resume {
        id: Option<String>,
    },
    /// Copy a session up to a finished turn into a new one.
    Fork {
        id: String,
        at: Option<u32>,
    },
    /// Give a stored session a name.
    Rename {
        id: String,
        name: String,
    },
    Inspect(InspectArgs),
}

/// `servo secret`: manage keychain-backed secrets.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SecretArgs {
    Ls { json: bool },
    Set { name: String },
    Get { name: String },
    Rm { name: String },
}

/// `servo trust`: inspect or change project trust for the current directory.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TrustArgs {
    Status { json: bool },
    Grant,
    Revoke,
}

/// `servo plugin`: what to ask about the plugins this build installs.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PluginArgs {
    Ls { json: bool },
    Enable { name: String, json: bool },
    Disable { name: String, json: bool },
}

/// `servo mcp`: the MCP servers this install is configured with.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum McpArgs {
    Ls {
        json: bool,
    },
    Tools {
        name: String,
        json: bool,
    },
    /// Boxed because a request holds every flag `add` takes.
    Add(Box<AddRequest>),
    Rm {
        name: String,
        scope: ConfigScope,
    },
    Login {
        name: String,
    },
    Approve {
        name: String,
    },
}

/// `servo skill`: the skills a session in this directory could load.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SkillArgs {
    Ls { json: bool },
    Load { name: String },
}

/// `servo usage`: what stored sessions say they used.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct UsageArgs {
    /// `--session`: one session, by a unique prefix of its id. Without it the
    /// report covers the session this command runs inside, if any, else all.
    pub(crate) session: Option<String>,
    /// `--since`: count only requests sent on this UTC day or later.
    pub(crate) since: Option<Day>,
    pub(crate) json: bool,
}

/// `servo sandbox`: what so far confines a session.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SandboxArgs {
    Status { json: bool },
}

/// `servo doctor`: render format for environment diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DoctorArgs {
    Human,
    Json,
    Diagnostic,
}

/// `servo config`: read and write the user config file.
///
/// Keys and values stay text here: the key grammar and the value reading belong
/// to core, which the terminal surface's `/config` shares.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ConfigArgs {
    Get { key: String },
    Set { key: String, value: String },
    List { json: bool },
    Unset { key: String },
    Edit,
}

/// The command a help text belongs to.
///
/// Help is progressive disclosure, not one page: `servo --help` is the index a
/// model can afford to read, and a command's options appear only when its own
/// `--help` is asked for. The text is product surface, so each one is written
/// out here rather than generated.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HelpTopic {
    Root,
    Run,
    Session,
    SessionLs,
    SessionResume,
    SessionFork,
    SessionRename,
    SessionInspect,
    SessionInspectRequest,
    SessionInspectResponse,
    Secret,
    SecretLs,
    SecretSet,
    SecretGet,
    SecretRm,
    Trust,
    TrustStatus,
    TrustGrant,
    TrustRevoke,
    Plugin,
    PluginLs,
    PluginEnable,
    PluginDisable,
    Sandbox,
    SandboxStatus,
    Doctor,
    Mcp,
    McpLs,
    McpTools,
    McpAdd,
    McpRm,
    McpLogin,
    McpApprove,
    Skill,
    SkillLs,
    SkillLoad,
    Usage,
    Config,
    ConfigGet,
    ConfigSet,
    ConfigList,
    ConfigUnset,
    ConfigEdit,
}

/// `servo run`: one task, headless.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RunArgs {
    pub task: Task,
    /// Write every event as a JSON line to stdout instead of a summary.
    pub json: bool,
    /// Accepted and remembered; the built-in provider does not stream yet.
    pub no_stream: bool,
    /// Suppress progress lines on stderr.
    pub quiet: bool,
    /// What a command block says: `description`, `command`, or `output`.
    ///
    /// `None` is a flag that was not given, which is not the same as a flag that
    /// asked for the default: `tui.bash_verbosity` is the setting between the two, and
    /// `--bash-verbosity` is what overrides it.
    pub commands: Option<CommandLevel>,
    /// `-m/--model`, which outranks the config layers.
    pub model: Option<String>,
    /// `--effort/--thinking`: the reasoning level this run asks for.
    pub effort: Option<ReasoningEffort>,
    /// `--resume[=<id>]`: continue a stored session, or the latest one a person
    /// started in this directory when no id is attached.
    pub resume: Option<Resume>,
    /// `--approve`: how this run answers a request to rerun a refused command,
    /// over `permissions.approval.headless`.
    pub approve: Option<ApprovalPolicy>,
    /// `--worktree[=<name>]` or `--no-worktree`; neither leaves `worktree.auto`
    /// to decide.
    pub worktree: WorktreeChoice,
    /// `--attach <path>`, repeatable: files that go to the model ahead of the
    /// task, in the order given.
    pub attach: Vec<PathBuf>,
}

/// Which session `--resume` continues.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Resume {
    /// `--resume` alone: the latest session a person started in the current
    /// directory. A child session a plugin started is never the latest.
    Latest,
    Id(String),
}

/// Where the task text comes from.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) enum Task {
    /// Nothing was given.
    #[default]
    Missing,
    Text(String),
    /// `-`: read it from stdin.
    Stdin,
}

/// The three `session inspect` forms.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum InspectArgs {
    SystemPrompt {
        json: bool,
    },
    Request {
        session: String,
        seq: u64,
    },
    Response {
        session: String,
        seq: u64,
        json: bool,
    },
}

/// A usage error, rendered the way every other servo error is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Fail {
    problem: String,
    hint: String,
}

impl Fail {
    pub(crate) fn new(problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            problem: problem.into(),
            hint: hint.into(),
        }
    }

    /// Both lines, for a caller that has to hand the failure to someone else — a
    /// plugin asking for a child session, say — instead of printing it.
    pub(crate) fn message(&self) -> String {
        format!("{} ({})", self.problem, self.hint)
    }

    pub(crate) fn print(&self) {
        eprintln!("{}", style::error(&self.problem));
        eprintln!("{}", style::hint(&self.hint));
    }
}

impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.problem)
    }
}

impl Fail {
    /// The same failure with more said after its hint.
    pub(crate) fn hint_more(mut self, more: &str) -> Self {
        self.hint.push_str(more);
        self
    }
}

impl From<ConfigError> for Fail {
    fn from(error: ConfigError) -> Self {
        crate::app::fail_from(error)
    }
}

impl From<lexopt::Error> for Fail {
    fn from(error: lexopt::Error) -> Self {
        let hint = match &error {
            lexopt::Error::UnexpectedOption(_)
            | lexopt::Error::UnexpectedArgument(_)
            | lexopt::Error::UnexpectedValue { .. }
            | lexopt::Error::ParsingFailed { .. } => {
                "run `servo --help`, then `servo <command> --help` for its options"
            }
            lexopt::Error::MissingValue { .. } => "give it a value",
            lexopt::Error::NonUnicodeValue(_) | lexopt::Error::Custom(_) => {
                "values have to be text"
            }
        };
        Self::new(error.to_string(), hint)
    }
}

/// Parse the arguments after `argv[0]`, without the `-c` overrides.
#[cfg(test)]
pub(crate) fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, Fail> {
    parse_invocation(args).map(|invocation| invocation.command)
}

/// Parse the arguments after `argv[0]`.
///
/// `-c key=value` is global and comes before the command, as `git -c` does, so it
/// can never be mistaken for one of a command's own options.
pub(crate) fn parse_invocation(
    args: impl IntoIterator<Item = OsString>,
) -> Result<Invocation, Fail> {
    let mut parser = lexopt::Parser::from_args(args);
    let mut overrides = Vec::new();
    let command = loop {
        let Some(arg) = parser.next()? else {
            break Command::Tui;
        };
        match arg {
            Short('c') => {
                let text = parser.value()?.into_string().map_err(|_| {
                    Fail::new(
                        "`-c` takes `key=value` as text",
                        "write it as `-c tui.bash_verbosity=output`",
                    )
                })?;
                overrides.push(ConfigOverride::parse(&text)?);
            }
            Short('h') | Long("help") => break Command::Help(HelpTopic::Root),
            // Answered before anything can resolve config or start a runtime: a
            // script probing an install must not need one to exist.
            Short('V') | Long("version") => break Command::Version,
            Value(name) => break command(&mut parser, name)?,
            other => return Err(other.unexpected().into()),
        }
    };
    Ok(Invocation { overrides, command })
}

/// The command `name` names, with the rest of its arguments.
fn command(parser: &mut lexopt::Parser, name: OsString) -> Result<Command, Fail> {
    let name = name
        .into_string()
        .map_err(|_| Fail::new("a command has to be text", "run `servo --help`"))?;
    match verbs::resolve(HelpTopic::Root, &name).map(|verb| verb.name) {
        Some("run") => run_args(parser),
        Some("session") => session_args(parser),
        Some("secret") => secret_args(parser),
        Some("trust") => trust_args(parser),
        Some("plugin") => plugin_args(parser),
        Some("sandbox") => sandbox_args(parser),
        Some("doctor") => doctor_args(parser),
        Some("skill") => skill_args(parser),
        Some("usage") => usage_args(parser),
        Some("config") => config_args(parser),
        Some("mcp") => mcp_args(parser),
        Some("help") => help_args(parser),
        _ => Err(Fail::new(
            format!("`{name}` is not a command"),
            "run `servo --help` to see the commands",
        )),
    }
}

fn run_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let mut args = RunArgs {
        task: Task::Missing,
        json: false,
        no_stream: false,
        quiet: false,
        commands: None,
        model: None,
        effort: None,
        resume: None,
        approve: None,
        worktree: WorktreeChoice::Auto,
        attach: Vec::new(),
    };
    while let Some(arg) = parser.next()? {
        match arg {
            Short('q') | Long("quiet") => args.quiet = true,
            Long("attach") => {
                let value = parser.value().map_err(|_| {
                    Fail::new(
                        "`--attach` takes a file",
                        "pass the path of an image or a PDF, such as `--attach shot.png`",
                    )
                })?;
                args.attach.push(PathBuf::from(value));
            }
            Long("bash-verbosity") => {
                let value = parser.value()?.into_string().map_err(|_| {
                    Fail::new(
                        "`--bash-verbosity` takes a level",
                        "the levels are `description`, `command`, and `output`",
                    )
                })?;
                match CommandLevel::parse(&value) {
                    Some(level) => args.commands = Some(level),
                    None => {
                        return Err(Fail::new(
                            format!("`--bash-verbosity {value}` is not a level"),
                            "the levels are `description`, `command`, and `output`",
                        ));
                    }
                }
            }
            Long("effort") | Long("thinking") => {
                let value = parser.value()?.into_string().map_err(|_| {
                    Fail::new(
                        "`--effort` takes a level",
                        "pass one of the model's reasoning effort levels",
                    )
                })?;
                let effort = ReasoningEffort::parse(&value).map_err(|error| {
                    Fail::new(
                        format!(
                            "`--effort {value}` is not a reasoning level: {}",
                            error.message()
                        ),
                        "pass a single level name, such as `low`, `medium`, or `high`",
                    )
                })?;
                if let Some(existing) = &args.effort
                    && existing != &effort
                {
                    return Err(Fail::new(
                        format!(
                            "conflicting reasoning efforts were given: `{existing}` and `{effort}`"
                        ),
                        "pass `--effort` or `--thinking` only once",
                    ));
                }
                args.effort = Some(effort);
            }
            Long("approve") => {
                let value = parser.value()?.into_string().ok();
                let policy = value
                    .as_deref()
                    .and_then(ApprovalPolicy::parse)
                    .ok_or_else(|| {
                        Fail::new(
                            "`--approve` takes `never` or `always`",
                            "pass `--approve never`",
                        )
                    })?;
                args.approve = Some(policy);
            }
            Long("no-stream") => args.no_stream = true,
            Long("json") => args.json = true,
            Short('m') | Long("model") => {
                let value = parser.value()?.into_string().map_err(|_| {
                    Fail::new(
                        "`--model` takes text",
                        "use `provider/model`, or just `model`",
                    )
                })?;
                args.model = Some(value);
            }
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::Run)),
            Short('r') | Long("resume") => {
                // The session id rides on the flag (`--resume=<id>`, `-r=<id>`)
                // because a bare `--resume` means "the latest one here", and a
                // free value would be mistaken for the task.
                args.resume = Some(match parser.optional_value() {
                    Some(value) => Resume::Id(value.into_string().map_err(|_| {
                        Fail::new(
                            "the session id has to be text",
                            "it comes from `servo session ls`",
                        )
                    })?),
                    None => Resume::Latest,
                });
            }
            Long("worktree") => {
                if args.worktree == WorktreeChoice::Off {
                    return Err(worktree_conflict());
                }
                // On `=` like `--resume`'s id: the word after the flag is the task.
                let name = match parser.optional_value() {
                    Some(value) => Some(value.into_string().map_err(|_| {
                        Fail::new(
                            "the worktree name has to be text",
                            "use lowercase letters, digits, `.`, `_`, and `-`",
                        )
                    })?),
                    None => None,
                };
                args.worktree = WorktreeChoice::New(name);
            }
            Long("no-worktree") => {
                if matches!(args.worktree, WorktreeChoice::New(_)) {
                    return Err(worktree_conflict());
                }
                args.worktree = WorktreeChoice::Off;
            }
            Value(value) => {
                if args.task != Task::Missing {
                    return Err(Fail::new(
                        "`run` takes one task",
                        "quote a task with spaces, or pass `-` to read it from stdin",
                    ));
                }
                let value = value.into_string().map_err(|_| {
                    Fail::new("the task has to be text", "pass `-` to read it from stdin")
                })?;
                args.task = if value == "-" {
                    Task::Stdin
                } else {
                    Task::Text(value)
                };
            }
            other => return Err(other.unexpected().into()),
        }
    }
    if args.resume.is_some() && matches!(args.worktree, WorktreeChoice::New(_)) {
        return Err(Fail::new(
            "`--worktree` cannot be used with `--resume`",
            "a resumed session keeps the directory it was started in; drop `--worktree`",
        ));
    }
    Ok(Command::Run(args))
}

/// The refusal for asking for a worktree and for none in one run.
fn worktree_conflict() -> Fail {
    Fail::new(
        "`--worktree` and `--no-worktree` cannot be used together",
        "pass one of them",
    )
}

fn session_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let Some(arg) = parser.next()? else {
        return Ok(Command::Session(SessionArgs::Ls {
            all: false,
            json: false,
        }));
    };
    match arg {
        Short('h') | Long("help") => Ok(Command::Help(HelpTopic::Session)),
        Long("all") => ls_args(parser, true, false),
        Long("json") => ls_args(parser, false, true),
        Value(value) => {
            let sub = value.into_string().map_err(|_| {
                Fail::new("a sub-command has to be text", "see `servo session --help`")
            })?;
            match verbs::resolve(HelpTopic::Session, &sub).map(|verb| verb.name) {
                Some("ls") => ls_args(parser, false, false),
                Some("resume") => resume_args(parser),
                Some("fork") => fork_args(parser),
                Some("rename") => rename_args(parser),
                Some("inspect") => inspect_args(parser),
                _ => Err(Fail::new(
                    format!("`session {sub}` is not a sub-command"),
                    "the sub-commands are `ls`, `resume`, `fork`, `rename`, and `inspect`",
                )),
            }
        }
        other => Err(Fail::new(
            other.unexpected().to_string(),
            "options belong to a sub-command; see `servo session --help`",
        )),
    }
}

fn ls_args(parser: &mut lexopt::Parser, mut all: bool, mut json: bool) -> Result<Command, Fail> {
    while let Some(arg) = parser.next()? {
        match arg {
            Long("all") => all = true,
            Long("json") => json = true,
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::SessionLs)),
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Session(SessionArgs::Ls { all, json }))
}

fn resume_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let mut id = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::SessionResume)),
            Value(value) => {
                if id.is_some() {
                    return Err(Fail::new(
                        "`session resume` takes one session id",
                        "the id is what `servo session ls` prints",
                    ));
                }
                id = Some(value.into_string().map_err(|_| {
                    Fail::new("a session id has to be text", "see `servo session ls`")
                })?);
            }
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Session(SessionArgs::Resume { id }))
}

/// `servo session fork <id> [--at <turn>]`.
fn fork_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let mut id = None;
    let mut at = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::SessionFork)),
            Long("at") => {
                let value = parser.value()?;
                let turn = value
                    .to_str()
                    .and_then(|text| text.parse::<u32>().ok())
                    .filter(|turn| *turn > 0)
                    .ok_or_else(|| {
                        Fail::new(
                            format!("`--at {}` is not a turn", value.to_string_lossy()),
                            "turns are counted from 1, in the order they ran",
                        )
                    })?;
                at = Some(turn);
            }
            Value(value) => {
                if id.is_some() {
                    return Err(Fail::new(
                        "`session fork` takes one session id",
                        "the id is what `servo session ls` prints",
                    ));
                }
                id = Some(value.into_string().map_err(|_| {
                    Fail::new("a session id has to be text", "see `servo session ls`")
                })?);
            }
            other => return Err(other.unexpected().into()),
        }
    }
    let id = id.ok_or_else(|| {
        Fail::new(
            "`session fork` needs the session to copy",
            "the id is what `servo session ls` prints",
        )
    })?;
    Ok(Command::Session(SessionArgs::Fork { id, at }))
}

/// `servo session rename <id> <name>...`.
///
/// The words after the id are the name, joined by one space, so a name does not
/// have to be quoted. A name that starts with a dash follows `--`.
fn rename_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let mut id = None;
    let mut words: Vec<String> = Vec::new();
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::SessionRename)),
            Value(value) => {
                let text = value.into_string().map_err(|_| {
                    Fail::new("a name has to be text", "see `servo session rename --help`")
                })?;
                if id.is_none() {
                    id = Some(text);
                } else {
                    words.push(text);
                }
            }
            other => return Err(other.unexpected().into()),
        }
    }
    let id = id.ok_or_else(|| {
        Fail::new(
            "`session rename` needs the session to rename",
            "the id is what `servo session ls` prints",
        )
    })?;
    if words.is_empty() {
        return Err(Fail::new(
            "`session rename` needs a name",
            "`servo session rename <id> <name>`",
        ));
    }
    Ok(Command::Session(SessionArgs::Rename {
        id,
        name: words.join(" "),
    }))
}

/// `servo secret <cmd>`: listing is the default.
fn secret_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let Some(arg) = parser.next()? else {
        return Ok(Command::Secret(SecretArgs::Ls { json: false }));
    };
    match arg {
        Short('h') | Long("help") => Ok(Command::Help(HelpTopic::Secret)),
        Long("json") => secret_ls_args(parser, true),
        Value(value) => {
            let sub = value.into_string().map_err(|_| {
                Fail::new("a sub-command has to be text", "see `servo secret --help`")
            })?;
            match verbs::resolve(HelpTopic::Secret, &sub).map(|verb| verb.name) {
                Some("ls") => secret_ls_args(parser, false),
                Some("set") => secret_name_args(parser, SecretSub::Set, HelpTopic::SecretSet),
                Some("get") => secret_name_args(parser, SecretSub::Get, HelpTopic::SecretGet),
                Some("rm") => secret_name_args(parser, SecretSub::Rm, HelpTopic::SecretRm),
                _ => Err(Fail::new(
                    format!("`secret {sub}` is not a sub-command"),
                    "the sub-commands are `ls`, `set`, `get`, and `rm`",
                )),
            }
        }
        other => Err(Fail::new(
            other.unexpected().to_string(),
            "options belong to a sub-command; see `servo secret --help`",
        )),
    }
}

fn secret_ls_args(parser: &mut lexopt::Parser, mut json: bool) -> Result<Command, Fail> {
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::SecretLs)),
            Long("json") => json = true,
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Secret(SecretArgs::Ls { json }))
}

#[derive(Clone, Copy)]
enum SecretSub {
    Set,
    Get,
    Rm,
}

fn secret_name_args(
    parser: &mut lexopt::Parser,
    sub: SecretSub,
    topic: HelpTopic,
) -> Result<Command, Fail> {
    let mut name = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(topic)),
            Value(value) => {
                if name.is_some() {
                    return Err(match sub {
                        SecretSub::Set => Fail::new(
                            "`secret set` takes one name",
                            "pass the value on stdin, not as an argument",
                        ),
                        SecretSub::Get | SecretSub::Rm => Fail::new(
                            "`secret` takes one name",
                            "names look like `provider/openai`; see `servo secret --help`",
                        ),
                    });
                }
                name = Some(value.into_string().map_err(|_| {
                    Fail::new("a secret name has to be text", "see `servo secret --help`")
                })?);
            }
            other => return Err(other.unexpected().into()),
        }
    }
    let Some(name) = name else {
        return Err(match sub {
            SecretSub::Set => Fail::new(
                "`secret set` needs a name",
                "give it the logical name, such as `provider/openai`",
            ),
            SecretSub::Get => Fail::new(
                "`secret get` needs a name",
                "give it the logical name, such as `provider/openai`",
            ),
            SecretSub::Rm => Fail::new(
                "`secret rm` needs a name",
                "give it the logical name, such as `provider/openai`",
            ),
        });
    };
    Ok(Command::Secret(match sub {
        SecretSub::Set => SecretArgs::Set { name },
        SecretSub::Get => SecretArgs::Get { name },
        SecretSub::Rm => SecretArgs::Rm { name },
    }))
}

/// `servo mcp <cmd>`: listing is the default.
fn mcp_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let Some(arg) = parser.next()? else {
        return Ok(Command::Mcp(McpArgs::Ls { json: false }));
    };
    match arg {
        Short('h') | Long("help") => Ok(Command::Help(HelpTopic::Mcp)),
        Long("json") => mcp_ls_args(parser, true),
        Value(value) => {
            let sub = value
                .into_string()
                .map_err(|_| Fail::new("a sub-command has to be text", "see `servo mcp --help`"))?;
            match verbs::resolve(HelpTopic::Mcp, &sub).map(|verb| verb.name) {
                Some("ls") => mcp_ls_args(parser, false),
                Some("tools") => mcp_tools_args(parser),
                Some("add") => mcp_add_args(parser),
                Some("rm") => mcp_rm_args(parser),
                Some("login") => mcp_login_args(parser),
                Some("approve") => mcp_approve_args(parser),
                _ => Err(Fail::new(
                    format!("`mcp {sub}` is not a sub-command"),
                    "the sub-commands are `ls`, `tools`, `add`, `rm`, `login`, and `approve`",
                )),
            }
        }
        other => Err(Fail::new(
            other.unexpected().to_string(),
            "options belong to a sub-command; see `servo mcp --help`",
        )),
    }
}

fn mcp_ls_args(parser: &mut lexopt::Parser, mut json: bool) -> Result<Command, Fail> {
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::McpLs)),
            Long("json") => json = true,
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Mcp(McpArgs::Ls { json }))
}

/// A server name given as the one bare word of `servo mcp <sub>`.
fn mcp_name(slot: &mut Option<String>, value: OsString, sub: &str) -> Result<(), Fail> {
    let text = value
        .into_string()
        .map_err(|_| Fail::new("a server name has to be text", "see `servo mcp ls`"))?;
    if slot.replace(text).is_some() {
        return Err(Fail::new(
            format!("`mcp {sub}` takes one server name"),
            "pass one name from `servo mcp ls`",
        ));
    }
    Ok(())
}

fn mcp_needs_name(name: Option<String>, sub: &str) -> Result<String, Fail> {
    name.ok_or_else(|| {
        Fail::new(
            format!("`mcp {sub}` needs a server name"),
            "pass a name from `servo mcp ls`",
        )
    })
}

fn mcp_tools_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let mut name = None;
    let mut json = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::McpTools)),
            Long("json") => json = true,
            Value(value) => mcp_name(&mut name, value, "tools")?,
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Mcp(McpArgs::Tools {
        name: mcp_needs_name(name, "tools")?,
        json,
    }))
}

fn mcp_login_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let mut name = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::McpLogin)),
            Value(value) => mcp_name(&mut name, value, "login")?,
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Mcp(McpArgs::Login {
        name: mcp_needs_name(name, "login")?,
    }))
}

fn mcp_approve_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let mut name = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::McpApprove)),
            Value(value) => mcp_name(&mut name, value, "approve")?,
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Mcp(McpArgs::Approve {
        name: mcp_needs_name(name, "approve")?,
    }))
}

fn mcp_rm_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let mut name = None;
    let mut scope = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::McpRm)),
            Long("scope") => {
                let value = parser.value()?.into_string().map_err(|_| {
                    Fail::new(
                        "`--scope` takes `user` or `project`",
                        "see `servo mcp rm --help`",
                    )
                })?;
                let parsed = parse_scope(&value).map_err(mcp_fail)?;
                if scope.replace(parsed).is_some() {
                    return Err(Fail::new("`--scope` was given twice", "give it once"));
                }
            }
            Value(value) => mcp_name(&mut name, value, "rm")?,
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Mcp(McpArgs::Rm {
        name: mcp_needs_name(name, "rm")?,
        scope: scope.unwrap_or(ConfigScope::User),
    }))
}

/// `servo mcp add <name> [flags] [-- <command> [args...]]`.
///
/// The program after `--` is cut off before the flags are read, because `lexopt`
/// would swallow the `--` and hand the program's own flags back as options. What
/// each flag means, and what a request needs to be valid, is the plugin's
/// [`AddRequest`], which `/mcp add` reads the same way.
fn mcp_add_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let raw: Vec<OsString> = parser.raw_args()?.collect();
    let (flags, program) = match raw.iter().position(|arg| arg == "--") {
        Some(at) => (&raw[..at], &raw[at + 1..]),
        None => (&raw[..], &[][..]),
    };
    let mut inner = lexopt::Parser::from_args(flags.iter().cloned());
    let mut name = None;
    let mut given = Vec::new();
    while let Some(arg) = inner.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::McpAdd)),
            Long(flag) if flag == "insecure" => {
                let flag = flag.to_owned();
                let value = match inner.optional_value() {
                    Some(value) => value.into_string().map_err(|_| {
                        Fail::new(
                            "`--insecure` takes true or false",
                            "see `servo mcp add --help`",
                        )
                    })?,
                    None => "true".to_owned(),
                };
                given.push((flag.to_owned(), value));
            }
            Long(flag) => {
                let flag = flag.to_owned();
                let value = inner.value()?.into_string().map_err(|_| {
                    Fail::new(
                        format!("`--{flag}` takes text"),
                        "see `servo mcp add --help`",
                    )
                })?;
                given.push((flag, value));
            }
            Value(value) => mcp_name(&mut name, value, "add")?,
            other => return Err(other.unexpected().into()),
        }
    }
    let mut request = AddRequest::new(mcp_needs_name(name, "add")?);
    for (flag, value) in given {
        request.flag(&flag, &value).map_err(mcp_fail)?;
    }
    request.program(
        program
            .iter()
            .map(|word| {
                word.to_str().map(str::to_owned).ok_or_else(|| {
                    Fail::new(
                        "the program and its arguments have to be text",
                        "see `servo mcp add --help`",
                    )
                })
            })
            .collect::<Result<_, _>>()?,
    );
    Ok(Command::Mcp(McpArgs::Add(Box::new(request))))
}

/// A plugin refusal in the command line's own shape.
fn mcp_fail(error: McpError) -> Fail {
    Fail::new(error.problem(), error.hint())
}

/// `servo sandbox <cmd>`: reporting status is the only command, and the default.
fn doctor_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let mut mode = DoctorArgs::Human;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::Doctor)),
            Long("json") => {
                if mode == DoctorArgs::Diagnostic {
                    return Err(Fail::new(
                        "`--json` and `--diagnostic` cannot be used together",
                        "choose one output format",
                    ));
                }
                mode = DoctorArgs::Json;
            }
            Short('d') | Long("diagnostic") => {
                if mode == DoctorArgs::Json {
                    return Err(Fail::new(
                        "`--json` and `--diagnostic` cannot be used together",
                        "choose one output format",
                    ));
                }
                mode = DoctorArgs::Diagnostic;
            }
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Doctor(mode))
}

fn sandbox_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let Some(arg) = parser.next()? else {
        return Ok(Command::Sandbox(SandboxArgs::Status { json: false }));
    };
    match arg {
        Short('h') | Long("help") => Ok(Command::Help(HelpTopic::Sandbox)),
        Long("json") => sandbox_status_args(parser, true),
        Value(value) => {
            let sub = value
                .into_string()
                .map_err(|_| Fail::new("a command has to be text", "see `servo sandbox --help`"))?;
            match verbs::resolve(HelpTopic::Sandbox, &sub).map(|verb| verb.name) {
                Some("status") => sandbox_status_args(parser, false),
                _ => Err(Fail::new(
                    format!("`sandbox {sub}` is not a command"),
                    "the command is `status`",
                )),
            }
        }
        other => Err(other.unexpected().into()),
    }
}

fn sandbox_status_args(parser: &mut lexopt::Parser, mut json: bool) -> Result<Command, Fail> {
    while let Some(arg) = parser.next()? {
        match arg {
            Long("json") => json = true,
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::SandboxStatus)),
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Sandbox(SandboxArgs::Status { json }))
}

/// `servo skill <cmd>`: listing is the default; `load` prints one skill.
fn skill_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let Some(arg) = parser.next()? else {
        return Ok(Command::Skill(SkillArgs::Ls { json: false }));
    };
    match arg {
        Short('h') | Long("help") => Ok(Command::Help(HelpTopic::Skill)),
        Long("json") => skill_ls_args(parser, true),
        Value(value) => {
            let sub = value.into_string().map_err(|_| {
                Fail::new("a sub-command has to be text", "see `servo skill --help`")
            })?;
            match verbs::resolve(HelpTopic::Skill, &sub).map(|verb| verb.name) {
                Some("ls") => skill_ls_args(parser, false),
                Some("load") => skill_load_args(parser),
                _ => Err(Fail::new(
                    format!("`skill {sub}` is not a sub-command"),
                    "the sub-commands are `ls` and `load`",
                )),
            }
        }
        other => Err(Fail::new(
            other.unexpected().to_string(),
            "options belong to a sub-command; see `servo skill --help`",
        )),
    }
}

fn skill_ls_args(parser: &mut lexopt::Parser, mut json: bool) -> Result<Command, Fail> {
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::SkillLs)),
            Long("json") => json = true,
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Skill(SkillArgs::Ls { json }))
}

fn skill_load_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let mut name = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::SkillLoad)),
            Value(value) => {
                let text = value.into_string().map_err(|_| {
                    Fail::new("a skill name has to be text", "see `servo skill --help`")
                })?;
                if name.replace(text).is_some() {
                    return Err(Fail::new(
                        "only one skill name is accepted",
                        "pass one name from `servo skill ls`",
                    ));
                }
            }
            other => return Err(other.unexpected().into()),
        }
    }
    let Some(name) = name else {
        return Err(Fail::new(
            "`skill load` needs a skill name",
            "pass a name from `servo skill ls`",
        ));
    };
    Ok(Command::Skill(SkillArgs::Load { name }))
}

/// `servo usage [--session <id>] [--since <date>] [--json]`.
fn usage_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let mut args = UsageArgs {
        session: None,
        since: None,
        json: false,
    };
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::Usage)),
            Long("json") => args.json = true,
            Long("session") => {
                let id = parser.value()?.into_string().map_err(|_| {
                    Fail::new("a session id has to be text", "see `servo session ls`")
                })?;
                if args.session.replace(id).is_some() {
                    return Err(Fail::new(
                        "`--session` was given twice",
                        "report on one session, or leave it out for all of them",
                    ));
                }
            }
            Long("since") => {
                let text = parser.value()?.into_string().unwrap_or_default();
                let day = Day::parse(&text).ok_or_else(|| {
                    Fail::new(
                        format!("`--since {text}` is not a date"),
                        "write it as YYYY-MM-DD, such as `--since 2026-12-18`",
                    )
                })?;
                if args.since.replace(day).is_some() {
                    return Err(Fail::new(
                        "`--since` was given twice",
                        "pass the one day to count from",
                    ));
                }
            }
            Value(_) => {
                return Err(Fail::new(
                    "`usage` takes no arguments",
                    "name one session with `--session <id>`; see `servo usage --help`",
                ));
            }
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Usage(args))
}

/// `servo trust <cmd>`: status is the default.
fn trust_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let Some(arg) = parser.next()? else {
        return Ok(Command::Trust(TrustArgs::Status { json: false }));
    };
    match arg {
        Short('h') | Long("help") => Ok(Command::Help(HelpTopic::Trust)),
        Long("json") => trust_status_args(parser, true),
        Value(value) => {
            let sub = value.into_string().map_err(|_| {
                Fail::new("a sub-command has to be text", "see `servo trust --help`")
            })?;
            match verbs::resolve(HelpTopic::Trust, &sub).map(|verb| verb.name) {
                Some("status") => trust_status_args(parser, false),
                Some("grant") => trust_leaf_args(parser, HelpTopic::TrustGrant, TrustArgs::Grant),
                Some("revoke") => {
                    trust_leaf_args(parser, HelpTopic::TrustRevoke, TrustArgs::Revoke)
                }
                _ => Err(Fail::new(
                    format!("`trust {sub}` is not a sub-command"),
                    "the sub-commands are `status`, `grant`, and `revoke`",
                )),
            }
        }
        other => Err(Fail::new(
            other.unexpected().to_string(),
            "options belong to a sub-command; see `servo trust --help`",
        )),
    }
}

fn trust_status_args(parser: &mut lexopt::Parser, mut json: bool) -> Result<Command, Fail> {
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::TrustStatus)),
            Long("json") => json = true,
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Trust(TrustArgs::Status { json }))
}

fn trust_leaf_args(
    parser: &mut lexopt::Parser,
    topic: HelpTopic,
    command: TrustArgs,
) -> Result<Command, Fail> {
    if let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(topic)),
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Trust(command))
}

/// `servo plugin <cmd>`: listing is the default; `enable` and `disable` edit user config.
fn plugin_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let Some(arg) = parser.next()? else {
        return Ok(Command::Plugin(PluginArgs::Ls { json: false }));
    };
    match arg {
        Short('h') | Long("help") => Ok(Command::Help(HelpTopic::Plugin)),
        Long("json") => plugin_ls_args(parser, true),
        Value(value) => {
            let sub = value.into_string().map_err(|_| {
                Fail::new("a sub-command has to be text", "see `servo plugin --help`")
            })?;
            match verbs::resolve(HelpTopic::Plugin, &sub).map(|verb| verb.name) {
                Some("ls") => plugin_ls_args(parser, false),
                Some("enable") => plugin_set_args(parser, true),
                Some("disable") => plugin_set_args(parser, false),
                _ => Err(Fail::new(
                    format!("`plugin {sub}` is not a sub-command"),
                    "the sub-commands are `ls`, `enable`, and `disable`",
                )),
            }
        }
        other => Err(Fail::new(
            other.unexpected().to_string(),
            "options belong to a sub-command; see `servo plugin --help`",
        )),
    }
}

fn plugin_ls_args(parser: &mut lexopt::Parser, mut json: bool) -> Result<Command, Fail> {
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::PluginLs)),
            Long("json") => json = true,
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Plugin(PluginArgs::Ls { json }))
}

fn plugin_set_args(parser: &mut lexopt::Parser, enabled: bool) -> Result<Command, Fail> {
    let topic = if enabled {
        HelpTopic::PluginEnable
    } else {
        HelpTopic::PluginDisable
    };
    let mut name = None;
    let mut json = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(topic)),
            Long("json") => json = true,
            Value(value) => {
                let text = value.into_string().map_err(|_| {
                    Fail::new("a plugin name has to be text", "see `servo plugin --help`")
                })?;
                if name.replace(text).is_some() {
                    return Err(Fail::new(
                        "only one plugin name is accepted",
                        "pass one plugin id from `servo plugin ls`",
                    ));
                }
            }
            other => return Err(other.unexpected().into()),
        }
    }
    let Some(name) = name else {
        let verb = if enabled { "enable" } else { "disable" };
        return Err(Fail::new(
            format!("`plugin {verb}` needs a plugin name"),
            "pass a plugin id from `servo plugin ls`",
        ));
    };
    Ok(Command::Plugin(if enabled {
        PluginArgs::Enable { name, json }
    } else {
        PluginArgs::Disable { name, json }
    }))
}

fn config_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let Some(arg) = parser.next()? else {
        return Ok(Command::Config(ConfigArgs::List { json: false }));
    };
    match arg {
        Short('h') | Long("help") => Ok(Command::Help(HelpTopic::Config)),
        Long("json") => config_list_args(parser, true),
        Value(value) => {
            let sub = value.into_string().map_err(|_| {
                Fail::new("a sub-command has to be text", "see `servo config --help`")
            })?;
            match verbs::resolve(HelpTopic::Config, &sub).map(|verb| verb.name) {
                Some("get") => config_key_args(parser, HelpTopic::ConfigGet).map(|key| {
                    key.map_or(Command::Help(HelpTopic::ConfigGet), |key| {
                        Command::Config(ConfigArgs::Get { key })
                    })
                }),
                Some("set") => config_set_args(parser),
                Some("ls") => config_list_args(parser, false),
                Some("unset") => config_key_args(parser, HelpTopic::ConfigUnset).map(|key| {
                    key.map_or(Command::Help(HelpTopic::ConfigUnset), |key| {
                        Command::Config(ConfigArgs::Unset { key })
                    })
                }),
                Some("edit") => config_edit_args(parser),
                _ => Err(Fail::new(
                    format!("`config {sub}` is not a sub-command"),
                    "the sub-commands are `get`, `set`, `ls`, `unset`, and `edit`",
                )),
            }
        }
        other => Err(Fail::new(
            other.unexpected().to_string(),
            "options belong to a sub-command; see `servo config --help`",
        )),
    }
}

/// The one key `config get` and `config unset` take, or `None` when help was
/// asked for instead.
fn config_key_args(parser: &mut lexopt::Parser, topic: HelpTopic) -> Result<Option<String>, Fail> {
    let verb = if topic == HelpTopic::ConfigGet {
        "get"
    } else {
        "unset"
    };
    let mut key = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(None),
            Value(value) => {
                let text = value
                    .into_string()
                    .map_err(|_| Fail::new("a key has to be text", "see `servo config --help`"))?;
                if key.replace(text).is_some() {
                    return Err(Fail::new(
                        format!("`config {verb}` takes one key"),
                        "quote a key segment that holds a space",
                    ));
                }
            }
            other => return Err(other.unexpected().into()),
        }
    }
    key.map(Some).ok_or_else(|| {
        Fail::new(
            format!("`config {verb}` needs a key"),
            "name one, such as `tui.bash_verbosity`",
        )
    })
}

fn config_set_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let text = |value: OsString| {
        value.into_string().map_err(|_| {
            Fail::new(
                "a key and a value have to be text",
                "see `servo config set --help`",
            )
        })
    };
    let mut key = None;
    loop {
        if key.is_some() {
            // Taken whole, so a value that starts with `-`, such as `-5`, is a
            // value rather than an option.
            let Some(value) = parser.raw_args()?.next() else {
                break;
            };
            let key = key.take().expect("the key was read");
            if let Some(extra) = parser.raw_args()?.next() {
                return Err(Fail::new(
                    format!(
                        "`config set` takes one value, but `{}` came after it",
                        extra.to_string_lossy()
                    ),
                    "quote a value with spaces, such as '[\"A\", \"B\"]'",
                ));
            }
            return Ok(Command::Config(ConfigArgs::Set {
                key,
                value: text(value)?,
            }));
        }
        let Some(arg) = parser.next()? else {
            break;
        };
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::ConfigSet)),
            Value(value) => key = Some(text(value)?),
            other => return Err(other.unexpected().into()),
        }
    }
    Err(match key {
        None => Fail::new(
            "`config set` needs a key and a value",
            "such as `servo config set tui.bash_verbosity output`",
        ),
        Some(key) => Fail::new(
            format!("`config set {key}` needs a value"),
            "pass the value after the key; `servo config unset` removes a key",
        ),
    })
}

fn config_list_args(parser: &mut lexopt::Parser, mut json: bool) -> Result<Command, Fail> {
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::ConfigList)),
            Long("json") => json = true,
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Config(ConfigArgs::List { json }))
}

fn config_edit_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    match parser.next()? {
        None => Ok(Command::Config(ConfigArgs::Edit)),
        Some(Short('h') | Long("help")) => Ok(Command::Help(HelpTopic::ConfigEdit)),
        Some(other) => Err(other.unexpected().into()),
    }
}

fn inspect_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let Some(arg) = parser.next()? else {
        return Err(Fail::new(
            "`session inspect` needs a subject",
            "the subjects are `--system-prompt`, `request`, and `response`; see `servo session inspect --help`",
        ));
    };
    match arg {
        Short('h') | Long("help") => Ok(Command::Help(HelpTopic::SessionInspect)),
        Long("system-prompt") => {
            let mut json = false;
            while let Some(arg) = parser.next()? {
                match arg {
                    Long("json") => json = true,
                    Short('h') | Long("help") => {
                        return Ok(Command::Help(HelpTopic::SessionInspect));
                    }
                    other => return Err(other.unexpected().into()),
                }
            }
            Ok(Command::Session(SessionArgs::Inspect(
                InspectArgs::SystemPrompt { json },
            )))
        }
        Value(value) => {
            let subject = value
                .into_string()
                .map_err(|_| Fail::new("an inspect subject has to be text", "try `request`"))?;
            let response =
                match verbs::resolve(HelpTopic::SessionInspect, &subject).map(|verb| verb.name) {
                    Some("request") => false,
                    Some("response") => true,
                    _ => {
                        return Err(Fail::new(
                            format!("`session inspect {subject}` is not a subject"),
                            "the subjects are `--system-prompt`, `request`, and `response`",
                        ));
                    }
                };
            let topic = if response {
                HelpTopic::SessionInspectResponse
            } else {
                HelpTopic::SessionInspectRequest
            };
            let event = if response {
                "model.response"
            } else {
                "model.request"
            };
            let mut json = false;
            let mut positionals = Vec::new();
            while let Some(arg) = parser.next()? {
                match arg {
                    Value(value) => positionals.push(value.into_string().map_err(|_| {
                        Fail::new(
                            "arguments have to be text",
                            "see `servo session inspect --help`",
                        )
                    })?),
                    Long("json") if response => json = true,
                    Short('h') | Long("help") => return Ok(Command::Help(topic)),
                    other => return Err(other.unexpected().into()),
                }
            }
            let [session, seq] = <[String; 2]>::try_from(positionals).map_err(|_| {
                Fail::new(
                    format!("`session inspect {subject}` takes a session and a seq"),
                    "both come from `servo session ls --json`",
                )
            })?;
            let seq = seq.parse().map_err(|_| {
                Fail::new(
                    format!("`{seq}` is not an event number"),
                    format!("it is the `seq` of a `{event}` event"),
                )
            })?;
            let inspect = if response {
                InspectArgs::Response { session, seq, json }
            } else {
                InspectArgs::Request { session, seq }
            };
            Ok(Command::Session(SessionArgs::Inspect(inspect)))
        }
        other => Err(other.unexpected().into()),
    }
}

/// The help text for one command, written rather than generated.
///
/// Help is progressive disclosure: [`HelpTopic::Root`] is the index a model can
/// afford to read at any time, so it carries the command list and nothing else,
/// and a command's options are paid for only when its own `--help` is asked for.
/// Both are product surface, so every line is written out here and reviewed.
pub(crate) fn help(topic: HelpTopic, access: Access) -> String {
    let text = match topic {
        HelpTopic::Root => ROOT_HELP,
        HelpTopic::Run => RUN_HELP,
        HelpTopic::Session => SESSION_HELP,
        HelpTopic::SessionLs => SESSION_LS_HELP,
        HelpTopic::SessionResume => SESSION_RESUME_HELP,
        HelpTopic::SessionFork => SESSION_FORK_HELP,
        HelpTopic::SessionRename => SESSION_RENAME_HELP,
        HelpTopic::SessionInspect => SESSION_INSPECT_HELP,
        HelpTopic::SessionInspectRequest => SESSION_INSPECT_REQUEST_HELP,
        HelpTopic::SessionInspectResponse => SESSION_INSPECT_RESPONSE_HELP,
        HelpTopic::Secret => SECRET_HELP,
        HelpTopic::SecretLs => SECRET_LS_HELP,
        HelpTopic::SecretSet => SECRET_SET_HELP,
        HelpTopic::SecretGet => SECRET_GET_HELP,
        HelpTopic::SecretRm => SECRET_RM_HELP,
        HelpTopic::Trust => TRUST_HELP,
        HelpTopic::TrustStatus => TRUST_STATUS_HELP,
        HelpTopic::TrustGrant => TRUST_GRANT_HELP,
        HelpTopic::TrustRevoke => TRUST_REVOKE_HELP,
        HelpTopic::Plugin => PLUGIN_HELP,
        HelpTopic::PluginLs => PLUGIN_LS_HELP,
        HelpTopic::PluginEnable => PLUGIN_ENABLE_HELP,
        HelpTopic::PluginDisable => PLUGIN_DISABLE_HELP,
        HelpTopic::Sandbox => SANDBOX_HELP,
        HelpTopic::SandboxStatus => SANDBOX_STATUS_HELP,
        HelpTopic::Doctor => DOCTOR_HELP,
        HelpTopic::Mcp => MCP_HELP,
        HelpTopic::McpLs => MCP_LS_HELP,
        HelpTopic::McpTools => MCP_TOOLS_HELP,
        HelpTopic::McpAdd => MCP_ADD_HELP,
        HelpTopic::McpRm => MCP_RM_HELP,
        HelpTopic::McpLogin => MCP_LOGIN_HELP,
        HelpTopic::McpApprove => MCP_APPROVE_HELP,
        HelpTopic::Skill => SKILL_HELP,
        HelpTopic::SkillLs => SKILL_LS_HELP,
        HelpTopic::SkillLoad => SKILL_LOAD_HELP,
        HelpTopic::Usage => USAGE_HELP,
        HelpTopic::Config => CONFIG_HELP,
        HelpTopic::ConfigGet => CONFIG_GET_HELP,
        HelpTopic::ConfigSet => CONFIG_SET_HELP,
        HelpTopic::ConfigList => CONFIG_LIST_HELP,
        HelpTopic::ConfigUnset => CONFIG_UNSET_HELP,
        HelpTopic::ConfigEdit => CONFIG_EDIT_HELP,
    };
    match access {
        Access::Human => text.to_owned(),
        Access::AgentBash => {
            if !matches!(
                verbs::topic_access(topic),
                Some(verbs::AgentAccess::Allowed)
            ) {
                return String::new();
            }
            // The index stays a list of what this caller can actually invoke.
            let text = hide_denied_commands(text, topic);
            match topic {
                HelpTopic::Root => without_options(&text, &["-c"])
                    .replace("List, enable, or disable plugins", "List plugins")
                    .replace(
                        "List, add, or remove MCP servers, or log in to one",
                        "List MCP servers and their tools",
                    ),
                HelpTopic::Run => without_options(&text, &["--worktree", "--no-worktree"]),
                _ => text,
            }
        }
    }
}

/// A help page with command-list rows this caller may not invoke, or read
/// about, removed along with their wrapped descriptions.
///
/// Which rows are hidden follows each verb's [`verbs::AgentAccess`] in the
/// table, so a new verb cannot be listed to an agent without an explicit
/// decision. Bare `servo` starts the terminal frontend and has no verb row.
fn hide_denied_commands(text: &str, topic: HelpTopic) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut in_commands = false;
    let mut dropping: Option<usize> = None;
    for line in text.lines() {
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();
        if let Some(depth) = dropping {
            if !trimmed.is_empty() && indent > depth {
                continue;
            }
            dropping = None;
        }
        if indent == 0 {
            in_commands = matches!(trimmed, "Commands:" | "Sub-commands:" | "Subjects:");
            kept.push_str(line);
            kept.push('\n');
            continue;
        }
        if !in_commands {
            kept.push_str(line);
            kept.push('\n');
            continue;
        }
        if trimmed.is_empty() {
            in_commands = false;
            kept.push_str(line);
            kept.push('\n');
            continue;
        }
        if indent > 2 {
            kept.push_str(line);
            kept.push('\n');
            continue;
        }
        let name = trimmed.split_whitespace().next().unwrap_or("");
        let hidden = (topic == HelpTopic::Root && name == "(none)")
            || matches!(
                verbs::resolve(topic, name).map(|verb| verb.access),
                Some(verbs::AgentAccess::Denied(_))
            );
        if hidden {
            dropping = Some(indent);
            continue;
        }
        kept.push_str(line);
        kept.push('\n');
    }
    kept
}

/// A help page with the options that begin with one of `flags` removed, along
/// with the lines that continue their descriptions.
///
/// A description that wraps continues on lines indented deeper than its flag, so
/// a filter by line prefix alone would leave the wrapped half behind.
fn without_options(text: &str, flags: &[&str]) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut dropping: Option<usize> = None;
    for line in text.lines() {
        let indent = line.len() - line.trim_start().len();
        if let Some(depth) = dropping {
            if indent > depth && !line.trim().is_empty() {
                continue;
            }
            dropping = None;
        }
        if flags.iter().any(|flag| line.trim_start().starts_with(flag)) {
            dropping = Some(indent);
            continue;
        }
        kept.push_str(line);
        kept.push('\n');
    }
    kept
}

const ROOT_HELP: &str = "\
Usage: servo [options] [command]

Commands:
  (none)                 Start an interactive session in the terminal
  run <task|->           Run one task headlessly and exit
  session <cmd>          List, resume, fork, or inspect a session
  skill <cmd>            List the skills a session here can load, or print one
  mcp <cmd>              List, add, or remove MCP servers, or log in to one
  usage [options]        Report the tokens and cost stored sessions used
  plugin <cmd>           List, enable, or disable plugins
  sandbox <cmd>          Show how commands would be confined
  trust <cmd>            Show, grant, or revoke trust for this project root
  secret <cmd>           Store, list, and remove secrets from the OS keychain
  config <cmd>           Read or change the user config file
  doctor [options]       Diagnose the installation and environment
  help [command]         Show this text, or one command's

Options:
  -c <key>=<value>       Set a config key for this run only; repeatable
  -h, --help             Show this text, or the one for a command
  -V, --version          Print the version and the build target

Run `servo <command> --help` for its arguments, options, and output.
";

const USAGE_HELP: &str = "\
Usage: servo usage [options]

Report the turns, requests, tokens, and cost that stored sessions recorded. It
reads the sessions' own logs and contacts no provider.

Options:
  --session <id>   One session, by a unique prefix of its id. Without it, the
                   session this command runs inside (SERVO_SESSION_ID) when
                   there is one, else every stored session, children included
  --since <date>   Count only requests sent on this UTC day or later, written
                   YYYY-MM-DD
  --json           Write one JSON object (schema_version, scope, rows, total,
                   unpriced_requests) instead of a table

The first line says what the report covers. The table has a row for each UTC day
and model, then a TOTAL. Cost uses the prices known now: the config's, under
`providers.<name>.pricing` or `providers.<name>.models.<id>.pricing`, with
`caching.read_per_mtok` and `caching.write_per_mtok` for cached and written
input, else the models.dev catalog's for a model the config does not price; a
model with no known price shows `-` and is counted below the table. CACHE READ,
CACHE WRITE, and HIT RATE show what the providers reported; `-` means no request
in the row reported it. Run from the model's bash tool, CACHE READ, CACHE WRITE,
and HIT RATE show `-` (`null` in JSON) and cost counts all input at the input
rate, so that nothing the model reads depends on a cache hit. Needs the
`budgeting` plugin, which `servo plugin enable budgeting` turns on.
";

const RUN_HELP: &str = "\
Usage: servo run <task|-> [options]

Run one task headlessly, then exit.

Arguments:
  <task>    What to do. `-` reads the task from stdin.

Options:
  --json                Write every event to stdout as JSON lines
  --attach <path>       Send a file with the task: a PNG, JPEG, GIF, or WebP
                        image, or a PDF. Repeat it for more than one
  --no-stream           Ask for the whole reply at once instead of the deltas as
                        they arrive, so the answer prints when the turn ends
                        rather than as it comes
      --bash-verbosity LEVEL
                        What a command block shows: description, command, or
                        output (default: command)
  -q, --quiet           Keep the command block, drop its output and progress
  -m, --model <spec>    Use `provider/model`, or `model` on the default provider
      --effort LEVEL, --thinking LEVEL
                        Ask for a reasoning effort level the model supports
  -r, --resume[=<id>]   Continue a session: the id after `=`, or the latest one
                        started in this directory by a person, not a child
                        session (a child resumes by its id while the session
                        that started it is still stored)
      --worktree[=<name>]
                        Work in a new git worktree on branch `servo/<name>`,
                        branched from this directory's HEAD (default name:
                        random)
      --no-worktree     Work in this directory even when worktree.auto is set
      --approve POLICY  When the sandbox refuses a command: `never` rerun it, or
                        `always` rerun it once with the narrow grant when it is
                        within permissions.approval.roots and .hosts (default:
                        permissions.approval.headless, else never)

The answer goes on stdout and progress on stderr. Exits 0 when the turn
completed, 1 on a model or tool failure, 2 on a usage or config problem, 3 when
interrupted, and 4 when a budget limit stopped the turn.
";

const SESSION_HELP: &str = "\
Usage: servo session <cmd>

Work with stored sessions. Without a command, list them.

Sub-commands:
  ls [options]       List sessions, newest first (alias: list)
  resume [id]        Resume a session in the terminal, keeping its transcript
  fork <id> [--at <turn>]
                     Copy a session up to a finished turn into a new one
  rename <id> <name>
                     Give a session a name
  inspect <subject>  Show the system prompt, re-encode a request, or show a response
";

const SESSION_LS_HELP: &str = "\
Usage: servo session ls [options]

List sessions, newest first. By default only those started in this directory.
Aliases: `list`.

Options:
  --all     List sessions from every directory
  --json    Print one JSON object per session
";

const SESSION_RESUME_HELP: &str = "\
Usage: servo session resume [id]

Resume a session in the terminal, keeping its transcript. Without an id, the
most recent session a person started in this directory; a child session resumes
by its id while the session that started it is still stored.
";

const SESSION_FORK_HELP: &str = "\
Usage: servo session fork <id> [--at <turn>]

Copy a session up to the end of a finished turn into a new session in the same
directory. The session is left as it was, and may be running.

Arguments:
  <id>         A session id, or enough of one to name it, as `servo session ls`
               prints it

Options:
  --at <turn>  The turn to end on, counted from 1 (default: the latest finished)

Prints the new session's id and how to resume it.
";

const SESSION_RENAME_HELP: &str = "\
Usage: servo session rename <id> <name>

Give a session a name, which a listing shows as its title in place of the first
line of its first message. Naming it again replaces the name.

Arguments:
  <id>         A session id, or enough of one to name it, as `servo session ls`
               prints it
  <name>       The words after the id, joined by single spaces. One line, cut to
               60 characters; a name that starts with a dash follows `--`

A session another servo process is running cannot be renamed from here; use
`/rename` inside it. Prints the name as it is stored.
";

const SESSION_INSPECT_HELP: &str = "\
Usage: servo session inspect <subject>

Subjects:
  --system-prompt [--json]  The rendered prompt, its tool schema, and the size of
                            each contribution
  request <session> <seq>   Re-encode a stored request and check its hash
  response <session> <seq> [--json]
                            Read a stored response and check its parsed reply
";

const SESSION_INSPECT_REQUEST_HELP: &str = "\
Usage: servo session inspect request <session> <seq>

Re-encode one stored request and compare the bytes with the recorded hash.

Arguments:
  <session>    A session id, as `servo session ls` prints it
  <seq>        The `seq` of that session's `model.request` event
";

const SESSION_INSPECT_RESPONSE_HELP: &str = "\
Usage: servo session inspect response <session> <seq> [--json]

Read the parsed reply recorded by a `model.response` event and verify its blob.

The stored bytes are Servo's parsed reply, not provider wire bytes; raw wire
bytes and SSE frames are not stored. Verification succeeds only when the blob
hashes to the name the event cites and matches every field of the event.

Arguments:
  <session>    A session id, as `servo session ls` prints it
  <seq>        The `seq` of that session's `model.response` event

Options:
  --json    Print one JSON report
";

const SECRET_HELP: &str = "\
Usage: servo secret <cmd>

Manage secrets in the system keychain. Without a command, list them.

Sub-commands:
  ls [options]       List stored secrets and when each was last updated (alias: list)
  set <name>         Store a value read from stdin, replacing any existing value
  get <name>         Print a secret's value to stdout
  rm <name>          Remove a secret (aliases: remove, delete)
";

const SECRET_LS_HELP: &str = "\
Usage: servo secret ls [options]

List stored secrets, without the keychain prefix and never their values, with
when each was last updated as a UTC date and time and how many whole days ago.
Aliases: `list`.

Options:
  --json    Print one JSON object per secret, with its name and update time
";

const SECRET_SET_HELP: &str = "\
Usage: servo secret set <name>

Store a secret in the system keychain, replacing any existing value. The value
is read from stdin, so it stays out of shell history and the process list; one
trailing newline is removed and an empty value is rejected.

Arguments:
  <name>    The logical name, such as `provider/openai`
";

const SECRET_GET_HELP: &str = "\
Usage: servo secret get <name>

Print a secret's value to stdout, with nothing else on stdout. Exits nonzero
when no secret has that name.

Arguments:
  <name>    The logical name, such as `provider/openai`
";

const SECRET_RM_HELP: &str = "\
Usage: servo secret rm <name>

Remove a secret from the system keychain and report whether it existed.
Aliases: `remove`, `delete`.

Arguments:
  <name>    The logical name, such as `provider/openai`
";

const SANDBOX_HELP: &str = "\
Usage: servo sandbox <cmd>

How commands would be confined in this directory, without starting a session.

Sub-commands:
  status [options]   Show the executor, network policy, and protected paths
";

const SANDBOX_STATUS_HELP: &str = "\
Usage: servo sandbox status [options]

Report the `sandbox.mode` executor this build selected, whether it is available,
the effective network policy, the writable and protected paths, whether hosted
commands run outside containment, and the egress broker when one is used.

Options:
  --json    Print one versioned JSON object (schema_version 1)
";

const DOCTOR_HELP: &str = "\
Usage: servo doctor [options]

Check the installation, configuration, plugins, credentials, trust, terminal,
Git, and diagnostic log without changing anything. It never reads secret values
or keychain entries.

Options:
  --json                 Print one versioned JSON object (schema_version 1)
  -d, --diagnostic       Print a bounded diagnostic bundle for a bug report

Exit status is 1 when any check fails, and 0 otherwise.
";

const SKILL_HELP: &str = "\
Usage: servo skill <cmd>

The skills a session in this directory could load. Without a command, list them.
A skill is a directory holding a `SKILL.md`, found in the user's and the
project's skill directories (see the `skills` config entry). Project skills load
only once the project is trusted.

Sub-commands:
  ls [options]       List the skills, and what was left out (alias: list)
  load <name>        Print a skill's instructions and the files it carries
";

const SKILL_LS_HELP: &str = "\
Usage: servo skill ls [options]

List every skill a session here can load, with where it came from, then the
skills that share a name with an earlier one, the ones skipped as invalid and
why, and any project skills withheld because the project is not trusted.
Aliases: `list`.

Options:
  --json    Print one versioned JSON object (schema_version 1)
";

const SKILL_LOAD_HELP: &str = "\
Usage: servo skill load <name>

Print what the model gets from `skill load <name>`: the skill's instructions (the
first 200 lines), the path to its directory, and the other files it carries.

Arguments:
  <name>    A skill name from `servo skill ls`
";

const TRUST_HELP: &str = "\
Usage: servo trust <cmd>

Manage trust for the current project workspace and its `.servo.json`. Without a
command, show whether this project is trusted. Trust is keyed by the canonical
project root and stored in `$SERVO_HOME/trust.json`, outside project config.

Sub-commands:
  status [options]   Show the project root and whether it is trusted
  grant              Trust this project
  revoke             Revoke trust for this project
";

const TRUST_STATUS_HELP: &str = "\
Usage: servo trust status [options]

Show the canonical project root for the current directory and whether this
project is trusted.

Options:
  --json    Print one JSON object with `root` and `trusted`
";

const TRUST_GRANT_HELP: &str = "\
Usage: servo trust grant

Trust this project and allow its `.servo.json` to load. The project root is the
canonical directory, or the nearest ancestor holding `.git`.
";

const TRUST_REVOKE_HELP: &str = "\
Usage: servo trust revoke

Remove trust for this project. Takes effect on the next start.
";

const PLUGIN_HELP: &str = "\
Usage: servo plugin <cmd>

What this build installs. Without a command, list the plugins.

Sub-commands:
  ls [options]             List every plugin, whether it is on, and what it adds (alias: list)
  enable <name> [options]  Turn a plugin on in the user config
  disable <name> [options] Turn a plugin off in the user config
";

const PLUGIN_LS_HELP: &str = "\
Usage: servo plugin ls [options]

List every plugin this build links, in load order, with whether the settings left
it on and what it contributes: its commands, hooks, prompt blocks, slash commands,
frontends, providers, executors, context policies, external commands, secret
stores, and redactors. A plugin that is off is still listed, because it is still
in the build. Aliases: `list`.

Options:
  --json    Print one JSON object per plugin
";

const PLUGIN_ENABLE_HELP: &str = "\
Usage: servo plugin enable <name> [options]

Remove `<name>.disabled` from the user config, then report the rebuilt
contributions and when they take effect. Refused for a plugin this build or the
running session cannot run without.

Options:
  --json    Print one JSON object for the resulting plugin
";

const PLUGIN_DISABLE_HELP: &str = "\
Usage: servo plugin disable <name> [options]

Write `<name>.disabled = true` in the user config, preserving comments and
formatting, then report the rebuilt contributions and when they take effect.
Refused for a required plugin, the active frontend, a provider, executor, or
context policy the session is using, or the secret store a provider key in use
is read from.

Options:
  --json    Print one JSON object for the resulting plugin
";

const MCP_HELP: &str = "\
Usage: servo mcp <cmd>

The MCP servers this install is configured with. Without a command, list them.

Sub-commands:
  ls [options]             List every server with its status and tool count (alias: list)
  tools <name> [options]   List one server's tools
  add <name> [options]     Add a server to the config
  rm <name> [options]      Remove a server from the config (aliases: remove, delete)
  login <name>             Log in to a remote server with OAuth
  approve <name>           Approve one project server's exact definition
";

const MCP_LS_HELP: &str = "\
Usage: servo mcp ls [options]

Connect to every configured server and list it with its type, scope, status, tool
count, and the file that defines it. A definition that a nearer file overrides is
listed as shadowed. A server that cannot be started is a row with its reason, not
a failed command. Aliases: `list`.

Options:
  --json    Print an array of objects: name, type, scope, source, status, and,
            where they apply, error, tools, and shadowed_by
";

const MCP_TOOLS_HELP: &str = "\
Usage: servo mcp tools <name> [options]

List the tools of one server, as `mcp-<name>` does: each tool's name and the first
line of its description. Exits 1 when the server cannot be started or reached.

Arguments:
  <name>    A server name, as `servo mcp ls` prints it

Options:
  --json    Print an array of objects: name, title, description, and input_schema
";

const MCP_ADD_HELP: &str = "\
Usage: servo mcp add <name> [options] -- <command> [args...]
       servo mcp add <name> --url <url> [options]

Add a server to the config, keeping the file's comments and formatting. A program
after `--` makes a stdio server, and `--url` makes a remote one. The entry is
checked before anything is written, and a name already defined in the target file
is refused. The server starts with the next session, or after `/reload` in a
running one.

No option takes a secret value: store it with `servo secret set <name>`, then name
it with `--env-secret`, `--header-secret`, or `--oauth-client-secret`.

Options:
      --scope SCOPE          Write to the `user` config (default), or to the
                             trusted project's `.servo.json`
      --description TEXT     The server's line in the command index
      --env KEY=VALUE        Set an environment variable for the program
      --env-secret KEY=SECRET
                             Set one from a stored secret
      --type TYPE            `stdio`, `http` (Streamable HTTP), or `sse` (legacy
                             HTTP+SSE); `http` when --url is given
      --url URL              The server's address
      --insecure             Allow a plain http URL, for a trusted local server
      --header NAME=VALUE    Send a header with every request
      --header-secret NAME=SECRET
                             Send a header whose value is a stored secret
      --oauth-client-id ID   Use a pre-registered OAuth client
      --oauth-client-secret SECRET
                             The stored secret holding that client's secret
      --oauth-scope SCOPE    Ask for an OAuth scope (repeatable)
      --oauth-callback-port PORT
                             Listen for the login callback on this port
";

const MCP_RM_HELP: &str = "\
Usage: servo mcp rm <name> [options]

Remove a server from the config, keeping the file's comments and formatting. In
project scope that is the nearest project file that defines it. When no other file
still defines the name, its stored OAuth login is deleted too. The server stops
with the next session, or after `/reload` in a running one. Aliases: `remove`,
`delete`.

Options:
  --scope SCOPE    Remove from the `user` config (default), or from the project's
                   `.servo.json`
";

const MCP_LOGIN_HELP: &str = "\
Usage: servo mcp login <name>

Log in to a remote (`http` or `sse`) server with OAuth: print the authorization
URL, open it in the browser, and wait up to five minutes for the callback. The
credentials are stored in the secret store as `mcp/<name>`. Refused for a stdio
server.
";

const MCP_APPROVE_HELP: &str = "\
Usage: servo mcp approve <name>

Approve one MCP server defined in the trusted project's config. Approval covers
that exact anchored definition; any change to the server's definition invalidates
it. A project server does not start, connect, or log in until it is approved.
User-scoped servers are always approved and need no approval.
";

const CONFIG_HELP: &str = "\
Usage: servo config <cmd>

Read and write the user config file: `~/.servo/config.json`, or `$SERVO_CONFIG`.
A project's `.servo.json` is never read or written here. Without a command, list
the keys the file sets.

Sub-commands:
  get <key>              Print the value the user config sets at a key
  set <key> <value>      Set a key, keeping comments and formatting
  ls [options]           List every key the user config sets (alias: list)
  unset <key>            Remove a key
  edit                   Open the user config in $VISUAL or $EDITOR

A key is dot-separated, such as `tui.bash_verbosity`. Quote a name that holds a
dot, `providers.openai.models.\"gpt-4.1\".context_window`, or bracket it,
`providers.openai.models[gpt-4.1].context_window`.
";

const CONFIG_GET_HELP: &str = "\
Usage: servo config get <key>

Print the value the user config file sets at <key>: a string as it is, anything
else as JSON. Exits 1 with no output when the file does not set the key, and 2
when this build does not read that key.
";

const CONFIG_SET_HELP: &str = "\
Usage: servo config set <key> <value>

Set <key> in the user config file, keeping its comments, trailing commas, and the
order of its keys. <value> is JSON when it parses as JSON (`5000`, `true`,
`[\"A\",\"B\"]`) and the text itself otherwise (`output`); quote a string that
would parse as JSON, `'\"true\"'`. Missing blocks are created, and the whole file
is validated before it is written, so a refused value leaves it untouched.

It then says when a running servo applies the change: after `/reload`, in the
next session, or after a restart. A new `servo` reads it straight away. Setting
`<plugin>.disabled` is the same change as `servo plugin enable|disable`, with the
same refusals.
";

const CONFIG_LIST_HELP: &str = "\
Usage: servo config ls [options]

List every key the user config file sets, with its value as JSON. Project files,
the environment, and `-c` are not shown. Aliases: `list`.

Options:
  --json    Print one JSON object per key, with `key` and `value`
";

const CONFIG_UNSET_HELP: &str = "\
Usage: servo config unset <key>

Remove <key> from the user config file, keeping everything else as it is written.
The block it was in stays, even when it is left empty. Validated and reported as
`servo config set` is; a key the file does not set is left alone.
";

const CONFIG_EDIT_HELP: &str = "\
Usage: servo config edit

Open a copy of the user config file in $VISUAL, or $EDITOR when that is unset, and
write it back when the editor exits 0 and the result is valid. A nonzero exit
leaves the config untouched. A result that does not validate, or a config that
changed while you edited, is refused too, and the draft is kept where the hint
says. Then it says when a running servo applies each changed key.
";

/// `help [command]`, where the command names a [`HelpTopic`].
fn help_args(parser: &mut lexopt::Parser) -> Result<Command, Fail> {
    let mut topic = HelpTopic::Root;
    while let Some(arg) = parser.next()? {
        let name = match arg {
            Value(value) => value
                .into_string()
                .map_err(|_| Fail::new("arguments have to be text", "see `servo --help`"))?,
            other => return Err(other.unexpected().into()),
        };
        topic = match verbs::resolve(topic, &name) {
            Some(verb) => verb.topic,
            None if topic == HelpTopic::Root => {
                return Err(Fail::new(
                    format!("`{name}` is not a command"),
                    "the commands are listed by `servo --help`",
                ));
            }
            None => {
                return Err(Fail::new(
                    format!("`{name}` is not a subject of the command before it"),
                    "see `servo --help` for the commands that take a subject",
                ));
            }
        };
    }
    Ok(Command::Help(topic))
}

#[cfg(test)]
mod tests;
