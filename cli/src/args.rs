//! The command line, parsed by hand.
//!
//! `lexopt` only tells us which token came next; the grammar below is the
//! product surface, so it is written out rather than generated. Every failure
//! here is a usage error: two lines, `error:` in red over a dim `hint:`, exit 2.

use std::ffi::OsString;
use std::fmt;

use lexopt::prelude::*;
use servo_agent_core::BASH_ENV;
use servo_agent_plugin_mcp::{AddRequest, McpError, parse_scope};
use servo_agent_sdk::ApprovalPolicy;
use servo_agent_sdk::ConfigScope;
use servo_agent_sdk::{CommandLevel, ReasoningEffort};

use crate::style;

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
    Mcp(McpArgs),
    /// `-h`, `--help`, or `help [command]`: which text to print.
    Help(HelpTopic),
    /// `-V`, `--version`: where this build came from.
    Version,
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
            Command::Tui => Some(Fail::new(
                "`servo` opens an interactive session, which is not available from a bash tool call",
                "use `servo run <task>` for a headless task",
            )),
            Command::Session(SessionArgs::Resume { .. }) => Some(Fail::new(
                "`servo session resume` opens the terminal frontend, which is not available from a \
                 bash tool call",
                "use `servo run --resume` to continue a session headlessly",
            )),
            Command::Secret(_) => Some(Fail::new(
                "`servo secret` is not available from a bash tool call",
                "ask a person to manage secrets, or use `servo run <task>`",
            )),
            Command::Help(topic) if topic.is_secret() => Some(Fail::new(
                "`servo secret` is not available from a bash tool call",
                "ask a person to manage secrets, or use `servo run <task>`",
            )),
            // A command must not be able to widen its own session's sandbox.
            Command::Run(RunArgs {
                approve: Some(ApprovalPolicy::Always),
                ..
            }) => Some(Fail::new(
                "`--approve always` is not available from a bash tool call",
                "drop the flag; refused commands are not rerun",
            )),
            Command::Trust(_) => Some(Fail::new(
                "`servo trust` is not available from a bash tool call",
                "ask a person to trust or revoke a project",
            )),
            Command::Help(topic) if topic.is_trust() => Some(Fail::new(
                "`servo trust` is not available from a bash tool call",
                "ask a person to trust or revoke a project",
            )),
            Command::Plugin(PluginArgs::Enable { .. } | PluginArgs::Disable { .. }) => {
                Some(plugin_toggle_denied())
            }
            Command::Help(topic) if topic.is_plugin_toggle() => Some(plugin_toggle_denied()),
            Command::Mcp(McpArgs::Add(_) | McpArgs::Rm { .. } | McpArgs::Login { .. }) => {
                Some(mcp_admin_denied())
            }
            Command::Help(topic) if topic.is_mcp_admin() => Some(mcp_admin_denied()),
            _ => None,
        }
    }
}

/// The refusal for changing which plugins load: an agent that could disable one
/// could turn off the redaction or the sandbox its own session depends on.
fn plugin_toggle_denied() -> Fail {
    Fail::new(
        "`servo plugin enable|disable` is not available from a bash tool call",
        "ask a person to change plugins; `servo plugin ls` shows what is on",
    )
}

/// The refusal for changing which MCP servers run, or logging in to one: a server
/// is a program that runs on the host outside the sandbox, so an agent that could add
/// one could run anything, and a login is interactive.
fn mcp_admin_denied() -> Fail {
    Fail::new(
        "`servo mcp add`, `rm`, and `login` are not available from a bash tool call",
        "ask a person to change MCP servers; `servo mcp ls` and `servo mcp tools` show what is configured",
    )
}

/// `servo session`: what to do with stored sessions.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SessionArgs {
    Ls { all: bool, json: bool },
    Resume { id: Option<String> },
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
}

/// `servo sandbox`: what so far confines a session.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SandboxArgs {
    Status { json: bool },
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
    Mcp,
    McpLs,
    McpTools,
    McpAdd,
    McpRm,
    McpLogin,
}

impl HelpTopic {
    /// Whether this page documents a command an agent must not invoke or read
    /// about.
    fn is_secret(self) -> bool {
        matches!(
            self,
            Self::Secret | Self::SecretLs | Self::SecretSet | Self::SecretGet | Self::SecretRm
        )
    }

    /// Whether this page documents project-trust commands an agent must not
    /// invoke or read about.
    fn is_trust(self) -> bool {
        matches!(
            self,
            Self::Trust | Self::TrustStatus | Self::TrustGrant | Self::TrustRevoke
        )
    }

    /// Whether this page documents a command that changes which plugins load,
    /// which an agent must not invoke or read about.
    fn is_plugin_toggle(self) -> bool {
        matches!(self, Self::PluginEnable | Self::PluginDisable)
    }

    /// Whether this page documents a command that changes which MCP servers run, or
    /// logs in to one, which an agent must not invoke or read about.
    fn is_mcp_admin(self) -> bool {
        matches!(self, Self::McpAdd | Self::McpRm | Self::McpLogin)
    }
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
    /// `--resume[=<id>]`: continue a stored session, or the latest one in this
    /// directory when no id is attached.
    pub resume: Option<Resume>,
    /// `--approve`: how this run answers a request to rerun a refused command,
    /// over `permissions.approval.headless`.
    pub approve: Option<ApprovalPolicy>,
}

/// Which session `--resume` continues.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Resume {
    /// `--resume` alone: the latest session in the current directory.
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

/// Parse the arguments after `argv[0]`.
pub(crate) fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command, Fail> {
    let mut parser = lexopt::Parser::from_args(args);
    let Some(arg) = parser.next()? else {
        return Ok(Command::Tui);
    };
    let name = match arg {
        Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::Root)),
        // Answered before anything can resolve config or start a runtime: a
        // script probing an install must not need one to exist.
        Short('V') | Long("version") => return Ok(Command::Version),
        Value(value) => value,
        other => return Err(other.unexpected().into()),
    };
    let name = name
        .into_string()
        .map_err(|_| Fail::new("a command has to be text", "run `servo --help`"))?;
    match name.as_str() {
        "run" => run_args(&mut parser),
        "session" => session_args(&mut parser),
        "secret" => secret_args(&mut parser),
        "trust" => trust_args(&mut parser),
        "plugin" => plugin_args(&mut parser),
        "sandbox" => sandbox_args(&mut parser),
        "mcp" => mcp_args(&mut parser),
        "help" => help_args(&mut parser),
        other => Err(Fail::new(
            format!("`{other}` is not a command"),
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
    };
    while let Some(arg) = parser.next()? {
        match arg {
            Short('q') | Long("quiet") => args.quiet = true,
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
                let effort = ReasoningEffort::parse(&value).map_err(|problem| {
                    Fail::new(
                        format!("`--effort {value}` is not a reasoning level: {problem}"),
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
    Ok(Command::Run(args))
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
            match sub.as_str() {
                "ls" => ls_args(parser, false, false),
                "resume" => resume_args(parser),
                "inspect" => inspect_args(parser),
                other => Err(Fail::new(
                    format!("`session {other}` is not a sub-command"),
                    "the sub-commands are `ls`, `resume`, and `inspect`",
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
            match sub.as_str() {
                "ls" | "list" => secret_ls_args(parser, false),
                "set" => secret_name_args(parser, SecretSub::Set, HelpTopic::SecretSet),
                "get" => secret_name_args(parser, SecretSub::Get, HelpTopic::SecretGet),
                "rm" | "remove" | "delete" => {
                    secret_name_args(parser, SecretSub::Rm, HelpTopic::SecretRm)
                }
                other => Err(Fail::new(
                    format!("`secret {other}` is not a sub-command"),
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
            match sub.as_str() {
                "ls" | "list" => mcp_ls_args(parser, false),
                "tools" => mcp_tools_args(parser),
                "add" => mcp_add_args(parser),
                "rm" | "remove" | "delete" => mcp_rm_args(parser),
                "login" => mcp_login_args(parser),
                other => Err(Fail::new(
                    format!("`mcp {other}` is not a sub-command"),
                    "the sub-commands are `ls`, `tools`, `add`, `rm`, and `login`",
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
            match sub.as_str() {
                "status" => sandbox_status_args(parser, false),
                other => Err(Fail::new(
                    format!("`sandbox {other}` is not a command"),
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
            match sub.as_str() {
                "status" => trust_status_args(parser, false),
                "grant" => trust_leaf_args(parser, HelpTopic::TrustGrant, TrustArgs::Grant),
                "revoke" => trust_leaf_args(parser, HelpTopic::TrustRevoke, TrustArgs::Revoke),
                other => Err(Fail::new(
                    format!("`trust {other}` is not a sub-command"),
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
            match sub.as_str() {
                "ls" => plugin_ls_args(parser, false),
                "enable" => plugin_set_args(parser, true),
                "disable" => plugin_set_args(parser, false),
                other => Err(Fail::new(
                    format!("`plugin {other}` is not a sub-command"),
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
            let response = match subject.as_str() {
                "request" => false,
                "response" => true,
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
        HelpTopic::Mcp => MCP_HELP,
        HelpTopic::McpLs => MCP_LS_HELP,
        HelpTopic::McpTools => MCP_TOOLS_HELP,
        HelpTopic::McpAdd => MCP_ADD_HELP,
        HelpTopic::McpRm => MCP_RM_HELP,
        HelpTopic::McpLogin => MCP_LOGIN_HELP,
    };
    match access {
        Access::Human => text.to_owned(),
        Access::AgentBash => match topic {
            // The index stays a list of what this caller can actually invoke.
            HelpTopic::Root => without_lines(text, &["(none)", "secret <cmd>", "trust <cmd>"])
                .replace("List, enable, or disable plugins", "List plugins")
                .replace(
                    "List, add, or remove MCP servers, or log in to one",
                    "List MCP servers and their tools",
                ),
            HelpTopic::Session => without_lines(text, &["resume [id]"]),
            HelpTopic::Plugin => without_lines(text, &["enable <name>", "disable <name>"]),
            HelpTopic::Mcp => without_lines(text, &["add <name>", "rm <name>", "login <name>"]),
            _ => text.to_owned(),
        },
    }
}

/// A help page with the lines that begin with one of `prefixes` removed.
///
/// The text stays written out in one place; hiding is a filter over the reviewed
/// page rather than a second copy that could drift.
fn without_lines(text: &str, prefixes: &[&str]) -> String {
    let mut kept = String::with_capacity(text.len());
    for line in text.lines() {
        let trimmed = line.trim_start();
        if prefixes.iter().any(|prefix| trimmed.starts_with(prefix)) {
            continue;
        }
        kept.push_str(line);
        kept.push('\n');
    }
    kept
}

const ROOT_HELP: &str = "\
Usage: servo [command]

Commands:
  (none)                 Start an interactive session in the terminal
  run <task|->           Run one task headlessly and exit
  session <cmd>          List, resume, or inspect a session
  secret <cmd>           Store, list, and remove secrets from the OS keychain
  trust <cmd>            Show, grant, or revoke trust for this project root
  plugin <cmd>           List, enable, or disable plugins
  mcp <cmd>              List, add, or remove MCP servers, or log in to one
  sandbox <cmd>          Show how commands would be confined
  help [command]         Show this text, or one command's

Options:
  -h, --help             Show this text, or the one for a command
  -V, --version          Print the version and the build target

Run `servo <command> --help` for its arguments, options, and output.
";

const RUN_HELP: &str = "\
Usage: servo run <task|-> [options]

Run one task headlessly, then exit.

Arguments:
  <task>    What to do. `-` reads the task from stdin.

Options:
  --json                Write every event to stdout as JSON lines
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
                        in this directory
      --approve POLICY  When the sandbox refuses a command: `never` rerun it, or
                        `always` rerun it once with the narrow grant (default:
                        permissions.approval.headless, else never)

The answer goes on stdout and progress on stderr. Exits 0 when the turn
completed, 1 on a model or tool failure, 2 on a usage or config problem, and 3
when interrupted.
";

const SESSION_HELP: &str = "\
Usage: servo session <cmd>

Work with stored sessions. Without a command, list them.

Sub-commands:
  ls [options]       List sessions, newest first
  resume [id]        Resume a session in the terminal, keeping its transcript
  inspect <subject>  Show the system prompt, re-encode a request, or show a response
";

const SESSION_LS_HELP: &str = "\
Usage: servo session ls [options]

List sessions, newest first. By default only those started in this directory.

Options:
  --all     List sessions from every directory
  --json    Print one JSON object per session
";

const SESSION_RESUME_HELP: &str = "\
Usage: servo session resume [id]

Resume a session in the terminal, keeping its transcript. Without an id, the
most recent session in this directory.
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
  ls [options]             List every plugin, whether it is on, and what it adds
  enable <name> [options]  Turn a plugin on in the user config
  disable <name> [options] Turn a plugin off in the user config
";

const PLUGIN_LS_HELP: &str = "\
Usage: servo plugin ls [options]

List every plugin this build links, in load order, with whether the settings left
it on and what it contributes: its commands, hooks, prompt blocks, slash commands,
frontends, providers, executors, context policies, external commands, secret
stores, and redactors. A plugin that is off is still listed, because it is still
in the build.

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
        topic = match (topic, name.as_str()) {
            (HelpTopic::Root, name) => root_topic(name).ok_or_else(|| {
                Fail::new(
                    format!("`{name}` is not a command"),
                    "the commands are listed by `servo --help`",
                )
            })?,
            (HelpTopic::Session, "ls") => HelpTopic::SessionLs,
            (HelpTopic::Session, "resume") => HelpTopic::SessionResume,
            (HelpTopic::Session, "inspect") => HelpTopic::SessionInspect,
            (HelpTopic::SessionInspect, "request") => HelpTopic::SessionInspectRequest,
            (HelpTopic::SessionInspect, "response") => HelpTopic::SessionInspectResponse,
            (HelpTopic::Secret, "ls" | "list") => HelpTopic::SecretLs,
            (HelpTopic::Secret, "set") => HelpTopic::SecretSet,
            (HelpTopic::Secret, "get") => HelpTopic::SecretGet,
            (HelpTopic::Secret, "rm" | "remove" | "delete") => HelpTopic::SecretRm,
            (HelpTopic::Trust, "status") => HelpTopic::TrustStatus,
            (HelpTopic::Trust, "grant") => HelpTopic::TrustGrant,
            (HelpTopic::Trust, "revoke") => HelpTopic::TrustRevoke,
            (HelpTopic::Plugin, "ls") => HelpTopic::PluginLs,
            (HelpTopic::Plugin, "enable") => HelpTopic::PluginEnable,
            (HelpTopic::Plugin, "disable") => HelpTopic::PluginDisable,
            (HelpTopic::Sandbox, "status") => HelpTopic::SandboxStatus,
            (HelpTopic::Mcp, "ls" | "list") => HelpTopic::McpLs,
            (HelpTopic::Mcp, "tools") => HelpTopic::McpTools,
            (HelpTopic::Mcp, "add") => HelpTopic::McpAdd,
            (HelpTopic::Mcp, "rm" | "remove" | "delete") => HelpTopic::McpRm,
            (HelpTopic::Mcp, "login") => HelpTopic::McpLogin,
            (_, other) => {
                return Err(Fail::new(
                    format!("`{other}` is not a subject of the command before it"),
                    "see `servo --help` for the commands that take a subject",
                ));
            }
        };
    }
    Ok(Command::Help(topic))
}

fn root_topic(name: &str) -> Option<HelpTopic> {
    Some(match name {
        "run" => HelpTopic::Run,
        "session" => HelpTopic::Session,
        "secret" => HelpTopic::Secret,
        "trust" => HelpTopic::Trust,
        "plugin" => HelpTopic::Plugin,
        "sandbox" => HelpTopic::Sandbox,
        "mcp" => HelpTopic::Mcp,
        "help" => HelpTopic::Root,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Result<Command, Fail> {
        parse(args.iter().map(OsString::from))
    }

    #[test]
    fn no_arguments_is_the_interactive_session() {
        assert_eq!(parse_args(&[]).unwrap(), Command::Tui);
    }

    #[test]
    fn the_bash_marker_is_read_from_its_presence() {
        assert_eq!(Access::from_marker(None), Access::Human);
        assert_eq!(
            Access::from_marker(Some(std::ffi::OsStr::new("1"))),
            Access::AgentBash
        );
        assert_eq!(
            Access::from_marker(Some(std::ffi::OsStr::new(""))),
            Access::AgentBash
        );
    }

    #[test]
    fn an_agent_bash_call_is_refused_the_interactive_surfaces() {
        let access = Access::AgentBash;
        for argv in [
            &[][..],
            &["session", "resume"][..],
            &["session", "resume", "01ABC"][..],
        ] {
            let command = parse_args(argv).expect("a parsed command");
            let fail = access
                .denied(&command)
                .unwrap_or_else(|| panic!("{argv:?} should be refused"));
            assert!(
                fail.to_string()
                    .contains("not available from a bash tool call"),
                "{argv:?}: {fail}"
            );
        }
        for argv in [
            &["run", "task"][..],
            &["session"][..],
            &["session", "ls"][..],
            &["session", "inspect", "--system-prompt"][..],
            &["plugin"][..],
            &["--version"][..],
            &["--help"][..],
        ] {
            let command = parse_args(argv).expect("a parsed command");
            assert!(
                access.denied(&command).is_none(),
                "{argv:?} is still available"
            );
        }
        assert!(
            Access::Human.denied(&parse_args(&[]).unwrap()).is_none(),
            "a person still opens the terminal"
        );
    }

    #[test]
    fn an_agent_bash_call_does_not_see_interactive_surfaces_in_help() {
        let root = help(HelpTopic::Root, Access::AgentBash);
        assert!(!root.contains("(none)"), "{root}");
        assert!(root.contains("run <task|->"), "{root}");
        assert!(root.ends_with('\n'), "{root:?}");

        let session = help(HelpTopic::Session, Access::AgentBash);
        assert!(!session.contains("resume [id]"), "{session}");
        assert!(session.contains("inspect <subject>"), "{session}");
        assert!(session.ends_with('\n'), "{session:?}");

        let human = help(HelpTopic::Session, Access::Human);
        assert!(human.contains("resume [id]"), "{human}");
    }

    #[test]
    fn an_agent_bash_call_can_list_plugins() {
        for argv in [
            &["plugin"][..],
            &["plugin", "ls"][..],
            &["plugin", "ls", "--json"][..],
            &["plugin", "--help"][..],
            &["help", "plugin", "ls"][..],
        ] {
            let command = parse_args(argv).expect("a parsed command");
            assert!(
                Access::AgentBash.denied(&command).is_none(),
                "{argv:?} is still available"
            );
        }
    }

    #[test]
    fn an_agent_bash_call_cannot_toggle_or_read_about_toggling_plugins() {
        for argv in [
            &["plugin", "enable", "secrets"][..],
            &["plugin", "disable", "secrets"][..],
            &["plugin", "disable", "secrets", "--json"][..],
            &["plugin", "enable", "--help"][..],
            &["plugin", "disable", "--help"][..],
            &["help", "plugin", "enable"][..],
            &["help", "plugin", "disable"][..],
        ] {
            let command = parse_args(argv).expect("a parsed command");
            let fail = Access::AgentBash
                .denied(&command)
                .unwrap_or_else(|| panic!("{argv:?} should be refused"));
            assert!(
                fail.to_string()
                    .contains("not available from a bash tool call"),
                "{argv:?}: {fail}"
            );
            assert!(
                Access::Human.denied(&command).is_none(),
                "a person may run {argv:?}"
            );
        }
    }

    #[test]
    fn an_agent_bash_call_does_not_see_plugin_toggles_in_help() {
        let root = help(HelpTopic::Root, Access::AgentBash);
        assert!(root.contains("plugin <cmd>"), "{root}");
        assert!(!root.contains("enable, or disable plugins"), "{root}");

        let plugin = help(HelpTopic::Plugin, Access::AgentBash);
        assert!(plugin.contains("ls [options]"), "{plugin}");
        assert!(!plugin.contains("enable"), "{plugin}");
        assert!(!plugin.contains("disable"), "{plugin}");

        let human = help(HelpTopic::Plugin, Access::Human);
        assert!(human.contains("disable <name>"), "{human}");
        assert!(
            help(HelpTopic::Root, Access::Human).contains("enable, or disable plugins"),
            "a person still reads the whole index"
        );
    }

    #[test]
    fn every_secret_form_parses_and_alias_resolves() {
        assert_eq!(
            parse_args(&["secret"]).unwrap(),
            Command::Secret(SecretArgs::Ls { json: false })
        );
        assert_eq!(
            parse_args(&["secret", "list"]).unwrap(),
            Command::Secret(SecretArgs::Ls { json: false })
        );
        assert_eq!(
            parse_args(&["secret", "ls", "--json"]).unwrap(),
            Command::Secret(SecretArgs::Ls { json: true })
        );
        assert_eq!(
            parse_args(&["secret", "--json"]).unwrap(),
            Command::Secret(SecretArgs::Ls { json: true })
        );
        for sub in ["set", "get", "rm"] {
            assert_eq!(
                parse_args(&["secret", sub, "provider/openai"]).unwrap(),
                Command::Secret(match sub {
                    "set" => SecretArgs::Set {
                        name: "provider/openai".to_owned()
                    },
                    "get" => SecretArgs::Get {
                        name: "provider/openai".to_owned()
                    },
                    _ => SecretArgs::Rm {
                        name: "provider/openai".to_owned()
                    },
                }),
                "secret {sub}"
            );
        }
        for sub in ["remove", "delete"] {
            assert_eq!(
                parse_args(&["secret", sub, "provider/openai"]).unwrap(),
                Command::Secret(SecretArgs::Rm {
                    name: "provider/openai".to_owned()
                }),
                "secret {sub}"
            );
        }
        let error = parse_args(&["secret", "set", "a", "b"]).unwrap_err();
        assert!(error.problem.contains("one name"), "{}", error.problem);
        assert!(error.hint.contains("stdin"), "{}", error.hint);
        let error = parse_args(&["secret", "set"]).unwrap_err();
        assert!(error.problem.contains("needs a name"), "{}", error.problem);
        let error = parse_args(&["secret", "get"]).unwrap_err();
        assert!(error.problem.contains("needs a name"), "{}", error.problem);
        let error = parse_args(&["secret", "rm"]).unwrap_err();
        assert!(error.problem.contains("needs a name"), "{}", error.problem);
        let error = parse_args(&["secret", "bogus"]).unwrap_err();
        assert!(
            error.problem.contains("not a sub-command"),
            "{}",
            error.problem
        );
        assert!(parse_args(&["secret", "ls", "--bogus"]).is_err());
    }

    #[test]
    fn every_secret_help_topic_is_reachable() {
        assert_eq!(
            parse_args(&["secret", "--help"]).unwrap(),
            Command::Help(HelpTopic::Secret)
        );
        assert_eq!(
            parse_args(&["secret", "ls", "--help"]).unwrap(),
            Command::Help(HelpTopic::SecretLs)
        );
        assert_eq!(
            parse_args(&["secret", "list", "--help"]).unwrap(),
            Command::Help(HelpTopic::SecretLs)
        );
        assert_eq!(
            parse_args(&["secret", "set", "--help"]).unwrap(),
            Command::Help(HelpTopic::SecretSet)
        );
        assert_eq!(
            parse_args(&["secret", "get", "--help"]).unwrap(),
            Command::Help(HelpTopic::SecretGet)
        );
        assert_eq!(
            parse_args(&["secret", "rm", "--help"]).unwrap(),
            Command::Help(HelpTopic::SecretRm)
        );
        assert_eq!(
            parse_args(&["help", "secret"]).unwrap(),
            Command::Help(HelpTopic::Secret)
        );
        for (argv, topic) in [
            (&["help", "secret", "ls"][..], HelpTopic::SecretLs),
            (&["help", "secret", "list"][..], HelpTopic::SecretLs),
            (&["help", "secret", "set"][..], HelpTopic::SecretSet),
            (&["help", "secret", "get"][..], HelpTopic::SecretGet),
            (&["help", "secret", "rm"][..], HelpTopic::SecretRm),
            (&["help", "secret", "remove"][..], HelpTopic::SecretRm),
            (&["help", "secret", "delete"][..], HelpTopic::SecretRm),
        ] {
            assert_eq!(parse_args(argv).unwrap(), Command::Help(topic), "{argv:?}");
        }
        let help_text = help(HelpTopic::Secret, Access::Human);
        assert!(help_text.contains("ls"), "{help_text}");
        assert!(help_text.contains("list"), "alias visible: {help_text}");
        assert!(help_text.contains("set <name>"), "{help_text}");
        assert!(help_text.contains("get <name>"), "{help_text}");
        assert!(help_text.contains("rm <name>"), "{help_text}");
        assert!(help_text.contains("remove"), "alias visible: {help_text}");
        assert!(help_text.contains("delete"), "alias visible: {help_text}");
        assert!(help(HelpTopic::SecretLs, Access::Human).contains("--json"));
    }

    #[test]
    fn an_agent_bash_call_cannot_manage_or_read_about_secrets() {
        let access = Access::AgentBash;
        for argv in [
            &["secret"][..],
            &["secret", "ls"][..],
            &["secret", "list", "--json"][..],
            &["secret", "set", "provider/openai"][..],
            &["secret", "get", "provider/openai"][..],
            &["secret", "rm", "provider/openai"][..],
            &["secret", "--help"][..],
            &["secret", "get", "--help"][..],
            &["help", "secret"][..],
            &["help", "secret", "set"][..],
        ] {
            let command = parse_args(argv).expect("a parsed command");
            let fail = access
                .denied(&command)
                .unwrap_or_else(|| panic!("{argv:?} should be refused"));
            assert!(
                fail.to_string()
                    .contains("not available from a bash tool call"),
                "{argv:?}: {fail}"
            );
        }
        let root = help(HelpTopic::Root, Access::AgentBash);
        assert!(!root.contains("secret"), "{root}");
        let human = help(HelpTopic::Root, Access::Human);
        assert!(human.contains("secret <cmd>"), "{human}");
    }

    #[test]
    fn every_trust_form_parses() {
        assert_eq!(
            parse_args(&["trust"]).unwrap(),
            Command::Trust(TrustArgs::Status { json: false })
        );
        assert_eq!(
            parse_args(&["trust", "status"]).unwrap(),
            Command::Trust(TrustArgs::Status { json: false })
        );
        assert_eq!(
            parse_args(&["trust", "status", "--json"]).unwrap(),
            Command::Trust(TrustArgs::Status { json: true })
        );
        assert_eq!(
            parse_args(&["trust", "--json"]).unwrap(),
            Command::Trust(TrustArgs::Status { json: true })
        );
        assert_eq!(
            parse_args(&["trust", "grant"]).unwrap(),
            Command::Trust(TrustArgs::Grant)
        );
        assert_eq!(
            parse_args(&["trust", "revoke"]).unwrap(),
            Command::Trust(TrustArgs::Revoke)
        );
        assert!(parse_args(&["trust", "grant", "--json"]).is_err());
        assert!(parse_args(&["trust", "bogus"]).is_err());
    }

    #[test]
    fn every_trust_help_topic_is_reachable() {
        assert_eq!(
            parse_args(&["trust", "--help"]).unwrap(),
            Command::Help(HelpTopic::Trust)
        );
        assert_eq!(
            parse_args(&["trust", "status", "--help"]).unwrap(),
            Command::Help(HelpTopic::TrustStatus)
        );
        assert_eq!(
            parse_args(&["trust", "grant", "--help"]).unwrap(),
            Command::Help(HelpTopic::TrustGrant)
        );
        assert_eq!(
            parse_args(&["trust", "revoke", "--help"]).unwrap(),
            Command::Help(HelpTopic::TrustRevoke)
        );
        for (argv, topic) in [
            (&["help", "trust"][..], HelpTopic::Trust),
            (&["help", "trust", "status"][..], HelpTopic::TrustStatus),
            (&["help", "trust", "grant"][..], HelpTopic::TrustGrant),
            (&["help", "trust", "revoke"][..], HelpTopic::TrustRevoke),
        ] {
            assert_eq!(parse_args(argv).unwrap(), Command::Help(topic), "{argv:?}");
        }
        let text = help(HelpTopic::Trust, Access::Human);
        assert!(text.contains("status"), "{text}");
        assert!(text.contains("grant"), "{text}");
        assert!(text.contains("revoke"), "{text}");
        assert!(help(HelpTopic::TrustStatus, Access::Human).contains("--json"));
    }

    #[test]
    fn approve_takes_a_policy_and_nothing_else() {
        let Command::Run(args) = parse_args(&["run", "--approve", "always", "x"]).unwrap() else {
            panic!("a run");
        };
        assert_eq!(args.approve, Some(ApprovalPolicy::Always));
        let Command::Run(args) = parse_args(&["run", "x"]).unwrap() else {
            panic!("a run");
        };
        assert_eq!(args.approve, None, "config decides");
        assert!(parse_args(&["run", "--approve", "yes", "x"]).is_err());
        assert!(parse_args(&["run", "x", "--approve"]).is_err());
    }

    #[test]
    fn an_agent_bash_call_cannot_approve_its_own_escalations() {
        let always = parse_args(&["run", "--approve", "always", "x"]).unwrap();
        let never = parse_args(&["run", "--approve", "never", "x"]).unwrap();

        assert!(Access::AgentBash.denied(&always).is_some());
        assert!(Access::AgentBash.denied(&never).is_none());
        assert!(Access::Human.denied(&always).is_none());
    }

    #[test]
    fn an_agent_bash_call_cannot_manage_or_read_about_trust() {
        let access = Access::AgentBash;
        for argv in [
            &["trust"][..],
            &["trust", "status"][..],
            &["trust", "status", "--json"][..],
            &["trust", "grant"][..],
            &["trust", "revoke"][..],
            &["trust", "--help"][..],
            &["trust", "grant", "--help"][..],
            &["help", "trust"][..],
            &["help", "trust", "grant"][..],
        ] {
            let command = parse_args(argv).expect("a parsed command");
            let fail = access
                .denied(&command)
                .unwrap_or_else(|| panic!("{argv:?} should be refused"));
            assert!(
                fail.to_string()
                    .contains("not available from a bash tool call"),
                "{argv:?}: {fail}"
            );
        }
        let root = help(HelpTopic::Root, Access::AgentBash);
        assert!(!root.contains("trust"), "{root}");
        let human = help(HelpTopic::Root, Access::Human);
        assert!(human.contains("trust <cmd>"), "{human}");
    }

    #[test]
    fn run_takes_a_task_and_its_flags_in_any_order() {
        let command = parse_args(&["run", "--json", "-m", "local/llama", "-q", "do it"]).unwrap();
        assert_eq!(
            command,
            Command::Run(RunArgs {
                task: Task::Text("do it".to_owned()),
                json: true,
                no_stream: false,
                quiet: true,
                commands: None,
                model: Some("local/llama".to_owned()),
                effort: None,
                resume: None,
                approve: None,
            })
        );
    }

    #[test]
    fn a_dash_reads_the_task_from_stdin() {
        let command = parse_args(&["run", "-"]).unwrap();
        let Command::Run(args) = command else {
            panic!("expected run")
        };
        assert_eq!(args.task, Task::Stdin);
    }

    #[test]
    fn a_task_with_spaces_survives_as_one_argument() {
        let command = parse_args(&["run", "fix the tests"]).unwrap();
        let Command::Run(args) = command else {
            panic!("expected run")
        };
        assert_eq!(args.task, Task::Text("fix the tests".to_owned()));
    }

    #[test]
    fn a_second_task_is_a_usage_error() {
        let error = parse_args(&["run", "one", "two"]).unwrap_err();
        assert!(error.problem.contains("one task"), "{}", error.problem);
    }

    #[test]
    fn the_command_level_is_named_or_refused() {
        let command = parse_args(&["run", "--bash-verbosity", "output", "x"]).unwrap();
        let Command::Run(args) = command else {
            panic!("expected run")
        };
        assert_eq!(args.commands, Some(CommandLevel::Output));

        // A flag that was not given leaves the level unset, so `tui.bash_verbosity` is
        // what decides it rather than the flag's own default winning silently.
        let command = parse_args(&["run", "x"]).unwrap();
        let Command::Run(args) = command else {
            panic!("expected run")
        };
        assert_eq!(args.commands, None);

        let error = parse_args(&["run", "--bash-verbosity", "verbose", "x"]).unwrap_err();
        assert!(error.to_string().contains("not a level"), "{error}");
    }

    #[test]
    fn effort_and_thinking_name_the_same_reasoning_level() {
        let Command::Run(args) = parse_args(&["run", "--effort", "high", "x"]).unwrap() else {
            panic!("expected run")
        };
        assert_eq!(args.effort, Some(ReasoningEffort::parse("high").unwrap()));

        let Command::Run(args) = parse_args(&["run", "--thinking", "low", "x"]).unwrap() else {
            panic!("expected run")
        };
        assert_eq!(args.effort, Some(ReasoningEffort::parse("low").unwrap()));

        let Command::Run(args) =
            parse_args(&["run", "--effort", "high", "--thinking", "high", "x"]).unwrap()
        else {
            panic!("expected run")
        };
        assert_eq!(args.effort, Some(ReasoningEffort::parse("high").unwrap()));
    }

    #[test]
    fn effort_rejects_missing_empty_invalid_and_conflicting_values() {
        assert!(parse_args(&["run", "--effort"]).is_err());
        assert!(parse_args(&["run", "--effort", "", "x"]).is_err());
        let error = parse_args(&["run", "--effort", "too hard", "x"]).unwrap_err();
        assert!(error.to_string().contains("single token"), "{error}");
        let error = parse_args(&["run", "--effort", "low", "--thinking", "high", "x"]).unwrap_err();
        assert!(error.to_string().contains("conflicting"), "{error}");
    }

    #[test]
    fn json_takes_no_value_and_events_is_gone() {
        let command = parse_args(&["run", "--json", "x"]).unwrap();
        let Command::Run(args) = command else {
            panic!("expected run")
        };
        assert!(args.json);
        assert!(parse_args(&["run", "--events", "jsonl", "x"]).is_err());
    }

    #[test]
    fn an_unknown_command_points_at_the_help() {
        let error = parse_args(&["serve"]).unwrap_err();
        assert!(error.problem.contains("not a command"), "{}", error.problem);
        assert!(error.hint.contains("--help"));
    }

    #[test]
    fn an_unknown_flag_is_a_usage_error_with_the_two_line_hint() {
        let error = parse_args(&["run", "--bogus", "x"]).unwrap_err();
        assert!(error.problem.contains("--bogus"), "{}", error.problem);
        assert!(error.hint.contains("--help"));
    }

    #[test]
    fn version_is_a_root_flag_and_takes_no_command() {
        assert_eq!(parse_args(&["--version"]).unwrap(), Command::Version);
        assert_eq!(parse_args(&["-V"]).unwrap(), Command::Version);
        // It is the build's own answer, so a command after it is not a command
        // servo was asked to run.
        assert_eq!(parse_args(&["--version", "run"]).unwrap(), Command::Version);
        // A command's arguments are the command's: `run --version` is not servo's
        // version, and `run` has no such option.
        assert!(parse_args(&["run", "--version", "x"]).is_err());
    }

    #[test]
    fn the_index_names_the_version_flag() {
        let index = help(HelpTopic::Root, Access::Human);
        assert!(index.contains("-V, --version"), "{index}");
        assert!(!index.contains("servo version"), "{index}");
    }

    #[test]
    fn inspect_wants_a_subject() {
        let error = parse_args(&["session", "inspect"]).unwrap_err();
        assert!(
            error.problem.contains("needs a subject"),
            "{}",
            error.problem
        );
        assert_eq!(
            parse_args(&["session", "inspect", "--system-prompt", "--json"]).unwrap(),
            Command::Session(SessionArgs::Inspect(InspectArgs::SystemPrompt {
                json: true
            }))
        );
    }

    #[test]
    fn inspect_request_needs_a_session_and_a_number() {
        assert_eq!(
            parse_args(&["session", "inspect", "request", "01ABC", "7"]).unwrap(),
            Command::Session(SessionArgs::Inspect(InspectArgs::Request {
                session: "01ABC".to_owned(),
                seq: 7
            }))
        );
        let error = parse_args(&["session", "inspect", "request", "01ABC"]).unwrap_err();
        assert!(
            error.problem.contains("takes a session"),
            "{}",
            error.problem
        );
        let error = parse_args(&["session", "inspect", "request", "01ABC", "seven"]).unwrap_err();
        assert!(
            error.problem.contains("not an event number"),
            "{}",
            error.problem
        );
    }

    #[test]
    fn a_bare_session_lists_and_ls_says_the_same() {
        let listed = Command::Session(SessionArgs::Ls {
            all: false,
            json: false,
        });
        assert_eq!(parse_args(&["session"]).unwrap(), listed);
        assert_eq!(parse_args(&["session", "ls"]).unwrap(), listed);
        assert_eq!(
            parse_args(&["session", "--all", "--json"]).unwrap(),
            Command::Session(SessionArgs::Ls {
                all: true,
                json: true
            })
        );
        assert_eq!(
            parse_args(&["session", "ls", "--all", "--json"]).unwrap(),
            Command::Session(SessionArgs::Ls {
                all: true,
                json: true
            })
        );
    }

    #[test]
    fn a_bare_plugin_lists_and_ls_says_the_same() {
        let listed = Command::Plugin(PluginArgs::Ls { json: false });
        assert_eq!(parse_args(&["plugin"]).unwrap(), listed);
        assert_eq!(parse_args(&["plugin", "ls"]).unwrap(), listed);
        assert_eq!(
            parse_args(&["plugin", "--json"]).unwrap(),
            Command::Plugin(PluginArgs::Ls { json: true })
        );
        assert_eq!(
            parse_args(&["plugin", "ls", "--json"]).unwrap(),
            Command::Plugin(PluginArgs::Ls { json: true })
        );
    }

    #[test]
    fn a_plugin_sub_command_that_is_not_a_listing_is_refused() {
        let error = parse_args(&["plugin", "install"]).unwrap_err();
        assert_eq!(error.problem, "`plugin install` is not a sub-command");
        assert_eq!(
            error.hint,
            "the sub-commands are `ls`, `enable`, and `disable`"
        );
        assert!(parse_args(&["plugin", "ls", "--all"]).is_err());
    }

    #[test]
    fn every_plugin_help_text_is_reachable() {
        assert_eq!(
            parse_args(&["plugin", "--help"]).unwrap(),
            Command::Help(HelpTopic::Plugin)
        );
        assert_eq!(
            parse_args(&["plugin", "ls", "--help"]).unwrap(),
            Command::Help(HelpTopic::PluginLs)
        );
        assert_eq!(
            parse_args(&["help", "plugin", "ls"]).unwrap(),
            Command::Help(HelpTopic::PluginLs)
        );
        assert!(help(HelpTopic::Root, Access::Human).contains("plugin <cmd>"));
        assert!(help(HelpTopic::PluginLs, Access::Human).contains("--json"));
    }

    #[test]
    fn resume_takes_its_id_on_the_flag() {
        let resume = |argv: &[&str]| match parse_args(argv).unwrap() {
            Command::Run(args) => args.resume,
            other => panic!("expected run, got {other:?}"),
        };
        assert_eq!(resume(&["run", "--resume", "do it"]), Some(Resume::Latest));
        assert_eq!(
            resume(&["run", "--resume=01ABC", "do it"]),
            Some(Resume::Id("01ABC".to_owned()))
        );
        assert_eq!(resume(&["run", "-r", "do it"]), Some(Resume::Latest));
        assert_eq!(
            resume(&["run", "-r=01ABC", "do it"]),
            Some(Resume::Id("01ABC".to_owned()))
        );
    }

    #[test]
    fn resume_is_a_session_sub_command() {
        assert_eq!(
            parse_args(&["session", "resume"]).unwrap(),
            Command::Session(SessionArgs::Resume { id: None })
        );
        assert_eq!(
            parse_args(&["session", "resume", "01ABC"]).unwrap(),
            Command::Session(SessionArgs::Resume {
                id: Some("01ABC".to_owned())
            })
        );
    }

    #[test]
    fn a_command_is_not_a_run_mode() {
        let error = parse_args(&["run", "--cmd", "hello"]).unwrap_err();
        assert!(
            error.problem.contains("invalid option"),
            "{}",
            error.problem
        );
    }

    #[test]
    fn a_removed_command_is_not_a_command() {
        for gone in ["sessions", "plugins", "inspect", "cmd", "resume"] {
            let error = parse_args(&[gone]).unwrap_err();
            assert!(
                error.problem.contains("not a command"),
                "{gone}: {}",
                error.problem
            );
        }
    }

    #[test]
    fn help_is_reachable_bare_and_after_a_command() {
        assert_eq!(
            parse_args(&["--help"]).unwrap(),
            Command::Help(HelpTopic::Root)
        );
        assert_eq!(parse_args(&["-h"]).unwrap(), Command::Help(HelpTopic::Root));
        assert_eq!(
            parse_args(&["help"]).unwrap(),
            Command::Help(HelpTopic::Root)
        );
        assert_eq!(
            parse_args(&["run", "--help"]).unwrap(),
            Command::Help(HelpTopic::Run)
        );
        assert_eq!(
            parse_args(&["session", "--help"]).unwrap(),
            Command::Help(HelpTopic::Session)
        );
        assert_eq!(
            parse_args(&["session", "ls", "--help"]).unwrap(),
            Command::Help(HelpTopic::SessionLs)
        );
        assert_eq!(
            parse_args(&["session", "resume", "--help"]).unwrap(),
            Command::Help(HelpTopic::SessionResume)
        );
        assert_eq!(
            parse_args(&["session", "inspect", "--system-prompt", "-h"]).unwrap(),
            Command::Help(HelpTopic::SessionInspect)
        );
        assert_eq!(
            parse_args(&["session", "inspect", "request", "--help"]).unwrap(),
            Command::Help(HelpTopic::SessionInspectRequest)
        );
        assert_eq!(
            parse_args(&["session", "inspect", "response", "--help"]).unwrap(),
            Command::Help(HelpTopic::SessionInspectResponse)
        );
    }

    #[test]
    fn help_names_the_command_to_describe() {
        assert_eq!(
            parse_args(&["help", "run"]).unwrap(),
            Command::Help(HelpTopic::Run)
        );
        assert_eq!(
            parse_args(&["help", "session"]).unwrap(),
            Command::Help(HelpTopic::Session)
        );
        assert_eq!(
            parse_args(&["help", "session", "inspect", "request"]).unwrap(),
            Command::Help(HelpTopic::SessionInspectRequest)
        );
        let error = parse_args(&["help", "serve"]).unwrap_err();
        assert!(error.problem.contains("not a command"), "{}", error.problem);
        assert!(error.hint.contains("--help"));
        let error = parse_args(&["help", "run", "task"]).unwrap_err();
        assert!(error.problem.contains("not a subject"), "{}", error.problem);
    }

    #[test]
    fn the_index_carries_no_command_options() {
        let index = help(HelpTopic::Root, Access::Human);
        assert!(index.contains("Commands:"));
        for flag in ["--json", "--no-stream", "--quiet", "--model", "--resume"] {
            assert!(!index.contains(flag), "root help mentions {flag}");
        }
        assert!(!index.contains("a small coding agent with one tool"));
    }

    #[test]
    fn a_command_help_lists_its_own_options_and_nothing_else() {
        let run = help(HelpTopic::Run, Access::Human);
        assert!(run.starts_with("Usage: servo run"));
        for flag in ["--json", "--no-stream", "--quiet", "--model", "--resume"] {
            assert!(run.contains(flag), "run help is missing {flag}");
        }
        assert!(!run.contains("--all"), "run help borrowed a sessions flag");
        assert!(!run.contains("--cmd"), "run help still offers --cmd");

        let session = help(HelpTopic::Session, Access::Human);
        assert!(session.starts_with("Usage: servo session"));
        for sub in ["ls", "resume", "inspect"] {
            assert!(session.contains(sub), "session help is missing {sub}");
        }
        assert!(
            !session.contains("--all"),
            "the session index borrowed a ls flag"
        );

        let ls = help(HelpTopic::SessionLs, Access::Human);
        assert!(ls.starts_with("Usage: servo session ls"));
        assert!(ls.contains("--all"));
        assert!(!ls.contains("--no-stream"));

        for topic in [
            HelpTopic::Root,
            HelpTopic::Run,
            HelpTopic::Session,
            HelpTopic::SessionLs,
            HelpTopic::SessionResume,
            HelpTopic::SessionInspect,
            HelpTopic::SessionInspectRequest,
        ] {
            let text = help(topic, Access::Human);
            assert!(text.starts_with("Usage: servo"), "{topic:?} has no usage");
            assert!(text.ends_with('\n'), "{topic:?} does not end in a newline");
        }
    }

    /// A failure is two lines for a person and one for a caller that has to hand
    /// it on, so [`Fail::message`] carries both.
    #[test]
    fn a_failure_can_be_passed_on_with_its_hint_attached() {
        let error = Fail::new("`serve` is not a command", "run `servo --help`");
        assert_eq!(
            error.message(),
            "`serve` is not a command (run `servo --help`)"
        );
        assert_eq!(error.to_string(), "`serve` is not a command");
    }

    #[test]
    fn a_flag_that_wants_a_value_says_so() {
        for argv in [
            &["run", "--model"][..],
            &["run", "--bash-verbosity"][..],
            &["run", "-m"][..],
        ] {
            let error = parse_args(argv).unwrap_err();
            assert_eq!(error.hint, "give it a value", "{argv:?}");
        }
    }

    /// Every argument eventually becomes a `String`, and a value that is not
    /// text has to be refused where it was read rather than at the last moment.
    #[cfg(unix)]
    #[test]
    fn a_value_that_is_not_text_is_refused_where_it_was_read() {
        use std::os::unix::ffi::OsStringExt as _;

        let bad = || std::ffi::OsString::from_vec(b"not-\xff-utf8".to_vec());
        let parse_os = |argv: Vec<std::ffi::OsString>| parse(argv);

        let error = parse_os(vec![bad()]).unwrap_err();
        assert_eq!(error.problem, "a command has to be text");

        let error = parse_os(vec!["run".into(), "-m".into(), bad()]).unwrap_err();
        assert_eq!(error.problem, "`--model` takes text");

        let error = parse_os(vec!["run".into(), "--bash-verbosity".into(), bad()]).unwrap_err();
        assert_eq!(error.problem, "`--bash-verbosity` takes a level");

        let mut resume = std::ffi::OsString::from("--resume=");
        resume.push(bad());
        let error = parse_os(vec!["run".into(), resume]).unwrap_err();
        assert_eq!(error.problem, "the session id has to be text");

        let error = parse_os(vec!["run".into(), bad()]).unwrap_err();
        assert_eq!(error.problem, "the task has to be text");

        let error = parse_os(vec!["session".into(), bad()]).unwrap_err();
        assert_eq!(error.problem, "a sub-command has to be text");

        let error = parse_os(vec!["session".into(), "resume".into(), bad()]).unwrap_err();
        assert_eq!(error.problem, "a session id has to be text");

        let error = parse_os(vec!["plugin".into(), bad()]).unwrap_err();
        assert_eq!(error.problem, "a sub-command has to be text");

        let error = parse_os(vec!["session".into(), "inspect".into(), bad()]).unwrap_err();
        assert_eq!(error.problem, "an inspect subject has to be text");

        let error = parse_os(vec![
            "session".into(),
            "inspect".into(),
            "request".into(),
            bad(),
        ])
        .unwrap_err();
        assert_eq!(error.problem, "arguments have to be text");

        let error = parse_os(vec!["help".into(), bad()]).unwrap_err();
        assert_eq!(error.problem, "arguments have to be text");
    }

    #[test]
    fn an_option_at_the_root_is_refused_before_a_command() {
        let error = parse_args(&["--json"]).unwrap_err();
        assert!(error.problem.contains("--json"), "{}", error.problem);
        assert!(error.hint.contains("--help"));
    }

    #[test]
    fn an_option_at_the_wrong_level_points_at_the_sub_command_help() {
        let error = parse_args(&["session", "-q"]).unwrap_err();
        assert!(error.hint.contains("sub-command"), "{}", error.hint);

        let error = parse_args(&["plugin", "-q"]).unwrap_err();
        assert!(error.hint.contains("sub-command"), "{}", error.hint);
    }

    #[test]
    fn a_session_sub_command_that_is_not_one_is_refused() {
        let error = parse_args(&["session", "rm"]).unwrap_err();
        assert_eq!(error.problem, "`session rm` is not a sub-command");
        assert_eq!(
            error.hint,
            "the sub-commands are `ls`, `resume`, and `inspect`"
        );
    }

    #[test]
    fn resume_takes_one_session_id() {
        assert_eq!(
            parse_args(&["session", "resume", "01ABC"]).unwrap(),
            Command::Session(SessionArgs::Resume {
                id: Some("01ABC".to_owned())
            })
        );
        assert_eq!(
            parse_args(&["session", "resume"]).unwrap(),
            Command::Session(SessionArgs::Resume { id: None })
        );
        let error = parse_args(&["session", "resume", "01ABC", "01DEF"]).unwrap_err();
        assert_eq!(error.problem, "`session resume` takes one session id");
    }

    #[test]
    fn inspect_refuses_a_subject_it_does_not_know() {
        let error = parse_args(&["session", "inspect", "transcript"]).unwrap_err();
        assert_eq!(
            error.problem,
            "`session inspect transcript` is not a subject"
        );
        assert!(error.hint.contains("--system-prompt"));

        let error = parse_args(&["session", "inspect", "--bogus"]).unwrap_err();
        assert!(error.problem.contains("--bogus"), "{}", error.problem);
    }

    #[test]
    fn inspect_request_refuses_arguments_that_are_not_just_two() {
        let error =
            parse_args(&["session", "inspect", "request", "01ABC", "7", "extra"]).unwrap_err();
        assert!(
            error.problem.contains("takes a session"),
            "{}",
            error.problem
        );

        let error = parse_args(&["session", "inspect", "request", "01ABC", "-q"]).unwrap_err();
        assert!(error.problem.contains("-q"), "{}", error.problem);
    }

    #[test]
    fn inspect_response_takes_a_session_seq_and_json_flag() {
        assert_eq!(
            parse_args(&["session", "inspect", "response", "01ABC", "12"]).unwrap(),
            Command::Session(SessionArgs::Inspect(InspectArgs::Response {
                session: "01ABC".to_owned(),
                seq: 12,
                json: false,
            }))
        );
        assert_eq!(
            parse_args(&["session", "inspect", "response", "01ABC", "12", "--json"]).unwrap(),
            Command::Session(SessionArgs::Inspect(InspectArgs::Response {
                session: "01ABC".to_owned(),
                seq: 12,
                json: true,
            }))
        );
    }

    #[test]
    fn inspect_response_refuses_a_non_numeric_seq_and_wrong_arity() {
        let error = parse_args(&["session", "inspect", "response", "01ABC", "later"]).unwrap_err();
        assert!(
            error.problem.contains("not an event number"),
            "{}",
            error.problem
        );

        let error = parse_args(&["session", "inspect", "response", "01ABC"]).unwrap_err();
        assert!(
            error.problem.contains("takes a session"),
            "{}",
            error.problem
        );

        let error =
            parse_args(&["session", "inspect", "response", "01ABC", "12", "-q"]).unwrap_err();
        assert!(error.problem.contains("-q"), "{}", error.problem);
    }

    #[test]
    fn the_session_help_of_each_sub_command_is_reachable() {
        assert_eq!(
            parse_args(&["session", "--help"]).unwrap(),
            Command::Help(HelpTopic::Session)
        );
        assert_eq!(
            parse_args(&["session", "ls", "--help"]).unwrap(),
            Command::Help(HelpTopic::SessionLs)
        );
        assert_eq!(
            parse_args(&["session", "resume", "-h"]).unwrap(),
            Command::Help(HelpTopic::SessionResume)
        );
        assert_eq!(
            parse_args(&["session", "inspect", "--help"]).unwrap(),
            Command::Help(HelpTopic::SessionInspect)
        );
        assert_eq!(
            parse_args(&["session", "inspect", "--system-prompt", "--help"]).unwrap(),
            Command::Help(HelpTopic::SessionInspect)
        );
        assert_eq!(
            parse_args(&["session", "inspect", "request", "--help"]).unwrap(),
            Command::Help(HelpTopic::SessionInspectRequest)
        );
        assert_eq!(
            parse_args(&["session", "inspect", "response", "--help"]).unwrap(),
            Command::Help(HelpTopic::SessionInspectResponse)
        );
        assert_eq!(
            parse_args(&["plugin", "ls", "--help"]).unwrap(),
            Command::Help(HelpTopic::PluginLs)
        );
    }

    #[test]
    fn help_refuses_a_subject_of_a_command_that_has_none() {
        let error = parse_args(&["help", "run", "ls"]).unwrap_err();
        assert_eq!(
            error.problem,
            "`ls` is not a subject of the command before it"
        );

        let error = parse_args(&["help", "--json"]).unwrap_err();
        assert!(error.problem.contains("--json"), "{}", error.problem);
    }

    #[test]
    fn sandbox_status_takes_json_and_nothing_else() {
        assert_eq!(
            parse_args(&["sandbox", "status"]).unwrap(),
            Command::Sandbox(SandboxArgs::Status { json: false })
        );
        assert_eq!(
            parse_args(&["sandbox", "status", "--json"]).unwrap(),
            Command::Sandbox(SandboxArgs::Status { json: true })
        );
        assert_eq!(
            parse_args(&["sandbox"]).unwrap(),
            Command::Sandbox(SandboxArgs::Status { json: false })
        );
        assert_eq!(
            parse_args(&["sandbox", "--json"]).unwrap(),
            Command::Sandbox(SandboxArgs::Status { json: true })
        );
        let error = parse_args(&["sandbox", "inspect"]).unwrap_err();
        assert_eq!(error.problem, "`sandbox inspect` is not a command");
        assert_eq!(error.hint, "the command is `status`");
        let error = parse_args(&["sandbox", "status", "--all"]).unwrap_err();
        assert!(error.problem.contains("--all"), "{}", error.problem);
    }

    #[test]
    fn every_sandbox_help_text_is_reachable() {
        assert_eq!(
            parse_args(&["sandbox", "--help"]).unwrap(),
            Command::Help(HelpTopic::Sandbox)
        );
        assert_eq!(
            parse_args(&["sandbox", "status", "--help"]).unwrap(),
            Command::Help(HelpTopic::SandboxStatus)
        );
        assert_eq!(
            parse_args(&["help", "sandbox", "status"]).unwrap(),
            Command::Help(HelpTopic::SandboxStatus)
        );
        assert!(help(HelpTopic::Root, Access::Human).contains("sandbox <cmd>"));
        assert!(help(HelpTopic::SandboxStatus, Access::Human).contains("--json"));
    }

    fn add_request(name: &str, flags: &[(&str, &str)], program: &[&str]) -> AddRequest {
        let mut request = AddRequest::new(name);
        for (flag, value) in flags {
            request
                .flag(flag, value)
                .expect("a flag the request accepts");
        }
        request.program(program.iter().map(|word| (*word).to_owned()).collect());
        request
    }

    #[test]
    fn every_mcp_listing_form_parses_and_its_aliases_resolve() {
        let listing = |json| Command::Mcp(McpArgs::Ls { json });
        assert_eq!(parse_args(&["mcp"]).unwrap(), listing(false));
        assert_eq!(parse_args(&["mcp", "ls"]).unwrap(), listing(false));
        assert_eq!(parse_args(&["mcp", "list"]).unwrap(), listing(false));
        assert_eq!(parse_args(&["mcp", "--json"]).unwrap(), listing(true));
        assert_eq!(parse_args(&["mcp", "ls", "--json"]).unwrap(), listing(true));
        assert_eq!(
            parse_args(&["mcp", "tools", "github"]).unwrap(),
            Command::Mcp(McpArgs::Tools {
                name: "github".to_owned(),
                json: false
            })
        );
        assert_eq!(
            parse_args(&["mcp", "tools", "github", "--json"]).unwrap(),
            Command::Mcp(McpArgs::Tools {
                name: "github".to_owned(),
                json: true
            })
        );
        assert_eq!(
            parse_args(&["mcp", "login", "linear"]).unwrap(),
            Command::Mcp(McpArgs::Login {
                name: "linear".to_owned()
            })
        );
    }

    #[test]
    fn mcp_rm_defaults_to_the_user_scope_and_takes_every_alias() {
        for sub in ["rm", "remove", "delete"] {
            assert_eq!(
                parse_args(&["mcp", sub, "github"]).unwrap(),
                Command::Mcp(McpArgs::Rm {
                    name: "github".to_owned(),
                    scope: ConfigScope::User
                }),
                "mcp {sub}"
            );
        }
        assert_eq!(
            parse_args(&["mcp", "rm", "github", "--scope", "project"]).unwrap(),
            Command::Mcp(McpArgs::Rm {
                name: "github".to_owned(),
                scope: ConfigScope::Project
            })
        );
        assert_eq!(
            parse_args(&["mcp", "rm", "--scope=project", "github"]).unwrap(),
            Command::Mcp(McpArgs::Rm {
                name: "github".to_owned(),
                scope: ConfigScope::Project
            })
        );
    }

    #[test]
    fn mcp_add_collects_the_flags_the_name_and_the_program_after_the_dashes() {
        let command = parse_args(&[
            "mcp",
            "add",
            "github",
            "--scope",
            "project",
            "--env",
            "MODE=ro",
            "--env-secret=TOKEN=github-pat",
            "--",
            "gh-mcp",
            "stdio",
        ])
        .unwrap();
        assert_eq!(
            command,
            Command::Mcp(McpArgs::Add(Box::new(add_request(
                "github",
                &[
                    ("scope", "project"),
                    ("env", "MODE=ro"),
                    ("env-secret", "TOKEN=github-pat")
                ],
                &["gh-mcp", "stdio"]
            ))))
        );
    }

    #[test]
    fn mcp_add_reads_a_remote_server_with_its_flags_in_any_order() {
        let command = parse_args(&[
            "mcp",
            "add",
            "--url",
            "https://mcp.example.com/mcp",
            "linear",
            "--header-secret",
            "X-Api-Key=linear-key",
            "--oauth-scope",
            "read",
            "--oauth-scope",
            "write",
        ])
        .unwrap();
        assert_eq!(
            command,
            Command::Mcp(McpArgs::Add(Box::new(add_request(
                "linear",
                &[
                    ("url", "https://mcp.example.com/mcp"),
                    ("header-secret", "X-Api-Key=linear-key"),
                    ("oauth-scope", "read"),
                    ("oauth-scope", "write"),
                ],
                &[]
            ))))
        );
    }

    /// Everything after `--` belongs to the program, flags and `--help` included.
    #[test]
    fn mcp_add_leaves_what_follows_the_dashes_to_the_program() {
        let command = parse_args(&[
            "mcp", "add", "x", "--", "prog", "--scope", "project", "--help", "-h", "--",
        ])
        .unwrap();
        assert_eq!(
            command,
            Command::Mcp(McpArgs::Add(Box::new(add_request(
                "x",
                &[],
                &["prog", "--scope", "project", "--help", "-h", "--"]
            ))))
        );
    }

    #[test]
    fn mcp_add_without_a_program_still_parses_so_the_request_can_say_what_is_missing() {
        let command = parse_args(&["mcp", "add", "github"]).unwrap();
        assert_eq!(
            command,
            Command::Mcp(McpArgs::Add(Box::new(add_request("github", &[], &[]))))
        );
    }

    #[test]
    fn the_mcp_forms_refuse_what_they_cannot_read() {
        for (argv, problem) in [
            (&["mcp", "bogus"][..], "`mcp bogus` is not a sub-command"),
            (&["mcp", "ls", "extra"][..], "extra"),
            (&["mcp", "ls", "--bogus"][..], "--bogus"),
            (&["mcp", "tools"][..], "`mcp tools` needs a server name"),
            (&["mcp", "tools", "a", "b"][..], "one server name"),
            (&["mcp", "rm"][..], "`mcp rm` needs a server name"),
            (&["mcp", "rm", "a", "b"][..], "one server name"),
            (
                &["mcp", "rm", "a", "--scope", "global"][..],
                "`global` is not a scope",
            ),
            (&["mcp", "rm", "a", "--scope"][..], "--scope"),
            (
                &["mcp", "rm", "a", "--scope", "user", "--scope", "user"][..],
                "--scope",
            ),
            (&["mcp", "login"][..], "`mcp login` needs a server name"),
            (&["mcp", "login", "a", "b"][..], "one server name"),
            (&["mcp", "add"][..], "`mcp add` needs a server name"),
            (
                &["mcp", "add", "--", "prog"][..],
                "`mcp add` needs a server name",
            ),
            (
                &["mcp", "add", "a", "b", "--", "prog"][..],
                "one server name",
            ),
            (
                &["mcp", "add", "a", "--token", "x", "--", "p"][..],
                "`--token` is not a flag",
            ),
            (
                &["mcp", "add", "a", "--env", "NOEQUALS", "--", "p"][..],
                "KEY=VALUE",
            ),
            (
                &["mcp", "add", "a", "--scope", "global", "--", "p"][..],
                "`global` is not a scope",
            ),
            (&["mcp", "add", "a", "--env"][..], "--env"),
            (&["mcp", "add", "a", "-e", "--", "p"][..], "-e"),
        ] {
            let error = parse_args(argv).expect_err(&format!("{argv:?} is refused"));
            assert!(
                error.problem.contains(problem),
                "{argv:?}: {} / {}",
                error.problem,
                error.hint
            );
            assert!(!error.hint.is_empty(), "{argv:?} has no hint");
        }
    }

    #[test]
    fn every_mcp_help_topic_is_reachable() {
        for (argv, topic) in [
            (&["mcp", "--help"][..], HelpTopic::Mcp),
            (&["mcp", "-h"][..], HelpTopic::Mcp),
            (&["mcp", "ls", "--help"][..], HelpTopic::McpLs),
            (&["mcp", "list", "-h"][..], HelpTopic::McpLs),
            (&["mcp", "tools", "--help"][..], HelpTopic::McpTools),
            (&["mcp", "add", "--help"][..], HelpTopic::McpAdd),
            (&["mcp", "add", "x", "-h"][..], HelpTopic::McpAdd),
            (&["mcp", "rm", "--help"][..], HelpTopic::McpRm),
            (&["mcp", "remove", "-h"][..], HelpTopic::McpRm),
            (&["mcp", "login", "--help"][..], HelpTopic::McpLogin),
            (&["help", "mcp"][..], HelpTopic::Mcp),
            (&["help", "mcp", "ls"][..], HelpTopic::McpLs),
            (&["help", "mcp", "list"][..], HelpTopic::McpLs),
            (&["help", "mcp", "tools"][..], HelpTopic::McpTools),
            (&["help", "mcp", "add"][..], HelpTopic::McpAdd),
            (&["help", "mcp", "rm"][..], HelpTopic::McpRm),
            (&["help", "mcp", "delete"][..], HelpTopic::McpRm),
            (&["help", "mcp", "login"][..], HelpTopic::McpLogin),
        ] {
            assert_eq!(parse_args(argv).unwrap(), Command::Help(topic), "{argv:?}");
        }
        let error = parse_args(&["help", "mcp", "frobnicate"]).unwrap_err();
        assert!(error.problem.contains("not a subject"), "{}", error.problem);
    }

    #[test]
    fn the_index_lists_mcp_and_each_mcp_page_says_what_it_takes() {
        let index = help(HelpTopic::Root, Access::Human);
        assert!(index.contains("mcp <cmd>"), "{index}");

        for (topic, usage) in [
            (HelpTopic::Mcp, "Usage: servo mcp <cmd>"),
            (HelpTopic::McpLs, "Usage: servo mcp ls [options]"),
            (
                HelpTopic::McpTools,
                "Usage: servo mcp tools <name> [options]",
            ),
            (HelpTopic::McpAdd, "Usage: servo mcp add <name>"),
            (HelpTopic::McpRm, "Usage: servo mcp rm <name> [options]"),
            (HelpTopic::McpLogin, "Usage: servo mcp login <name>"),
        ] {
            let text = help(topic, Access::Human);
            assert!(text.starts_with(usage), "{topic:?}: {text}");
            assert!(text.ends_with('\n'), "{topic:?} does not end in a newline");
        }
        let add = help(HelpTopic::McpAdd, Access::Human);
        for flag in [
            "--scope",
            "--description",
            "--env ",
            "--env-secret",
            "--type",
            "--url",
            "--header ",
            "--header-secret",
            "--oauth-client-id",
            "--oauth-client-secret",
            "--oauth-scope",
            "--oauth-callback-port",
        ] {
            assert!(add.contains(flag), "`mcp add` help is missing {flag}");
        }
        assert!(help(HelpTopic::McpLs, Access::Human).contains("--json"));
        assert!(help(HelpTopic::McpTools, Access::Human).contains("--json"));
        assert!(
            help(HelpTopic::Mcp, Access::Human).contains("list"),
            "an alias is shown"
        );
        assert!(
            help(HelpTopic::Mcp, Access::Human).contains("delete"),
            "an alias is shown"
        );
    }

    #[test]
    fn an_agent_bash_call_can_list_servers_and_their_tools() {
        for argv in [
            &["mcp"][..],
            &["mcp", "ls"][..],
            &["mcp", "list", "--json"][..],
            &["mcp", "tools", "github"][..],
            &["mcp", "tools", "github", "--json"][..],
            &["mcp", "--help"][..],
            &["mcp", "ls", "--help"][..],
            &["mcp", "tools", "--help"][..],
            &["help", "mcp"][..],
            &["help", "mcp", "tools"][..],
        ] {
            let command = parse_args(argv).expect("a parsed command");
            assert!(
                Access::AgentBash.denied(&command).is_none(),
                "{argv:?} is still available"
            );
        }
    }

    #[test]
    fn an_agent_bash_call_cannot_add_remove_or_log_in_to_a_server_or_read_about_doing_so() {
        for argv in [
            &["mcp", "add", "x", "--", "y"][..],
            &["mcp", "add", "x", "--url", "https://example.com/mcp"][..],
            &["mcp", "rm", "x"][..],
            &["mcp", "remove", "x", "--scope", "project"][..],
            &["mcp", "login", "x"][..],
            &["mcp", "add", "--help"][..],
            &["mcp", "rm", "--help"][..],
            &["mcp", "login", "--help"][..],
            &["help", "mcp", "add"][..],
            &["help", "mcp", "rm"][..],
            &["help", "mcp", "login"][..],
        ] {
            let command = parse_args(argv).expect("a parsed command");
            let fail = Access::AgentBash
                .denied(&command)
                .unwrap_or_else(|| panic!("{argv:?} should be refused"));
            assert!(
                fail.to_string()
                    .contains("not available from a bash tool call"),
                "{argv:?}: {fail}"
            );
            assert!(
                !fail.hint.is_empty() && fail.hint.contains("ask a person"),
                "{argv:?}: {}",
                fail.hint
            );
            assert!(
                Access::Human.denied(&command).is_none(),
                "a person may run {argv:?}"
            );
        }
    }

    #[test]
    fn an_agent_bash_call_does_not_see_how_to_add_remove_or_log_in_in_help() {
        let root = help(HelpTopic::Root, Access::AgentBash);
        assert!(root.contains("mcp <cmd>"), "{root}");
        assert!(!root.contains("add, or remove MCP"), "{root}");
        assert!(root.contains("List MCP servers and their tools"), "{root}");

        let mcp = help(HelpTopic::Mcp, Access::AgentBash);
        assert!(mcp.contains("ls [options]"), "{mcp}");
        assert!(mcp.contains("tools <name>"), "{mcp}");
        for hidden in ["add <name>", "rm <name>", "login <name>"] {
            assert!(!mcp.contains(hidden), "{hidden} shown: {mcp}");
        }
        assert!(mcp.ends_with('\n'), "{mcp:?}");

        let human = help(HelpTopic::Mcp, Access::Human);
        for shown in ["add <name>", "rm <name>", "login <name>"] {
            assert!(human.contains(shown), "{shown} missing: {human}");
        }
        assert!(
            help(HelpTopic::Root, Access::Human).contains("add, or remove MCP"),
            "a person still reads the whole index"
        );
    }

    #[test]
    fn the_mcp_help_pages_read_as_written() {
        let mut pages = String::new();
        for (name, topic, access) in [
            (
                "root, as an agent sees it",
                HelpTopic::Root,
                Access::AgentBash,
            ),
            ("mcp", HelpTopic::Mcp, Access::Human),
            (
                "mcp, as an agent sees it",
                HelpTopic::Mcp,
                Access::AgentBash,
            ),
            ("mcp ls", HelpTopic::McpLs, Access::Human),
            ("mcp tools", HelpTopic::McpTools, Access::Human),
            ("mcp add", HelpTopic::McpAdd, Access::Human),
            ("mcp rm", HelpTopic::McpRm, Access::Human),
            ("mcp login", HelpTopic::McpLogin, Access::Human),
        ] {
            pages.push_str(&format!("=== {name} ===\n{}\n", help(topic, access)));
        }
        insta::assert_snapshot!(pages);
    }
}
