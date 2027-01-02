//! The command line, parsed by hand.
//!
//! `lexopt` only tells us which token came next; the grammar below is the
//! product surface, so it is written out rather than generated. Every failure
//! here is a usage error: two lines, `error:` in red over a dim `hint:`, exit 2.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use lexopt::prelude::*;
use servo_agent_core::{BASH_ENV, ConfigError, ConfigOverride, check_outside_name, chosen_title};
use servo_agent_plugin_agents::MARKER as PROGRAM_AGENT_ENV;
use servo_agent_plugin_budgeting::usage::Day;
use servo_agent_plugin_mcp::{AddRequest, McpError, parse_scope};
use servo_agent_plugin_sdk::ApprovalPolicy;
use servo_agent_plugin_sdk::ConfigScope;
use servo_agent_plugin_sdk::Error;
use servo_agent_plugin_sdk::PermissionMode;
use servo_agent_plugin_sdk::WorktreeChoice;
use servo_agent_plugin_sdk::nearest;
use servo_agent_plugin_sdk::protocol::OnAsk;
use servo_agent_plugin_sdk::{
    CommandGlob, CommandLevel, ForkFiles, ForkOpts, IMPORT_TOOLS, ImportFrom, ReasoningEffort,
    SpendLimits,
};
use servo_agent_plugin_workflows::Ask;

use crate::answer::SchemaSource;
use crate::completions::Shell;
use crate::style;
use crate::update::version::Version;
use crate::verbs;

/// Reads what follows a verb and says what was asked for. Each verb names its
/// own in [`verbs::VERBS`].
pub(crate) type Parse = fn(&mut Line<'_>) -> Result<Command, Fail>;

/// What a verb's parser reads: the rest of the command line.
pub(crate) struct Line<'a> {
    pub(crate) parser: &'a mut lexopt::Parser,
    /// The verb being read. A command with sub-commands moves this to the one
    /// it ran.
    pub(crate) verb: &'static verbs::Verb,
    /// A listing flag given where the sub-command goes, as in
    /// `servo plugin --json`.
    pub(crate) lead: Option<&'static str>,
    /// `--cwd`, given before the command or, for `run`, after it.
    pub(crate) cwd: Option<PathBuf>,
}

impl Line<'_> {
    /// Hand the rest of the line to `verb`.
    fn run(&mut self, verb: &'static verbs::Verb) -> Result<Command, Fail> {
        self.verb = verb;
        (verb.parse)(self)
    }
}

/// What the user asked for, fully resolved.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Command {
    /// Bare `servo`: the terminal frontend.
    Tui(Box<TerminalArgs>),
    Run(Box<RunArgs>),
    Session(SessionArgs),
    Secret(SecretArgs),
    Trust(TrustArgs),
    Automation(AutomationArgs),
    Worktree(WorktreeArgs),
    Permissions(PermissionsArgs),
    Provider(ProviderArgs),
    Plugin(PluginArgs),
    Sandbox(SandboxArgs),
    Doctor(DoctorArgs),
    Mcp(McpArgs),
    Skill(SkillArgs),
    Workflow(WorkflowArgs),
    Memory(MemoryArgs),
    GitHub(GitHubArgs),
    Usage(UsageArgs),
    Storage(StorageArgs),
    Docs(DocsArgs),
    Config(ConfigArgs),
    VoiceRm,
    Completions(CompletionsArgs),
    /// `servo rpc [--plugin <folder>]...`.
    Rpc {
        plugins: Vec<PathBuf>,
    },
    /// With `setup`, set up a provider for the editor and end.
    Acp {
        setup: bool,
    },
    /// The Mac app, on this folder.
    App,
    /// The web interface, at `port` when one was named.
    Web(WebArgs),
    Update(UpdateArgs),
    Import(ImportArgs),
    Uninstall(UninstallArgs),
    /// `-h`, `--help`, or `help [command]`: which text to print.
    Help(HelpTopic),
    /// `-V`, `--version`: where this build came from.
    Version,
}

/// One whole command line: the options before the command, and the command.
#[derive(Debug, PartialEq)]
pub(crate) struct Invocation {
    /// `-c key=value`, in the order given: values for this run only.
    pub(crate) overrides: Vec<ConfigOverride>,
    /// `--cwd`: the folder to run in, as if servo had been started there.
    pub(crate) cwd: Option<PathBuf>,
    pub(crate) command: Command,
    /// The verb that read the command; [`verbs::BARE`] when no word named one.
    pub(crate) verb: &'static verbs::Verb,
}

impl Invocation {
    /// What the command loads before it answers: nothing for a page or the
    /// version, whichever verb was asked about.
    pub(crate) fn needs(&self) -> verbs::Needs {
        match self.command {
            Command::Help(_) | Command::Version => verbs::NOTHING,
            Command::Config(
                ConfigArgs::Get { resolved: true, .. } | ConfigArgs::List { resolved: true, .. },
            ) => verbs::RESOLVED_CONFIG,
            _ => self.verb.needs,
        }
    }

    /// Whether the command opens a session named by its id or title, which has a
    /// folder of its own.
    fn names_a_session(&self) -> bool {
        match &self.command {
            Command::Tui(args) | Command::Session(SessionArgs::Resume(args)) => {
                matches!(args.resume, Some(Reopen::Named(_)))
            }
            Command::Run(args) => matches!(args.resume, Some(Resume::Id(_))),
            _ => false,
        }
    }

    /// Settle what `servo session` with nothing after it is: the list of sessions in the
    /// terminal when there is one to `browse` it in, and the printed list otherwise.
    pub(crate) fn browses(&mut self, browse: bool) {
        if self.command != Command::Session(SessionArgs::Browse) {
            return;
        }
        if browse {
            self.command = Command::Tui(Box::new(TerminalArgs::at_the_sessions()));
            self.verb = &verbs::BARE;
        } else {
            self.command = Command::Session(SessionArgs::Ls {
                all: false,
                running: false,
                archived: false,
                unreadable: false,
                json: false,
                limit: None,
            });
            self.verb = verbs::resolve(HelpTopic::Session, "ls").unwrap_or(self.verb);
        }
    }

    /// Move this process into `--cwd`, so that everything after reads the folder as
    /// the one servo was started in. A page and the version read none.
    ///
    /// Every other path keeps the caller's folder: the person, or their shell's
    /// completion, wrote the files a run is given from there, and a relative
    /// `SERVO_HOME` read from the new folder would take config and trust out of the
    /// project it holds.
    pub(crate) fn enter(&mut self) -> Result<(), Fail> {
        let Some(cwd) = self.cwd.take() else {
            return Ok(());
        };
        if matches!(self.command, Command::Help(_) | Command::Version) {
            return Ok(());
        }
        crate::servo_paths::fix()?;
        paths_from_here(&mut self.command)?;
        std::env::set_current_dir(&cwd).map_err(|error| {
            let why = match error.kind() {
                std::io::ErrorKind::NotFound => "does not exist".to_owned(),
                std::io::ErrorKind::NotADirectory => "is not a folder".to_owned(),
                _ => format!("cannot be entered: {error}"),
            };
            Fail::new(
                format!("--cwd {} {why}", cwd.display()),
                "pass the path of a folder you can open",
            )
        })
    }
}

/// Make each path among the arguments of `command` absolute, from the folder that this
/// process is in.
fn paths_from_here(command: &mut Command) -> Result<(), Fail> {
    let absolute = |path: &mut PathBuf| {
        *path = std::path::absolute(&path).map_err(|error| {
            Fail::new(
                format!("{} could not be resolved: {error}", path.display()),
                "run servo from a directory that exists",
            )
        })?;
        Ok::<_, Fail>(())
    };
    match command {
        Command::Run(args) => {
            for path in args.files() {
                absolute(path)?;
            }
            for path in &mut args.plugins {
                absolute(path)?;
            }
        }
        Command::Tui(args) => {
            for path in args.attach.iter_mut().chain(&mut args.plugins) {
                absolute(path)?;
            }
        }
        Command::Rpc { plugins } | Command::Web(WebArgs::Serve { plugins, .. }) => {
            for path in plugins {
                absolute(path)?;
            }
        }
        Command::Session(SessionArgs::Send(args)) => {
            for path in &mut args.attach {
                absolute(path)?;
            }
        }
        Command::Session(SessionArgs::Move { dir, .. }) => absolute(dir)?,
        Command::Session(SessionArgs::Export(ExportArgs { out: Some(out), .. })) => {
            absolute(out)?;
        }
        // What is written as a folder, and not as a repository or a name.
        Command::Plugin(PluginArgs::Add(add)) if is_written_as_path(&add.source) => {
            absolute_text(&mut add.source, &absolute)?;
        }
        Command::Workflow(WorkflowArgs {
            ask: Ask::Check(name),
            ..
        }) if name.contains('/') || name == "." => absolute_text(name, &absolute)?,
        Command::Trust(TrustArgs::Revoke { path: Some(path) }) => absolute(path)?,
        // A worktree is named or pointed at. Only a checkout's folder is a path.
        Command::Worktree(WorktreeArgs::Rm { name, .. })
            if Path::new(name.as_str()).join(".git").is_file() =>
        {
            absolute_text(name, &absolute)?;
        }
        _ => {}
    }
    Ok(())
}

/// Whether the source of an Agent Plugin names a folder from where the caller is. Core
/// reads any other as a repository, and `~/` and `/` do not depend on the folder.
fn is_written_as_path(source: &str) -> bool {
    matches!(source, "." | "..") || source.starts_with("./") || source.starts_with("../")
}

fn absolute_text(
    text: &mut String,
    absolute: &impl Fn(&mut PathBuf) -> Result<(), Fail>,
) -> Result<(), Fail> {
    let mut path = PathBuf::from(text.as_str());
    absolute(&mut path)?;
    *text = path.display().to_string();
    Ok(())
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
    /// Read the marker the bash tool set, if any, or that of an agent that is another program,
    /// whose commands are a model's too.
    pub(crate) fn from_env() -> Self {
        let marker = std::env::var_os(BASH_ENV);
        let marker = marker.or_else(|| std::env::var_os(PROGRAM_AGENT_ENV));
        Self::from_marker(marker.as_deref())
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
    pub(crate) fn denied(self, invocation: &Invocation) -> Option<Fail> {
        if self != Self::AgentBash {
            return None;
        }
        match &invocation.command {
            // A page is as available as the verb it is about.
            Command::Help(topic) => verbs::topic_access(*topic)
                .unwrap_or(verbs::AgentAccess::Denied(verbs::Denial::Undocumented))
                .refusal(self),
            Command::Version => None,
            command => invocation
                .verb
                .access
                .refusal(self)
                .or_else(|| match command {
                    Command::Run(args) => widening_flag(args),
                    Command::Session(SessionArgs::LsThere { .. }) => Some(Fail::new(
                        "--on is not available from a bash tool call",
                        "ask the user to run it; servo session ls lists the sessions here",
                    )),
                    _ => None,
                }),
        }
    }

    /// The refusal for `-c` overrides under this access: a command must not be
    /// able to run `servo` with its own sandbox or provider settings.
    pub(crate) fn denies_overrides(self, overrides: &[ConfigOverride]) -> Option<Fail> {
        (self == Self::AgentBash && !overrides.is_empty()).then(|| {
            Fail::new(
                "-c is not available from a bash tool call",
                "drop the override; a run takes the config the user set",
            )
        })
    }

    /// The refusal for `--cwd` under this access: config, trust, and the sandbox
    /// follow the folder, so a command must not choose them by naming another one.
    pub(crate) fn denies_cwd(self, invocation: &Invocation) -> Option<Fail> {
        (self == Self::AgentBash && invocation.cwd.is_some()).then(cwd_refused)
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
        if get(PROGRAM_AGENT_ENV).is_some() {
            // It would have none of the rules of the session that the agent works for.
            return Some(Fail::new(
                "servo run is not available to an agent of Servo that is another program",
                "do the work without it",
            ));
        }
        const DENIED: [&str; 8] = [
            "SERVO_BASE_URL",
            "SERVO_CONFIG",
            "SERVO_HOME",
            "SERVO_MODEL",
            "SERVO_API_KEY_ENV",
            "SERVO_MODELS_DEV_URL",
            "SERVO_LOG_LEVEL",
            "SERVO_THEME",
        ];
        let found = DENIED
            .iter()
            .find(|name| get(name).is_some_and(|value| !value.is_empty()))?;
        Some(Fail::new(
            format!("${found} is not available from a bash tool call"),
            "unset the variable; a run takes the config the user set",
        ))
    }
}

/// The refusal for `--cwd` from a bash tool call, wherever it stands.
pub(crate) fn cwd_refused() -> Fail {
    Fail::new(
        "--cwd is not available from a bash tool call",
        "cd to that folder first, then run servo without --cwd",
    )
}

/// The `run` flags a bash tool call may not pass, on a verb it may otherwise run.
fn widening_flag(args: &RunArgs) -> Option<Fail> {
    match args {
        // A command must not be able to widen its own session's sandbox.
        RunArgs {
            approve: Some(ApprovalPolicy::Always),
            ..
        } => Some(Fail::new(
            "--approve always is not available from a bash tool call",
            "drop the flag; refused commands are not rerun",
        )),
        // A checkout outside the workspace is host-side work the sandbox
        // refuses, and the flag is how a command would reach around it.
        RunArgs {
            worktree: WorktreeChoice::New(_),
            ..
        } => Some(Fail::new(
            "--worktree is not available from a bash tool call",
            "drop the flag; the run works in this directory",
        )),
        // It makes a worktree too.
        RunArgs { fork: true, .. } => Some(Fail::new(
            "--fork is not available from a bash tool call",
            "drop the flag; -r alone goes on in the session itself",
        )),
        // It would leave the limits and the permissions of the session behind.
        RunArgs { detach: true, .. } => Some(Fail::new(
            "--detach is not available from a bash tool call",
            "drop the flag, or start an agent for work that is to go on by itself",
        )),
        // The session asks its user first, and one that a step started could go in a circle.
        RunArgs {
            workflow: Some(_), ..
        } => Some(Fail::new(
            "--workflow is not available from a bash tool call",
            "start it in this session with workflow start; a step of a workflow cannot start one",
        )),
        // It turns off the hooks, one that blocks commands among them.
        RunArgs { simple: true, .. } => Some(Fail::new(
            "--simple is not available from a bash tool call",
            "drop the flag; a run keeps the plugins the user set",
        )),
        // Its program runs outside the sandbox.
        RunArgs { plugins, .. } if !plugins.is_empty() => Some(Fail::new(
            "--plugin is not available from a bash tool call",
            "drop the flag; only the user can add a plugin to a session",
        )),
        RunArgs { trust: true, .. } => Some(Fail::new(
            "--trust is not available from a bash tool call",
            "only the user can trust a project, with servo trust grant",
        )),
        RunArgs { allow, .. } if !allow.is_empty() => Some(Fail::new(
            "--allow is not available from a bash tool call",
            "drop the flag; a run gets no more than the session that started it",
        )),
        _ => None,
    }
}

/// What `servo session search` looks for.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SearchArgs {
    pub(crate) text: String,
    /// `--here`: only the sessions of this project.
    pub(crate) here: bool,
    /// `--since`: only what was said on this UTC day or later.
    pub(crate) since: Option<Day>,
    /// `--limit`: at most this many sessions.
    pub(crate) limit: Option<usize>,
    pub(crate) json: bool,
}

/// What `servo session export` writes down, and where.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ExportArgs {
    pub(crate) id: String,
    /// `--out`: a file that is not there yet, instead of standard output.
    pub(crate) out: Option<PathBuf>,
    /// `--json`: the log instead of Markdown.
    pub(crate) json: bool,
    /// `--thinking`: Markdown with what the model thought.
    pub(crate) thinking: bool,
}

/// `servo session`: what to do with stored sessions.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SessionArgs {
    /// `servo session` with nothing after it, which [`Invocation::browses`] settles.
    Browse,
    /// Keep a session's files out of the storage limit's reach, or stop.
    Keep {
        id: String,
        off: bool,
    },
    /// Write a session down for somebody else.
    Export(ExportArgs),
    /// Put sessions out of sight, or bring them back.
    Archive {
        ids: Vec<String>,
        archived: bool,
    },
    /// Delete sessions with their agents for good.
    Rm {
        ids: Vec<String>,
        /// `--yes`: without asking.
        yes: bool,
    },
    /// Give a stored session another folder.
    Move {
        id: String,
        dir: PathBuf,
    },
    Ls {
        all: bool,
        /// `--running`: only the sessions that run now, wherever they work.
        running: bool,
        /// `--archived`: only the sessions that are archived.
        archived: bool,
        /// `--unreadable`: only the sessions that cannot be read, wherever they are.
        unreadable: bool,
        json: bool,
        /// `--limit`: only this many of the newest.
        limit: Option<usize>,
    },
    /// `ls --on`: the sessions of another machine.
    LsThere {
        machine: String,
        running: bool,
        archived: bool,
        json: bool,
        limit: Option<usize>,
    },
    /// Find sessions by what was said in them.
    Search(SearchArgs),
    /// Bring a stored session back in the terminal, as `servo --resume` does.
    Resume(Box<TerminalArgs>),
    /// End the running sessions that `ids` name, or with `all` every one.
    Stop {
        ids: Vec<String>,
        all: bool,
    },
    /// Give a session one more message.
    Send(SendArgs),
    /// Wait until a session is finished.
    Wait(WaitArgs),
    /// Copy a session up to a finished turn into a new one.
    Fork(ForkOpts),
    /// Bring what is new in a fork into the files of the session it was forked from.
    Take {
        id: String,
        how: TakeHow,
    },
    /// Give a stored session a name.
    Rename {
        id: String,
        name: String,
    },
    /// Name the session this command runs inside.
    RenameCurrent {
        name: String,
    },
    Inspect(InspectArgs),
}

/// What `servo session take` does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TakeHow {
    /// Show the files and ask.
    Ask,
    /// Take them without asking.
    Yes,
    /// Reverse the last take.
    Undo,
}

/// `servo session send`: one message for one session.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct SendArgs {
    pub id: String,
    pub message: Task,
    /// Whether the turn that runs reads it, in place of the next one.
    pub steer: bool,
    /// As for a run.
    pub attach: Vec<PathBuf>,
    /// As for a run.
    pub from: Option<String>,
    /// Whether to wait until the session is finished with it.
    pub wait: bool,
}

/// `servo session wait`: which session, and how to say what it came to.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct WaitArgs {
    pub id: String,
    pub timeout: Option<Duration>,
    /// Whether to say what the session does while it is waited for.
    pub progress: bool,
    pub json: bool,
}

/// What a command line says about the session the terminal opens.
///
/// Bare `servo` and `servo session resume` both fill it, so the two spellings of a
/// resume are one operation.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct TerminalArgs {
    /// The stored session to bring back, in place of starting one.
    pub resume: Option<Reopen>,
    /// `--permissions`: what happens to a command no entry decides.
    pub permissions: Option<PermissionMode>,
    /// `-m`: the model to work on, in place of the configured or stored one.
    pub model: Option<String>,
    /// `--effort`: the reasoning level to work at.
    pub effort: Option<ReasoningEffort>,
    /// `--worktree[=<name>]` or `--no-worktree`, for a new session.
    pub worktree: WorktreeChoice,
    /// `-p`: the line to send once the terminal is open, as if typed there.
    pub prompt: Option<String>,
    /// `--base`: the commit the new worktree's branch starts at.
    pub base: Option<String>,
    /// `--fork`: go on in a copy of the session, which stays as it is.
    pub fork: bool,
    /// `--agent`: the definition the session follows.
    pub agent: Option<String>,
    /// `--attach`, repeatable: files to put in the prompt field.
    pub attach: Vec<PathBuf>,
    /// `--name`: what the new session is called.
    pub name: Option<String>,
    /// `--read-only`: no command can write to the project.
    pub read_only: bool,
    /// `--simple`: start without what was added to servo.
    pub simple: bool,
    /// `--plugin`, repeatable: the folders of plugins that are programs of their own.
    pub plugins: Vec<PathBuf>,
    /// `-s`: open the list of sessions, and none of them yet.
    pub sessions: bool,
    /// Set up a provider, and open no session.
    pub setup: bool,
    /// Bring a setup from other tools, and open no session.
    pub import: Option<ImportFrom>,
    /// `--on`: the machine that the session runs on, as `ssh` knows it.
    pub on: Option<String>,
    /// `--cwd` with `on`, which names a folder of that machine.
    pub folder: Option<PathBuf>,
}

impl TerminalArgs {
    /// The start that only sets up a provider.
    pub(crate) fn for_setup() -> Self {
        Self {
            setup: true,
            ..Self::default()
        }
    }

    /// The start that only brings a setup, from the tool that `only` names or from all.
    pub(crate) fn for_import(only: Option<String>) -> Self {
        Self {
            import: Some(only.map_or(ImportFrom::All, ImportFrom::Tool)),
            ..Self::default()
        }
    }

    /// The start at the list of sessions.
    fn at_the_sessions() -> Self {
        Self {
            sessions: true,
            ..Self::default()
        }
    }

    /// Whether it opens the list of the sessions of another machine, which it does when nothing
    /// says which session or what a new one is to be.
    pub(crate) fn lists_there(&self) -> bool {
        let said = Self {
            on: None,
            sessions: false,
            ..self.clone()
        };
        self.on.is_some() && said == Self::default()
    }

    /// Refuse options that cannot be used together.
    fn check(&self) -> Result<(), Fail> {
        if self.sessions && *self != Self::at_the_sessions() && !self.lists_there() {
            return Err(Fail::new(
                "--sessions opens the list of sessions, and only --cwd goes with it",
                "drop the other options, or drop --sessions to start a session with them",
            ));
        }
        self.check_on()?;
        let resuming = self.resume.is_some();
        worktree_fits(
            resuming,
            &self.worktree,
            self.base.is_some(),
            self.read_only,
        )?;
        fork_fits(resuming, self.fork)?;
        if resuming && self.name.is_some() {
            return Err(Fail::new(
                "--name cannot be used with --resume",
                "it names a new session; servo session rename <id> <name> names this one",
            ));
        }
        Ok(())
    }

    /// Refuse what a session on another machine cannot be opened with.
    fn check_on(&self) -> Result<(), Fail> {
        let Some(machine) = &self.on else {
            return Ok(());
        };
        let refused = [
            ("--fork", self.fork),
            ("--agent", self.agent.is_some()),
            ("--read-only", self.read_only),
            ("--simple", self.simple),
            ("--plugin", !self.plugins.is_empty()),
        ];
        if let Some((option, _)) = refused.iter().find(|(_, given)| *given) {
            return Err(Fail::new(
                format!("{option} cannot be used with --on"),
                format!("run servo there with it: ssh {machine}, then servo {option}"),
            ));
        }
        if self.resume.is_none() && self.folder.is_none() && !self.lists_there() {
            return Err(Fail::new(
                format!("--on {machine} needs a session or a folder"),
                "add -r for the latest session there, -r <id> for another one, or --cwd <dir> \
                 to start one in that folder",
            ));
        }
        Ok(())
    }
}

/// Which stored session the terminal brings back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Reopen {
    /// None was named: the latest one a person started here.
    Latest,
    /// An id, enough of one to name it, or words from a title, which
    /// [`crate::sessions::find`] reads.
    Named(String),
}

/// What `servo completions` prints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CompletionsArgs {
    /// The script a shell loads.
    Script(Shell),
    /// What completes the last of the words after `servo`, as the script asks.
    Answer { shell: Shell, words: Vec<OsString> },
}

/// `servo docs`: the manual built into this binary.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum DocsArgs {
    List,
    Page(String),
    Grep(String),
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
    Status {
        json: bool,
    },
    Grant,
    /// This project, or the one `path` names.
    Revoke {
        path: Option<PathBuf>,
    },
    Ls {
        json: bool,
    },
}

/// `servo worktree`: the worktrees of the repository this directory is in.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WorktreeArgs {
    Ls {
        json: bool,
    },
    Rm {
        /// The worktree's name, or a path to it.
        name: String,
        /// Do not ask, where nothing would be lost.
        yes: bool,
    },
}

/// `servo automation`: the owner's automations.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum AutomationArgs {
    Ls {
        json: bool,
    },
    Show {
        name: String,
        json: bool,
    },
    Add {
        name: String,
    },
    Enable {
        name: String,
    },
    Disable {
        name: String,
    },
    /// Start a run now.
    Run {
        name: String,
    },
    /// Run its check once, and start nothing.
    Test {
        name: String,
        json: bool,
    },
    Log {
        name: String,
        /// `--limit`: only this many of the newest.
        limit: Option<usize>,
        json: bool,
    },
    Rm {
        name: String,
        /// Do not ask.
        yes: bool,
    },
    /// Be the service.
    Serve,
}

/// `servo permissions check`: what would decide a command here.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct PermissionsArgs {
    /// The line, as it would be typed to `bash`.
    pub line: String,
    /// The mode to decide in, over the configured one.
    pub mode: Option<PermissionMode>,
    pub json: bool,
}

/// `servo provider`: what to do with the providers the config names.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ProviderArgs {
    Ls,
    Show {
        name: String,
    },
    Add(ProviderAddArgs),
    Rm {
        name: String,
    },
    /// Say what an endpoint says about its models.
    Test {
        name: String,
        /// Also send paid requests to find out what a model rejects.
        probe: bool,
    },
}

/// The provider `servo provider add` sets up.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ProviderAddArgs {
    /// A preset's name, or a URL.
    pub provider: String,
    pub name: Option<String>,
    pub api: Option<String>,
    pub model: Option<String>,
    /// Whether new sessions start on `model`.
    pub default: bool,
    /// Whether `model` reviews commands.
    pub reviewer: bool,
    pub key: ProviderKey,
    pub no_check: bool,
}

/// Where the key of a new provider comes from. It is never an argument, which every
/// process on the machine can read.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum ProviderKey {
    /// The variable its preset names, when just one of them is set.
    Found,
    Env(String),
    Stdin,
}

/// What a new plugin is written in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum PluginLanguage {
    #[default]
    TypeScript,
    Python,
    Rust,
}

/// `servo plugin`: what to ask about the plugins this build installs.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PluginArgs {
    Ls {
        json: bool,
    },
    Enable {
        name: String,
        json: bool,
    },
    Disable {
        name: String,
        json: bool,
    },
    Add(AddPackage),
    Update(UpdatePackages),
    Rm {
        name: String,
        yes: bool,
    },
    New {
        name: String,
        language: PluginLanguage,
    },
    Check {
        folder: PathBuf,
        write: bool,
    },
}

/// `servo plugin update [<name>]`: Agent Plugins to bring to another version.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct UpdatePackages {
    /// Every one without it.
    pub(crate) name: Option<String>,
    /// `--latest`: the newest version, however young.
    pub(crate) latest: bool,
    /// `--yes`: update without asking.
    pub(crate) yes: bool,
    /// `--install-packages`: fetch the npm packages it needs without asking.
    pub(crate) install_packages: bool,
}

/// `servo plugin add <source> [<name>]`: an Agent Plugin to install.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct AddPackage {
    /// A folder or the address of a repository, as typed.
    pub(crate) source: String,
    /// Which one, when the source is a list of plugins.
    pub(crate) name: Option<String>,
    /// `--yes`: install it without asking.
    pub(crate) yes: bool,
    /// `--install-packages`: fetch the npm packages it needs without asking.
    pub(crate) install_packages: bool,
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
    /// A server from the JSON its documentation gives.
    AddJson {
        name: Option<String>,
        /// The JSON, or `-` to read it from stdin.
        json: String,
        scope: ConfigScope,
    },
    Login {
        name: String,
    },
    Logout {
        name: String,
    },
    Approve {
        name: String,
    },
    /// `disable`, or `enable` when `disabled` is false.
    Switch {
        name: String,
        scope: ConfigScope,
        disabled: bool,
    },
}

/// `servo skill`: the skills a session in this directory could load.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SkillArgs {
    Ls { json: bool },
    Load { name: String },
}

/// `servo workflow`: the workflows a session in this directory could start.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct WorkflowArgs {
    pub(crate) ask: Ask,
    pub(crate) json: bool,
}

/// `servo memory`: what Servo remembers of this project and in every project.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum MemoryArgs {
    Ls {
        json: bool,
    },
    Show {
        name: String,
        everywhere: bool,
        json: bool,
    },
    Search {
        text: String,
        json: bool,
    },
    Rm {
        name: String,
        everywhere: bool,
        json: bool,
    },
}

/// `servo github`: the owner's sign-in to GitHub.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum GitHubArgs {
    SignIn,
    Status { json: bool },
    SignOut,
}

/// `servo usage`: what stored sessions say they used.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct UsageArgs {
    /// `--session`: one session, by a unique prefix of its id. Without it the
    /// report covers the session this command runs inside, if any, else all.
    pub(crate) session: Option<String>,
    /// `--here`: the sessions of this project alone.
    pub(crate) here: bool,
    /// `--since`: count only requests sent on this UTC day or later.
    pub(crate) since: Option<Day>,
    pub(crate) json: bool,
}

/// `servo import`: where a setup is brought from, and how much is asked.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct ImportArgs {
    /// The word of the one tool, or every one there is.
    pub(crate) only: Option<String>,
    pub(crate) dry_run: bool,
    pub(crate) yes: bool,
}

/// `servo update`: which version to install, and whether to install it.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct UpdateArgs {
    pub(crate) check: bool,
    /// `None` for the newest release.
    pub(crate) version: Option<Version>,
    pub(crate) yes: bool,
    pub(crate) json: bool,
}

/// `servo uninstall`: how much to remove.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct UninstallArgs {
    pub(crate) data: bool,
    pub(crate) dry_run: bool,
    pub(crate) yes: bool,
}

/// `servo storage`: what stored sessions take on disk, and removing some of it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum StorageArgs {
    Show { json: bool },
    Trim(StorageTrimArgs),
}

/// `servo storage trim`: what to remove, and from which sessions.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct StorageTrimArgs {
    pub(crate) dry_run: bool,
    pub(crate) yes: bool,
    pub(crate) older_than: Option<u64>,
    pub(crate) session: Option<String>,
    /// Empty for the kinds the settings list.
    pub(crate) kinds: Vec<String>,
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
    /// `resolved` reads every layer in place of the user file.
    Get {
        key: String,
        resolved: bool,
    },
    Set {
        key: String,
        value: String,
    },
    List {
        json: bool,
        resolved: bool,
    },
    Unset {
        key: String,
    },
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
    SessionSearch,
    SessionResume,
    SessionStop,
    SessionSend,
    SessionWait,
    SessionFork,
    SessionTake,
    SessionRename,
    SessionMove,
    SessionKeep,
    SessionExport,
    SessionArchive,
    SessionUnarchive,
    SessionRm,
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
    TrustLs,
    Worktree,
    WorktreeLs,
    WorktreeRm,
    Automation,
    AutomationLs,
    AutomationShow,
    AutomationAdd,
    AutomationEnable,
    AutomationDisable,
    AutomationRun,
    AutomationTest,
    AutomationLog,
    AutomationRm,
    AutomationServe,
    Permissions,
    PermissionsCheck,
    Provider,
    ProviderLs,
    ProviderShow,
    ProviderAdd,
    ProviderRm,
    ProviderTest,
    Plugin,
    PluginLs,
    PluginEnable,
    PluginDisable,
    PluginAdd,
    PluginUpdate,
    PluginRm,
    PluginNew,
    PluginCheck,
    Sandbox,
    SandboxStatus,
    Doctor,
    Mcp,
    McpLs,
    McpTools,
    McpAdd,
    McpAddJson,
    McpRm,
    McpLogin,
    McpLogout,
    McpApprove,
    McpEnable,
    McpDisable,
    Skill,
    SkillLs,
    SkillLoad,
    Workflow,
    WorkflowLs,
    WorkflowShow,
    WorkflowCheck,
    WorkflowSetup,
    Memory,
    MemoryLs,
    MemoryShow,
    MemorySearch,
    MemoryRm,
    GitHub,
    GitHubSignIn,
    GitHubStatus,
    GitHubSignOut,
    Usage,
    Storage,
    StorageTrim,
    Completions,
    Rpc,
    Acp,
    App,
    Web,
    WebPassword,
    WebStatus,
    WebForget,
    Update,
    Import,
    Uninstall,
    Docs,
    Config,
    ConfigGet,
    ConfigSet,
    ConfigList,
    ConfigUnset,
    ConfigEdit,
    Voice,
    VoiceRm,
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
    /// `--agent`: the definition the whole run follows.
    pub agent: Option<String>,
    /// `--workflow`: the workflow it starts in place of a task.
    pub workflow: Option<String>,
    /// Whether only its `setup` is to run, for `servo workflow setup`.
    pub sets_up: bool,
    /// `--input`, repeatable: what that workflow is given, as `name=value`.
    pub inputs: Vec<String>,
    /// `-m/--model`, which outranks the config layers.
    pub model: Option<String>,
    /// `--effort/--thinking`: the reasoning level this run asks for.
    pub effort: Option<ReasoningEffort>,
    /// `--resume [<id>]`: continue a stored session, or the latest one a person
    /// started in this checkout when no id is given.
    pub resume: Option<Resume>,
    /// `--approve`: how this run answers a request to rerun a refused command,
    /// over `permissions.approval.headless`.
    pub approve: Option<ApprovalPolicy>,
    /// `--permissions`: what happens to a command no entry decides.
    pub permissions: Option<PermissionMode>,
    /// `--on-ask`: whether a command that needs an answer ends the run, or is refused
    /// and the run goes on, which is what happens without the flag.
    pub on_ask: Option<OnAsk>,
    /// `--worktree[=<name>]` or `--no-worktree`; neither leaves `worktree.auto`
    /// to decide.
    pub worktree: WorktreeChoice,
    /// `--attach <path>`, repeatable: files that go to the model ahead of the
    /// task, in the order given.
    pub attach: Vec<PathBuf>,
    /// `--from`: where the task came from, when that is not the owner.
    pub from: Option<String>,
    /// `--output-schema`: the JSON Schema the answer has to fit.
    pub output_schema: Option<SchemaSource>,
    /// `--max-requests`, `--max-tokens`, and `--max-cost`: what this run may spend.
    pub limits: SpendLimits,
    /// `--max-time`: how long the run may take on the clock.
    pub max_time: Option<TimeLimit>,
    /// `--no-session`: nothing of the session is kept once the run ends.
    pub no_session: bool,
    /// `--name`: what the session is called.
    pub name: Option<String>,
    /// `-d/--detach`: the run goes on in a process of its own once it has begun.
    pub detach: bool,
    /// `--base`: the commit the new worktree's branch starts at.
    pub base: Option<String>,
    /// `--fork`: go on in a copy of the session, which stays as it is.
    pub fork: bool,
    /// `--read-only`: no command can write to the project.
    pub read_only: bool,
    /// `--simple`: start without what was added to servo.
    pub simple: bool,
    /// `--plugin`, repeatable: the folders of plugins that are programs of their own.
    pub plugins: Vec<PathBuf>,
    /// `--trust`: trust the project as it is, for this run alone.
    pub trust: bool,
    /// `--allow`, repeatable: commands that run without permission in this run.
    pub allow: Vec<String>,
    /// `--deny`, repeatable: commands that do not run in this run.
    pub deny: Vec<String>,
}

impl RunArgs {
    /// A run that nothing was said about.
    fn nothing() -> Self {
        Self {
            task: Task::Missing,
            json: false,
            no_stream: false,
            quiet: false,
            commands: None,
            agent: None,
            workflow: None,
            sets_up: false,
            inputs: Vec::new(),
            model: None,
            effort: None,
            resume: None,
            approve: None,
            permissions: None,
            on_ask: None,
            worktree: WorktreeChoice::Auto,
            attach: Vec::new(),
            from: None,
            output_schema: None,
            limits: SpendLimits::default(),
            max_time: None,
            no_session: false,
            name: None,
            detach: false,
            base: None,
            fork: false,
            read_only: false,
            simple: false,
            plugins: Vec::new(),
            trust: false,
            allow: Vec::new(),
            deny: Vec::new(),
        }
    }
}

impl RunArgs {
    /// The paths the command line gave this run to read.
    fn files(&mut self) -> impl Iterator<Item = &mut PathBuf> {
        let schema = match &mut self.output_schema {
            Some(SchemaSource::File(path)) => Some(path),
            _ => None,
        };
        self.attach.iter_mut().chain(schema)
    }
}

/// The time `--max-time` gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TimeLimit {
    pub after: Duration,
    /// As the command line spelled it, which is what the run says it reached.
    pub typed: String,
}

/// Which session `--resume` continues.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Resume {
    /// `--resume` alone: the latest session a person started in the current
    /// checkout, or directory outside one. A child session a plugin started is never the latest.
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
    code: u8,
    /// The option that nothing has, which may be a slip in one that there is.
    option: Option<String>,
}

impl Fail {
    pub(crate) fn new(problem: impl Into<String>, hint: impl Into<String>) -> Self {
        Self {
            problem: problem.into(),
            hint: hint.into(),
            code: 2,
            option: None,
        }
    }

    /// The same for what is no problem of usage or of config, which exits `2`.
    pub(crate) fn exiting(self, code: u8) -> Self {
        Self { code, ..self }
    }

    /// The same with another way out.
    pub(crate) fn hinting(self, hint: impl Into<String>) -> Self {
        Self {
            hint: hint.into(),
            ..self
        }
    }

    /// The same, asking whether the option of `verb` was meant that is spelled most like the one
    /// that nothing has.
    fn for_options_of(self, verb: &verbs::Verb) -> Self {
        let flags = verb.takes.flags.iter().flat_map(|flag| flag.names);
        let long = flags.copied().filter(|name| name.starts_with("--"));
        let known = long.chain(["--help"]);
        match self.option.as_deref().and_then(|it| nearest(it, known)) {
            Some(meant) => {
                let hint = format!("did you mean {meant}? Otherwise {}", self.hint);
                self.hinting(hint)
            }
            None => self,
        }
    }

    /// What a command that failed by it exits with.
    pub(crate) fn code(&self) -> u8 {
        self.code
    }

    /// Both lines apart, for a caller that hands the failure to someone else.
    pub(crate) fn into_error(self) -> Error {
        Error::Hinted {
            problem: self.problem,
            hint: self.hint,
        }
    }

    /// Both lines in one, where only a text can be handed on.
    pub(crate) fn message(&self) -> String {
        format!("{} ({})", self.problem, self.hint)
    }

    pub(crate) fn problem(&self) -> &str {
        &self.problem
    }

    pub(crate) fn hint(&self) -> &str {
        &self.hint
    }

    pub(crate) fn print(&self) {
        style::say(style::error(&self.problem));
        style::say(style::hint(&self.hint));
    }
}

impl fmt::Display for Fail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.problem)
    }
}

impl Fail {
    /// The failure behind `error`, with `hint` when it says nothing of what to do.
    pub(crate) fn of(error: &Error, hint: &str) -> Self {
        match error {
            Error::Secret { problem, hint } | Error::Hinted { problem, hint } => {
                Self::new(problem, hint)
            }
            // What a provider or the network said is never taken apart: its brackets are
            // its own.
            Error::Connect(_)
            | Error::Timeout(_)
            | Error::Status { .. }
            | Error::Stream(_)
            | Error::Decode(_) => Self::new(error.message(), hint),
            _ => Self::read(error.message(), hint),
        }
    }

    /// The failure [`Fail::message`] wrote as one line, or `hint` when `text` has no
    /// hint of its own. A hint may hold brackets, so the last one opened is not
    /// always where it starts, and the system ends its own errors with a number in them.
    pub(crate) fn read(text: &str, hint: &str) -> Self {
        let mut depth = 0_i32;
        let opens = text.char_indices().rev().find(|(_, letter)| {
            depth += match letter {
                ')' => 1,
                '(' => -1,
                _ => 0,
            };
            depth == 0
        });
        match opens {
            // A hint is a sentence. A last bracket with one word in it is the problem's own,
            // such as the address a request went to.
            Some((at, _))
                if text.ends_with(')')
                    && text[..at].ends_with(' ')
                    && text[at..].contains(' ')
                    && !text[at..].starts_with("(os error ") =>
            {
                Self::new(&text[..at - 1], &text[at + 1..text.len() - 1])
            }
            _ => Self::new(text, hint),
        }
    }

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
                "run servo --help, then servo <command> --help for its options"
            }
            lexopt::Error::MissingValue { .. } => "give it a value",
            lexopt::Error::NonUnicodeValue(_) | lexopt::Error::Custom(_) => {
                "values have to be text"
            }
        };
        let option = match &error {
            lexopt::Error::UnexpectedOption(option) if option.starts_with("--") => {
                Some(option.clone())
            }
            _ => None,
        };
        Self {
            option,
            ..Self::new(error.to_string(), hint)
        }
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
    let mut terminal = TerminalArgs::default();
    // The first option that is about the session bare `servo` opens, as `run`
    // takes it: no command may follow one.
    let mut about_session = None;
    let mut cwd = None;
    let (command, verb) = loop {
        let Some(arg) = parser.next()? else {
            if terminal.on.is_some() {
                // It is a folder of the other machine, which this process cannot go to.
                terminal.folder = cwd.take();
                if terminal.folder.is_some() && matches!(terminal.resume, Some(Reopen::Named(_))) {
                    return Err(folder_of_a_session());
                }
            }
            terminal.check()?;
            break (Command::Tui(Box::new(terminal)), &verbs::BARE);
        };
        if let Some(option) = StartOption::of(&arg) {
            if let Some(named) = option.read(&mut parser, &mut terminal)? {
                about_session.get_or_insert(named);
            }
            continue;
        }
        match arg {
            Short('r') | Long("resume") => {
                if terminal.resume.is_some() {
                    return Err(one_session());
                }
                terminal.resume = Some(reopen(&mut parser)?);
            }
            Short('s') | Long("sessions") => {
                terminal.sessions = true;
            }
            Long("cwd") => set_cwd(&mut cwd, &mut parser)?,
            Short('c') => {
                let text = parser.value()?.into_string().map_err(|_| {
                    Fail::new(
                        "-c takes key=value as text",
                        "write it as -c tui.bash_verbosity=output",
                    )
                })?;
                overrides.push(ConfigOverride::parse(&text)?);
            }
            Short('h') | Long("help") => break (Command::Help(HelpTopic::Root), &verbs::BARE),
            // Answered before anything can resolve config or start a runtime: a
            // script probing an install must not need one to exist.
            Short('V') | Long("version") => break (Command::Version, &verbs::BARE),
            Value(_) if terminal.resume.is_some() => return Err(one_session()),
            Value(name) => {
                if terminal.prompt.is_some() {
                    return Err(Fail::new(
                        "--prompt opens the terminal, so no command can follow it",
                        "for a run without the terminal, write servo run <task>",
                    ));
                }
                if terminal.name.is_some() {
                    return Err(Fail::new(
                        "--name names a session in the terminal, so no command can follow it",
                        "servo session rename <id> <name> names a stored one",
                    ));
                }
                if terminal.on.is_some() {
                    return Err(Fail::new(
                        "--on opens a session in the terminal, so no command can follow it",
                        "ssh runs any other command there, as in ssh <machine> servo session ls",
                    ));
                }
                if terminal.sessions {
                    return Err(Fail::new(
                        "--sessions opens the list of sessions, so no command can follow it",
                        "servo session ls prints the list",
                    ));
                }
                if let Some((option, example)) = about_session {
                    return Err(Fail::new(
                        format!(
                            "{option} before {} is about no session",
                            name.to_string_lossy()
                        ),
                        format!(
                            "write it after run, as servo run {example} <task>, or with no command"
                        ),
                    ));
                }
                break command(&mut parser, name, &mut cwd)?;
            }
            other => return Err(Fail::from(other.unexpected()).for_options_of(&verbs::BARE)),
        }
    };
    let mut command = command;
    if let Command::Session(SessionArgs::Resume(resume)) = &mut command
        && resume.on.is_some()
    {
        // As for bare `servo --on`, the folder is one of the other machine.
        resume.folder = cwd.take();
        if resume.folder.is_some() && matches!(resume.resume, Some(Reopen::Named(_))) {
            return Err(folder_of_a_session());
        }
    }
    let invocation = Invocation {
        overrides,
        cwd,
        command,
        verb,
    };
    if invocation.cwd.is_some() && invocation.names_a_session() {
        return Err(folder_of_a_session());
    }
    Ok(invocation)
}

fn folder_of_a_session() -> Fail {
    Fail::new(
        "--cwd cannot be used with a session you name",
        "a session runs in its own folder; drop --cwd, or drop the session to resume the \
         latest one in that folder",
    )
}

/// Read the machine after `--on`, which `ssh` is given as it is.
fn machine_name(on: &mut Option<String>, parser: &mut lexopt::Parser) -> Result<(), Fail> {
    let takes = || {
        Fail::new(
            "--on takes the name of a machine",
            "pass what you give to ssh, such as --on mini or --on me@mini.local",
        )
    };
    let name = parser.value().map_err(|_| takes())?;
    let name = name.into_string().map_err(|_| takes())?;
    // What begins with a dash is an option to ssh, and one of those runs a program here.
    let is_name = !name.is_empty()
        && !name.starts_with('-')
        && !name.contains(|c: char| c.is_whitespace() || c.is_control());
    if !is_name {
        return Err(takes());
    }
    if on.replace(name).is_some() {
        return Err(Fail::new("--on names one machine", "pass --on only once"));
    }
    Ok(())
}

/// Read the folder after `--cwd`, which is given once.
fn set_cwd(cwd: &mut Option<PathBuf>, parser: &mut lexopt::Parser) -> Result<(), Fail> {
    let folder = parser.value().ok().filter(|folder| !folder.is_empty());
    let folder = folder.ok_or_else(|| {
        Fail::new(
            "--cwd takes a folder",
            "pass the path of the folder to run in, such as --cwd ../api",
        )
    })?;
    if cwd.replace(PathBuf::from(folder)).is_some() {
        return Err(Fail::new(
            "servo runs in one folder",
            "pass --cwd only once",
        ));
    }
    Ok(())
}

/// The session after bare `servo`'s `-r`: attached to it, or the word that follows.
/// No command can follow `-r` there, so the word is not ambiguous.
fn reopen(parser: &mut lexopt::Parser) -> Result<Reopen, Fail> {
    let named = match parser.optional_value() {
        Some(attached) => Some(attached),
        None => parser
            .raw_args()?
            .next_if(|word| !word.to_string_lossy().starts_with('-')),
    };
    named.map_or(Ok(Reopen::Latest), named_session)
}

/// The words a person gave for a stored session.
fn named_session(words: OsString) -> Result<Reopen, Fail> {
    let words = words.into_string().map_err(|_| {
        Fail::new(
            "a session id or title has to be text",
            "see servo session ls",
        )
    })?;
    // An empty value is a variable that was not set, which is not a request for
    // the latest session.
    if words.trim().is_empty() {
        return Err(Fail::new(
            "the session to resume is empty",
            "give its id or words from its title, or nothing at all for the latest one",
        ));
    }
    Ok(Reopen::Named(words))
}

fn one_session() -> Fail {
    Fail::new(
        "--resume opens one session in the terminal, and takes nothing after it",
        "quote the words of a title; servo run -r <id> <task> sends one a task",
    )
}

/// The command `name` names, with the rest of its arguments.
fn command(
    parser: &mut lexopt::Parser,
    name: OsString,
    cwd: &mut Option<PathBuf>,
) -> Result<(Command, &'static verbs::Verb), Fail> {
    let name = name
        .into_string()
        .map_err(|_| Fail::new("a command has to be text", "run servo --help"))?;
    let Some(verb) = verbs::resolve(HelpTopic::Root, &name) else {
        let hint = match verbs::meant(HelpTopic::Root, &name) {
            Some(meant) => format!("did you mean {meant}? servo --help lists the commands"),
            None => "run servo --help to see the commands".to_owned(),
        };
        return Err(Fail::new(format!("{name} is not a command"), hint));
    };
    let mut line = Line {
        parser,
        verb,
        lead: None,
        cwd: cwd.take(),
    };
    let command = match (verb.parse)(&mut line) {
        Ok(command) => command,
        Err(fail) => return Err(fail.for_options_of(line.verb)),
    };
    *cwd = line.cwd;
    Ok((command, line.verb))
}

/// A command that takes a sub-command and runs `default`, a listing, when none is
/// named. `flags` are that listing's flags that may stand where the sub-command
/// goes.
pub(crate) fn group(
    line: &mut Line<'_>,
    default: &str,
    flags: &[&'static str],
) -> Result<Command, Fail> {
    let (topic, path) = (line.verb.topic, line.verb.name);
    // A command with one sub-command has nothing to tell apart.
    let only = verbs::children(topic).count() == 1;
    let noun = if only { "command" } else { "sub-command" };
    match line.parser.next()? {
        None => {}
        Some(Short('h') | Long("help")) => return Ok(Command::Help(topic)),
        Some(Long(flag)) if flags.contains(&flag) => {
            line.lead = flags.iter().find(|known| **known == flag).copied();
        }
        Some(Short(letter)) if leading(flags, letter).is_some() => {
            line.lead = leading(flags, letter);
        }
        Some(Value(value)) => {
            let sub = value.into_string().map_err(|_| {
                Fail::new(
                    format!("a {noun} has to be text"),
                    format!("see servo {path} --help"),
                )
            })?;
            let Some(verb) = verbs::resolve(topic, &sub) else {
                let named: Vec<String> = verbs::children(topic)
                    .map(|verb| verb.name.to_string())
                    .collect();
                let are = if only {
                    "the command is".to_owned()
                } else {
                    "the sub-commands are".to_owned()
                };
                let are = format!("{are} {}", verbs::series(&named, "and"));
                let hint = match verbs::meant(topic, &sub) {
                    Some(meant) => format!("did you mean {meant}? Otherwise {are}"),
                    None => are,
                };
                return Err(Fail::new(format!("{path} {sub} is not a {noun}"), hint));
            };
            return line.run(verb);
        }
        Some(other) if only => return Err(other.unexpected().into()),
        Some(other) => {
            return Err(Fail::new(
                other.unexpected().to_string(),
                format!("options belong to a sub-command; see servo {path} --help"),
            ));
        }
    }
    let Some(verb) = verbs::resolve(topic, default) else {
        return Err(Fail::new(
            format!("servo {path} has no {default} to run"),
            "this is a bug in servo",
        ));
    };
    line.run(verb)
}

/// The flag of a listing that `letter` is short for, when it is one of `flags`.
fn leading(flags: &[&'static str], letter: char) -> Option<&'static str> {
    let long = match letter {
        'a' => "all",
        'j' => "json",
        'l' => "limit",
        _ => return None,
    };
    flags.iter().find(|known| **known == long).copied()
}

/// A listing that takes only `--json`.
pub(crate) fn json_only(
    line: &mut Line<'_>,
    command: fn(bool) -> Command,
) -> Result<Command, Fail> {
    let mut json = line.lead == Some("json");
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Short('j') | Long("json") => json = true,
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(command(json))
}

/// `servo voice`. Its one command deletes something, so it runs only when named.
pub(crate) fn voice(line: &mut Line<'_>) -> Result<Command, Fail> {
    let bare = line
        .parser
        .try_raw_args()
        .is_some_and(|rest| rest.as_slice().is_empty());
    match bare {
        true => Ok(Command::Help(line.verb.topic)),
        false => group(line, "rm", &[]),
    }
}

/// `servo storage [--json]`, or one of its sub-commands.
pub(crate) fn storage(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut json = false;
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Short('j') | Long("json") => json = true,
            Value(value) if !json => {
                let sub = value.to_string_lossy();
                let Some(verb) = verbs::resolve(line.verb.topic, &sub) else {
                    let does = "servo storage shows what is stored, and servo storage trim \
                                removes some of it";
                    let hint = match verbs::meant(line.verb.topic, &sub) {
                        Some(meant) => format!("did you mean {meant}? {does}"),
                        None => does.to_owned(),
                    };
                    return Err(Fail::new(
                        format!("storage {sub} is not a sub-command"),
                        hint,
                    ));
                };
                return line.run(verb);
            }
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Storage(StorageArgs::Show { json }))
}

/// `servo import [<tool>] [--dry-run] [--yes]`.
pub(crate) fn import(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut args = ImportArgs::default();
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Long("dry-run") => args.dry_run = true,
            Short('y') | Long("yes") => args.yes = true,
            Value(tool) if args.only.is_none() => {
                let tool = tool.to_string_lossy().into_owned();
                let known = IMPORT_TOOLS.map(|(word, _)| word);
                if !known.contains(&tool.as_str()) {
                    return Err(Fail::new(
                        format!("servo import does not know {tool}"),
                        format!("name one of {}, or none for all of them", known.join(", ")),
                    ));
                }
                args.only = Some(tool);
            }
            other => return Err(other.unexpected().into()),
        }
    }
    if args.dry_run && args.yes {
        return Err(Fail::new(
            "--dry-run and --yes cannot be used together",
            "--dry-run prints what --yes would bring",
        ));
    }
    Ok(Command::Import(args))
}

/// `servo update [--check] [--version V] [--yes] [--json]`.
pub(crate) fn update(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut args = UpdateArgs::default();
    let parser = &mut *line.parser;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Long("check") => args.check = true,
            Short('y') | Long("yes") => args.yes = true,
            Short('j') | Long("json") => args.json = true,
            Short('V') | Long("version") => {
                let value = parser.value()?;
                let value = value.to_string_lossy();
                // The tag of a release has the letter.
                let version = Version::parse(value.strip_prefix('v').unwrap_or(&value));
                args.version = Some(version.ok_or_else(|| {
                    Fail::new(
                        format!("--version {value} is not a version of Servo"),
                        "write all of it, such as --version 0.20.0 or --version 0.21.0-rc.1",
                    )
                })?);
            }
            other => return Err(other.unexpected().into()),
        }
    }
    if args.check && args.version.is_some() {
        return Err(Fail::new(
            "--check and --version cannot be used together",
            "--check only looks for the newest version",
        ));
    }
    Ok(Command::Update(args))
}

/// `servo uninstall [--data] [--dry-run] [--yes]`.
pub(crate) fn uninstall(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut args = UninstallArgs::default();
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Long("data") => args.data = true,
            Long("dry-run") => args.dry_run = true,
            Short('y') | Long("yes") => args.yes = true,
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Uninstall(args))
}

/// `servo storage trim [--dry-run] [--yes] [--older-than DAYS] [--session ID] [KIND...]`.
pub(crate) fn storage_trim(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut args = StorageTrimArgs::default();
    let parser = &mut *line.parser;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Long("dry-run") => args.dry_run = true,
            Short('y') | Long("yes") => args.yes = true,
            Long("older-than") => {
                let days = parser.value()?;
                let days = days.to_string_lossy();
                args.older_than = Some(days.parse().map_err(|_| {
                    Fail::new(
                        format!("--older-than {days} is not a number of days"),
                        "write a whole number, such as --older-than 14",
                    )
                })?);
            }
            Short('s') | Long("session") => args.session = Some(session_id(parser.value()?)?),
            Value(kind) => {
                let kind = kind.to_string_lossy().into_owned();
                if !args.kinds.contains(&kind) {
                    args.kinds.push(kind);
                }
            }
            other => return Err(other.unexpected().into()),
        }
    }
    if args.session.is_some() && args.older_than.is_some() {
        return Err(Fail::new(
            "--session and --older-than cannot be used together",
            "--session trims that session whatever its age",
        ));
    }
    Ok(Command::Storage(StorageArgs::Trim(args)))
}

/// A verb that takes nothing but `--help`.
pub(crate) fn no_arguments(line: &mut Line<'_>, command: Command) -> Result<Command, Fail> {
    match line.parser.next()? {
        None => Ok(command),
        Some(Short('h') | Long("help")) => Ok(Command::Help(line.verb.topic)),
        Some(other) => Err(other.unexpected().into()),
    }
}

/// `servo acp [--setup]`.
pub(crate) fn acp_args(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut setup = false;
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Long("setup") => setup = true,
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Acp { setup })
}

/// What `servo web` does.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum WebArgs {
    Serve {
        port: Option<u16>,
        plugins: Vec<PathBuf>,
    },
    /// Set the access password, or take it away.
    Password {
        remove: bool,
    },
    Status {
        json: bool,
    },
    /// Sign out the browsers with this name or ID, or all of them.
    Forget {
        browser: Option<String>,
    },
}

/// `servo rpc [--plugin <folder>]...`.
pub(crate) fn rpc(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut plugins = Vec::new();
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Long("plugin") => plugins.push(plugin_folder(line.parser)?),
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Rpc { plugins })
}

/// `servo web [--port N] [--plugin <folder>]...`.
pub(crate) fn web(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut port = None;
    let mut plugins = Vec::new();
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Long("port") => {
                let value = line.parser.value()?;
                port = Some(value.to_str().and_then(|it| it.parse().ok()).ok_or_else(|| {
                    Fail::new(
                        format!("{} is no port", value.display()),
                        "servo web --port takes a number up to 65535, or 0 for any free one",
                    )
                })?);
            }
            Long("plugin") => plugins.push(plugin_folder(line.parser)?),
            Value(value) if port.is_none() && plugins.is_empty() => {
                let sub = value.to_string_lossy();
                let Some(verb) = verbs::resolve(line.verb.topic, &sub) else {
                    return Err(Fail::new(
                        format!("web {sub} is not a sub-command"),
                        "servo web --help lists what there is",
                    ));
                };
                return line.run(verb);
            }
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Web(WebArgs::Serve { port, plugins }))
}

/// `servo web password [--remove]`.
pub(crate) fn web_password(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut remove = false;
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Long("remove") => remove = true,
            Value(_) => {
                return Err(Fail::new(
                    "the password is not given on the command line, where other programs can read it",
                    "run servo web password, and type it when it asks",
                ));
            }
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Web(WebArgs::Password { remove }))
}

/// `servo web status [--json]`.
pub(crate) fn web_status(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut json = false;
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Short('j') | Long("json") => json = true,
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Web(WebArgs::Status { json }))
}

/// `servo web forget <browser> | --all`.
pub(crate) fn web_forget(line: &mut Line<'_>) -> Result<Command, Fail> {
    let (mut browser, mut all) = (None, false);
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Long("all") => all = true,
            Value(value) if browser.is_none() => {
                browser = Some(value.to_string_lossy().into_owned());
            }
            other => return Err(other.unexpected().into()),
        }
    }
    if browser.is_some() == all {
        return Err(Fail::new(
            "servo web forget takes one browser, or --all",
            "servo web status lists them",
        ));
    }
    Ok(Command::Web(WebArgs::Forget { browser }))
}

/// `servo trust revoke [<path>]`.
pub(crate) fn trust_revoke_args(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut path = None;
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Value(value) if path.is_none() => path = Some(PathBuf::from(value)),
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Trust(TrustArgs::Revoke { path }))
}

/// `servo worktree rm <name|path> [--yes]`.
pub(crate) fn worktree_rm(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut name = None;
    let mut yes = false;
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Short('y') | Long("yes") => yes = true,
            Value(value) if name.is_none() => {
                name = Some(value.into_string().map_err(|_| {
                    Fail::new("a worktree's name has to be text", "see servo worktree ls")
                })?);
            }
            other => return Err(other.unexpected().into()),
        }
    }
    let name = name.filter(|name| !name.is_empty()).ok_or_else(|| {
        Fail::new(
            "worktree rm needs a worktree's name or path",
            "servo worktree ls lists them",
        )
    })?;
    Ok(Command::Worktree(WorktreeArgs::Rm { name, yes }))
}

/// `servo automation <cmd> <name>`, where `command` takes nothing but the name.
pub(crate) fn automation_named(
    line: &mut Line<'_>,
    command: fn(String) -> AutomationArgs,
) -> Result<Command, Fail> {
    automation(line, &[], |name, _| command(name))
}

/// What may follow the name of an automation.
#[derive(Debug, Default)]
pub(crate) struct AutomationFlags {
    json: bool,
    yes: bool,
    limit: Option<usize>,
}

pub(crate) fn automation_show(line: &mut Line<'_>) -> Result<Command, Fail> {
    automation(line, &["json"], |name, AutomationFlags { json, .. }| {
        AutomationArgs::Show { name, json }
    })
}

pub(crate) fn automation_test(line: &mut Line<'_>) -> Result<Command, Fail> {
    automation(line, &["json"], |name, AutomationFlags { json, .. }| {
        AutomationArgs::Test { name, json }
    })
}

pub(crate) fn automation_log(line: &mut Line<'_>) -> Result<Command, Fail> {
    automation(line, &["json", "limit"], |name, flags| {
        let AutomationFlags { json, limit, .. } = flags;
        AutomationArgs::Log { name, limit, json }
    })
}

pub(crate) fn automation_rm(line: &mut Line<'_>) -> Result<Command, Fail> {
    automation(line, &["yes"], |name, AutomationFlags { yes, .. }| {
        AutomationArgs::Rm { name, yes }
    })
}

/// The name of an automation, with those of the flags that are in `takes`.
fn automation(
    line: &mut Line<'_>,
    takes: &[&str],
    command: impl FnOnce(String, AutomationFlags) -> AutomationArgs,
) -> Result<Command, Fail> {
    let verb = line.verb.name;
    let mut name = None;
    let mut flags = AutomationFlags::default();
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Short('j') | Long("json") if takes.contains(&"json") => flags.json = true,
            Short('y') | Long("yes") if takes.contains(&"yes") => flags.yes = true,
            Short('l') | Long("limit") if takes.contains(&"limit") => {
                session_limit(&mut flags.limit, line.parser)?;
            }
            Value(value) if name.is_none() => {
                name = Some(value.into_string().map_err(|_| {
                    Fail::new(
                        "an automation's name has to be text",
                        "see servo automation ls",
                    )
                })?);
            }
            other => return Err(other.unexpected().into()),
        }
    }
    let name = name.filter(|name| !name.is_empty()).ok_or_else(|| {
        Fail::new(
            format!("automation {verb} needs an automation's name"),
            match verb {
                "add" => "such as servo automation add morning-issues",
                _ => "servo automation ls lists them",
            },
        )
    })?;
    Ok(Command::Automation(command(name, flags)))
}

/// `servo permissions check "<command>" [--mode all|auto|manual] [--json]`.
pub(crate) fn permissions_check(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut text = None;
    let mut mode = None;
    let mut json = false;
    let quote = "quote the whole command, such as servo permissions check \"git push\"";
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Short('j') | Long("json") => json = true,
            Short('P') | Long("mode") => {
                let value = line.parser.value()?.into_string().ok();
                let parsed = value.as_deref().and_then(PermissionMode::parse);
                let parsed = parsed.ok_or_else(|| {
                    Fail::new("--mode takes all, auto, or manual", "such as --mode manual")
                })?;
                if mode.replace(parsed).is_some() {
                    return Err(Fail::new("--mode was given twice", "give it once"));
                }
            }
            Value(value) if text.is_none() => {
                text = Some(
                    value
                        .into_string()
                        .map_err(|_| Fail::new("a command to check has to be text", quote))?,
                );
            }
            Value(_) => return Err(Fail::new("permissions check takes one command", quote)),
            other => return Err(other.unexpected().into()),
        }
    }
    let text = text
        .filter(|text| !text.trim().is_empty())
        .ok_or_else(|| Fail::new("permissions check needs a command", quote))?;
    Ok(Command::Permissions(PermissionsArgs {
        line: text,
        mode,
        json,
    }))
}

/// `servo provider test <name> [--probe]`.
pub(crate) fn provider_test(line: &mut Line<'_>) -> Result<Command, Fail> {
    let example = "such as servo provider test openai; a provider is named under providers in \
                   the config";
    let mut name = None;
    let mut probe = false;
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Long("probe") => probe = true,
            Value(value) if name.is_none() => {
                name = Some(
                    value
                        .into_string()
                        .map_err(|_| Fail::new("a provider's name has to be text", example))?,
                );
            }
            Value(_) => return Err(Fail::new("provider test takes one provider", example)),
            other => return Err(other.unexpected().into()),
        }
    }
    let name = name
        .filter(|name| !name.is_empty())
        .ok_or_else(|| Fail::new("provider test needs a provider's name", example))?;
    Ok(Command::Provider(ProviderArgs::Test { name, probe }))
}

/// `servo provider ls`.
pub(crate) fn provider_ls(line: &mut Line<'_>) -> Result<Command, Fail> {
    match line.parser.next()? {
        None => Ok(Command::Provider(ProviderArgs::Ls)),
        Some(Short('h') | Long("help")) => Ok(Command::Help(line.verb.topic)),
        Some(other) => Err(other.unexpected().into()),
    }
}

/// `servo provider show|rm <name>`.
pub(crate) fn provider_named(
    line: &mut Line<'_>,
    command: fn(String) -> ProviderArgs,
) -> Result<Command, Fail> {
    let hint = "servo provider ls lists them";
    let mut name = None;
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Value(value) if name.is_none() => {
                name = Some(
                    value
                        .into_string()
                        .map_err(|_| Fail::new("a provider's name has to be text", hint))?,
                );
            }
            other => return Err(other.unexpected().into()),
        }
    }
    let name = name.filter(|name| !name.is_empty()).ok_or_else(|| {
        Fail::new(
            format!("provider {} needs a provider's name", line.verb.name),
            hint,
        )
    })?;
    Ok(Command::Provider(command(name)))
}

/// `servo provider add <preset|url> [options]`.
pub(crate) fn provider_add(line: &mut Line<'_>) -> Result<Command, Fail> {
    let example = "such as servo provider add anthropic; see servo provider add --help";
    let mut provider = None;
    let (mut name, mut api, mut model, mut key_env) = (None, None, None, None);
    let (mut default, mut reviewer) = (false, false);
    let (mut key_stdin, mut no_check) = (false, false);
    while let Some(arg) = line.parser.next()? {
        let (held, flag) = match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Long("default") => {
                default = true;
                continue;
            }
            Long("reviewer") => {
                reviewer = true;
                continue;
            }
            Long("key-stdin") => {
                key_stdin = true;
                continue;
            }
            Long("no-check") => {
                no_check = true;
                continue;
            }
            Short('n') | Long("name") => (&mut name, "--name"),
            Long("api") => (&mut api, "--api"),
            Long("model") | Short('m') => (&mut model, "--model"),
            Short('k') | Long("key-env") => (&mut key_env, "--key-env"),
            Value(value) if provider.is_none() => {
                provider = Some(
                    value
                        .into_string()
                        .map_err(|_| Fail::new("a provider has to be text", example))?,
                );
                continue;
            }
            Value(_) => return Err(Fail::new("provider add takes one provider", example)),
            other => return Err(other.unexpected().into()),
        };
        let value = line.parser.value()?.into_string().ok();
        let value = value.filter(|value| !value.trim().is_empty());
        *held = Some(value.ok_or_else(|| Fail::new(format!("{flag} needs a value"), example))?);
    }
    let provider = provider
        .filter(|provider: &String| !provider.trim().is_empty())
        .ok_or_else(|| Fail::new("provider add needs a preset or a URL", example))?;
    if default && model.is_none() {
        return Err(Fail::new(
            "--default needs the model new sessions start on",
            "name it with --model",
        ));
    }
    let key = match (key_env, key_stdin) {
        (Some(_), true) => {
            return Err(Fail::new(
                "--key-env and --key-stdin cannot both say where the key is",
                "keep one of them",
            ));
        }
        (Some(variable), false) => ProviderKey::Env(variable),
        (None, true) => ProviderKey::Stdin,
        (None, false) => ProviderKey::Found,
    };
    Ok(Command::Provider(ProviderArgs::Add(ProviderAddArgs {
        provider,
        name,
        api,
        model,
        default,
        reviewer,
        key,
        no_check,
    })))
}

/// The value of the limit `name`, as `parse` reads it.
fn limit(
    parser: &mut lexopt::Parser,
    name: &'static str,
    parse: fn(&str, &str) -> Result<u64, String>,
) -> Result<u64, Fail> {
    let hint = if name == "--max-cost" {
        "pass US dollars, such as --max-cost 0.50".to_owned()
    } else {
        format!("pass a whole number, such as {name} 20")
    };
    let value = parser
        .value()
        .map_err(|_| Fail::new(format!("{name} takes an amount"), hint.clone()))?;
    parse(name, &value.to_string_lossy()).map_err(|problem| Fail::new(problem, hint))
}

fn time_limit(parser: &mut lexopt::Parser) -> Result<TimeLimit, Fail> {
    const HINT: &str = "pass a whole number with s, m, or h, such as --max-time 30m";
    let value = parser
        .value()
        .map_err(|_| Fail::new("--max-time takes a time", HINT))?;
    let typed = value.to_string_lossy().into_owned();
    let seconds = [('s', 1), ('m', 60), ('h', 3600)]
        .into_iter()
        .find_map(|(unit, each)| {
            let number = typed.strip_suffix(unit)?;
            // `parse` would take a sign.
            let digits = number.bytes().all(|byte| byte.is_ascii_digit());
            digits.then(|| number.parse::<u64>().ok()?.checked_mul(each))?
        })
        .filter(|seconds| *seconds > 0)
        .ok_or_else(|| Fail::new(format!("{typed} is not a time of at least 1s"), HINT))?;
    Ok(TimeLimit {
        after: Duration::from_secs(seconds),
        typed,
    })
}

fn set_limit(limit: &mut Option<u64>, name: &str, value: u64) -> Result<(), Fail> {
    if limit.replace(value).is_some() {
        return Err(Fail::new(
            "a run has one limit of each kind",
            format!("pass {name} only once"),
        ));
    }
    Ok(())
}

/// Where a `--from` says that the text came from.
fn set_from(from: &mut Option<String>, parser: &mut lexopt::Parser) -> Result<(), Fail> {
    const HINT: &str = "name it in a word, such as --from mail or --from acme/app#7";
    let value = parser
        .value()
        .map_err(|_| Fail::new("--from takes the name of where the text came from", HINT))?;
    let name = value.to_string_lossy().into_owned();
    check_outside_name(&name).map_err(|error| Fail::new(error.message(), HINT))?;
    if from.replace(name).is_some() {
        return Err(Fail::new(
            "text comes from one place",
            "pass --from only once",
        ));
    }
    Ok(())
}

pub(crate) fn run_args(line: &mut Line<'_>) -> Result<Command, Fail> {
    let parser = &mut *line.parser;
    let mut args = RunArgs::nothing();
    // The word right after a `-r` with no `=`: the session when a task is given
    // too, and otherwise the task.
    let mut after_resume = None;
    let mut detached_resume = false;
    // What bare `servo` takes too is read where it reads it.
    let mut start = TerminalArgs::default();
    while let Some(arg) = parser.next()? {
        let shared = StartOption::of(&arg).filter(|option| option.is_of_a_run());
        if let Some(option) = shared {
            option.read(parser, &mut start)?;
            continue;
        }
        match arg {
            Short('q') | Long("quiet") => args.quiet = true,
            Long("no-session") => args.no_session = true,
            Short('d') | Long("detach") => args.detach = true,
            Long("cwd") => set_cwd(&mut line.cwd, parser)?,
            Short('F') | Long("from") => set_from(&mut args.from, parser)?,
            Short('O') | Long("output-schema") => {
                let value = parser.value().map_err(|_| {
                    Fail::new(
                        "--output-schema takes a file",
                        "pass the path of a JSON Schema, or - to read it from stdin",
                    )
                })?;
                let source = if value == "-" {
                    SchemaSource::Stdin
                } else {
                    SchemaSource::File(PathBuf::from(value))
                };
                if args.output_schema.replace(source).is_some() {
                    return Err(Fail::new(
                        "an answer is held to one schema",
                        "pass --output-schema only once",
                    ));
                }
            }
            Long("max-requests") => {
                let requests = limit(parser, "--max-requests", SpendLimits::parse_count)?;
                set_limit(&mut args.limits.requests, "--max-requests", requests)?;
            }
            Long("max-tokens") => {
                let tokens = limit(parser, "--max-tokens", SpendLimits::parse_count)?;
                set_limit(&mut args.limits.tokens, "--max-tokens", tokens)?;
            }
            Long("max-cost") => {
                let micros = limit(parser, "--max-cost", SpendLimits::parse_cost)?;
                set_limit(&mut args.limits.cost_micros, "--max-cost", micros)?;
            }
            Short('t') | Long("max-time") => {
                if args.max_time.replace(time_limit(parser)?).is_some() {
                    return Err(Fail::new(
                        "a run has one time limit",
                        "pass --max-time only once",
                    ));
                }
            }
            Short('v') | Long("bash-verbosity") => {
                let value = parser.value()?.into_string().map_err(|_| {
                    Fail::new(
                        "--bash-verbosity takes a level",
                        "the levels are description, command, and output",
                    )
                })?;
                match CommandLevel::parse(&value) {
                    Some(level) => args.commands = Some(level),
                    None => {
                        return Err(Fail::new(
                            format!("--bash-verbosity {value} is not a level"),
                            "the levels are description, command, and output",
                        ));
                    }
                }
            }
            Long("approve") => {
                let value = parser.value()?.into_string().ok();
                let policy = value
                    .as_deref()
                    .and_then(ApprovalPolicy::parse)
                    .ok_or_else(|| {
                        Fail::new("--approve takes never or always", "pass --approve never")
                    })?;
                args.approve = Some(policy);
            }
            Long("on-ask") => {
                let value = parser.value()?.into_string().ok();
                let on_ask = value.as_deref().and_then(OnAsk::parse).ok_or_else(|| {
                    Fail::new(
                        "--on-ask takes refuse, fail, or wait",
                        "refuse lets the model go on without the command, fail ends the run, and \
                         wait keeps a run with --detach waiting for you",
                    )
                })?;
                args.on_ask = Some(on_ask);
            }
            Short('N') | Long("no-stream") => args.no_stream = true,
            Short('j') | Long("json") => args.json = true,
            Long("workflow") => {
                let name = text_after(parser, "--workflow", "the name of a workflow")?;
                if args.workflow.replace(name).is_some() {
                    return Err(Fail::new(
                        "a run starts one workflow",
                        "pass --workflow only once",
                    ));
                }
            }
            Long("input") => {
                let input = text_after(parser, "--input", "an input as name=value")?;
                args.inputs.push(input);
            }
            Long("trust") => args.trust = true,
            Long("allow") => args.allow.push(command_glob("--allow", parser)?),
            Long("deny") => args.deny.push(command_glob("--deny", parser)?),
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::Run)),
            Short('r') | Long("resume") => {
                if args.resume.is_some() {
                    return Err(Fail::new(
                        "a run continues one session",
                        "pass --resume only once",
                    ));
                }
                args.resume = Some(match parser.optional_value() {
                    Some(value) => Resume::Id(session_id(value)?),
                    None => {
                        detached_resume = true;
                        after_resume = parser
                            .raw_args()?
                            .next_if(|word| !word.to_string_lossy().starts_with('-'));
                        Resume::Latest
                    }
                });
            }
            Value(value) => set_task(&mut args.task, value)?,
            other => return Err(other.unexpected().into()),
        }
    }
    args.name = start.name;
    args.attach = start.attach;
    args.effort = start.effort;
    args.permissions = start.permissions;
    args.model = start.model;
    args.agent = start.agent;
    args.read_only = start.read_only;
    args.simple = start.simple;
    args.plugins = start.plugins;
    args.fork = start.fork;
    args.base = start.base;
    args.worktree = start.worktree;
    if let Some(word) = after_resume {
        match args.task {
            Task::Missing => set_task(&mut args.task, word)?,
            _ => args.resume = Some(Resume::Id(session_id(word)?)),
        }
    }
    if let Task::Text(word) = &args.task
        && detached_resume
        && args.resume == Some(Resume::Latest)
        && looks_like_id(word)
    {
        return Err(Fail::new(
            format!("{word} looks like a session id, and there is no task for the session"),
            format!(
                "write the id right after -r and then the task, as servo run -r {word} <task>; \
                 if it is the task, pipe it to servo run -r -"
            ),
        ));
    }
    let resuming = args.resume.is_some();
    worktree_fits(
        resuming,
        &args.worktree,
        args.base.is_some(),
        args.read_only,
    )?;
    fork_fits(resuming, args.fork)?;
    if let Some(glob) = args.allow.iter().find(|glob| args.deny.contains(glob)) {
        return Err(Fail::new(
            format!("{glob} is given to both --allow and --deny"),
            "pass it to one of them",
        ));
    }
    if args.resume.is_some() && args.no_session {
        return Err(Fail::new(
            "--no-session cannot be used with --resume",
            "a resumed session is already saved; drop one of the two",
        ));
    }
    if args.no_session && args.detach {
        return Err(Fail::new(
            "--no-session cannot be used with --detach",
            "the session is where the answer is read later; drop one of the two",
        ));
    }
    if args.on_ask == Some(OnAsk::Wait) && !args.detach {
        return Err(Fail::new(
            "--on-ask wait needs --detach",
            "nobody could ever answer here; add --detach, or use --on-ask refuse",
        ));
    }
    if args.no_session && args.name.is_some() {
        return Err(Fail::new(
            "--no-session cannot be used with --name",
            "a session that is deleted is never listed; drop one of the two",
        ));
    }
    workflow_fits(&args)?;
    if args.task == Task::Stdin && args.output_schema == Some(SchemaSource::Stdin) {
        return Err(Fail::new(
            "the task and the schema cannot both come from stdin",
            "pass the task as an argument, or the schema as a file",
        ));
    }
    Ok(Command::Run(Box::new(args)))
}

/// The text after `flag`, which is `what`.
fn text_after(parser: &mut lexopt::Parser, flag: &str, what: &str) -> Result<String, Fail> {
    let refused = || {
        Fail::new(
            format!("{flag} takes {what}"),
            "servo workflow ls lists the workflows here with their inputs",
        )
    };
    let value = parser.value().map_err(|_| refused())?;
    let value = value.into_string().map_err(|_| refused())?;
    match value.is_empty() {
        true => Err(refused()),
        false => Ok(value),
    }
}

/// A workflow has its own steps, so what says something about a task has no place beside it.
fn workflow_fits(args: &RunArgs) -> Result<(), Fail> {
    if args.workflow.is_none() {
        return match args.inputs.is_empty() {
            true => Ok(()),
            false => Err(Fail::new(
                "--input is for a workflow",
                "name one with --workflow, or drop --input",
            )),
        };
    }
    let beside = [
        ("a task", args.task != Task::Missing),
        ("--resume", args.resume.is_some()),
        ("--agent", args.agent.is_some()),
        ("--attach", !args.attach.is_empty()),
        ("--from", args.from.is_some()),
        ("--detach", args.detach),
        ("--read-only", args.read_only),
    ];
    match beside.iter().find(|(_, is_there)| *is_there) {
        Some((what, _)) => Err(Fail::new(
            format!("--workflow cannot be used with {what}"),
            "drop one of the two; --input name=value gives a workflow what it needs",
        )),
        None => Ok(()),
    }
}

/// Take `value` as the task of a run that has none yet.
fn set_task(task: &mut Task, value: OsString) -> Result<(), Fail> {
    if *task != Task::Missing {
        return Err(Fail::new(
            "run takes one task",
            "quote a task with spaces, or pass - to read it from stdin",
        ));
    }
    let value = value
        .into_string()
        .map_err(|_| Fail::new("the task has to be text", "pass - to read it from stdin"))?;
    *task = match value.as_str() {
        "-" => Task::Stdin,
        _ => Task::Text(value),
    };
    Ok(())
}

/// The session a run continues, which the store judges.
fn session_id(value: OsString) -> Result<String, Fail> {
    value.into_string().map_err(|_| {
        Fail::new(
            "the session id has to be text",
            "it comes from servo session ls",
        )
    })
}

/// Whether `word` has the shape of a session id, or of enough of one that a person
/// would copy it. An id is a ULID, and those made until the year 2039 start with `01`.
fn looks_like_id(word: &str) -> bool {
    let base32 = |byte: u8| {
        byte.is_ascii_alphanumeric()
            && !matches!(byte.to_ascii_uppercase(), b'I' | b'L' | b'O' | b'U')
    };
    (6..=26).contains(&word.len()) && word.starts_with("01") && word.bytes().all(base32)
}

/// The mode `--permissions` names.
fn permission_mode(parser: &mut lexopt::Parser) -> Result<PermissionMode, Fail> {
    let value = parser.value()?.into_string().ok();
    value
        .as_deref()
        .and_then(PermissionMode::parse)
        .ok_or_else(|| {
            Fail::new(
                "--permissions takes all, auto, or manual",
                "all runs a command no entry decides, auto has a model review it, and manual \
                 asks about it",
            )
        })
}

/// Read the model after `-m`.
fn model_name(parser: &mut lexopt::Parser) -> Result<String, Fail> {
    parser
        .value()?
        .into_string()
        .map_err(|_| Fail::new("--model takes text", "use provider/model, or just model"))
}

/// Read the level after `--effort`, which may be repeated but not contradicted.
fn set_effort(
    effort: &mut Option<ReasoningEffort>,
    parser: &mut lexopt::Parser,
) -> Result<(), Fail> {
    let value = parser.value()?.into_string().map_err(|_| {
        Fail::new(
            "--effort takes a level",
            "pass one of the model's reasoning effort levels",
        )
    })?;
    let given = ReasoningEffort::parse(&value).map_err(|error| {
        Fail::new(
            format!(
                "--effort {value} is not a reasoning level: {}",
                error.message()
            ),
            "pass a single level name, such as low, medium, or high",
        )
    })?;
    if let Some(existing) = effort
        && *existing != given
    {
        return Err(Fail::new(
            format!("conflicting reasoning efforts were given: {existing} and {given}"),
            "pass --effort or --thinking only once",
        ));
    }
    *effort = Some(given);
    Ok(())
}

/// Read `--worktree[=<name>]`. A name comes on `=` only: the word after the flag is
/// a task.
fn new_worktree(choice: &mut WorktreeChoice, parser: &mut lexopt::Parser) -> Result<(), Fail> {
    if *choice == WorktreeChoice::Off {
        return Err(worktree_conflict());
    }
    let name = match parser.optional_value() {
        Some(value) => Some(value.into_string().map_err(|_| {
            Fail::new(
                "the worktree name has to be text",
                "use lowercase letters, digits, ., _, and -",
            )
        })?),
        None => None,
    };
    *choice = WorktreeChoice::New(name);
    Ok(())
}

fn no_worktree(choice: &mut WorktreeChoice) -> Result<(), Fail> {
    if matches!(choice, WorktreeChoice::New(_)) {
        return Err(worktree_conflict());
    }
    *choice = WorktreeChoice::Off;
    Ok(())
}

/// Refuse a worktree for a session that cannot have a new one, and a base for none.
fn worktree_fits(
    resuming: bool,
    choice: &WorktreeChoice,
    based: bool,
    read_only: bool,
) -> Result<(), Fail> {
    let new = matches!(choice, WorktreeChoice::New(_));
    if resuming && new {
        return Err(Fail::new(
            "--worktree cannot be used with --resume",
            "a resumed session keeps the directory it was started in; drop --worktree",
        ));
    }
    if read_only && new {
        return Err(Fail::new(
            "--read-only cannot be used with --worktree",
            "a worktree is there to be written to; drop one of the two",
        ));
    }
    if based && !new {
        return Err(Fail::new(
            "--base needs --worktree",
            "it is the commit the new worktree starts at, as in --worktree --base main",
        ));
    }
    Ok(())
}

fn fork_fits(resuming: bool, fork: bool) -> Result<(), Fail> {
    if fork && !resuming {
        return Err(Fail::new(
            "--fork needs --resume",
            "it goes on in a copy of a stored session, as in -r <session> --fork",
        ));
    }
    Ok(())
}

/// Read the commit after `--base`, which git judges once there is a repository.
fn worktree_base(base: &mut Option<String>, parser: &mut lexopt::Parser) -> Result<(), Fail> {
    let hint = "pass a branch, a tag, or a commit, such as --base origin/main";
    let value = parser
        .value()
        .ok()
        .and_then(|value| value.into_string().ok())
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| Fail::new("--base takes a commit", hint))?;
    if base.replace(value).is_some() {
        return Err(Fail::new(
            "a worktree starts at one commit",
            "pass --base only once",
        ));
    }
    Ok(())
}

/// Read the definition's name after `--agent`.
fn agent_name(agent: &mut Option<String>, parser: &mut lexopt::Parser) -> Result<(), Fail> {
    let value = parser
        .value()?
        .into_string()
        .map_err(|_| Fail::new("--agent takes text", "use the name of an agent definition"))?;
    if agent.replace(value).is_some() {
        return Err(Fail::new(
            "a session follows one agent definition",
            "pass --agent only once",
        ));
    }
    Ok(())
}

/// Read the folder after `--plugin`.
fn plugin_folder(parser: &mut lexopt::Parser) -> Result<PathBuf, Fail> {
    parser.value().map(PathBuf::from).map_err(|_| {
        Fail::new(
            "--plugin takes a folder",
            "pass the folder of a plugin, such as --plugin ./my-plugin",
        )
    })
}

/// Read the file after `--attach`.
fn attached_file(parser: &mut lexopt::Parser) -> Result<PathBuf, Fail> {
    parser.value().map(PathBuf::from).map_err(|_| {
        Fail::new(
            "--attach takes a file",
            "pass the path of an image, a PDF, or a WAV or MP3 audio file, such as --attach shot.png",
        )
    })
}

/// Read the title after `--name`.
fn session_name(name: &mut Option<String>, parser: &mut lexopt::Parser) -> Result<(), Fail> {
    let hint = "give a name of one line, such as --name \"Login page\"";
    let value = parser
        .value()
        .ok()
        .and_then(|value| value.into_string().ok())
        .ok_or_else(|| Fail::new("--name takes a title", hint))?;
    chosen_title(&value).map_err(|refusal| Fail::new(refusal.to_string(), hint))?;
    if name.replace(value).is_some() {
        return Err(Fail::new("a session has one name", "pass --name only once"));
    }
    Ok(())
}

/// Read the command after `--allow` or `--deny`, spelled as `permissions.commands` has it.
fn command_glob(option: &str, parser: &mut lexopt::Parser) -> Result<String, Fail> {
    let hint = format!(
        "quote it as it is typed, such as {option} \"git push\", with * for any characters"
    );
    let value = parser
        .value()
        .ok()
        .and_then(|value| value.into_string().ok())
        .ok_or_else(|| Fail::new(format!("{option} takes a command"), hint.clone()))?;
    let glob = CommandGlob::parse(&value).map_err(|error| {
        Fail::new(
            format!("{option} {value:?} is not a command: {error}"),
            hint,
        )
    })?;
    Ok(glob.as_str().to_owned())
}

/// The refusal for asking for a worktree and for none in one run.
fn worktree_conflict() -> Fail {
    Fail::new(
        "--worktree and --no-worktree cannot be used together",
        "pass one of them",
    )
}

/// `servo session`, which is `ls` once anything follows it.
pub(crate) fn session(line: &mut Line<'_>) -> Result<Command, Fail> {
    if line.parser.raw_args()?.peek().is_none() {
        return Ok(Command::Session(SessionArgs::Browse));
    }
    let flags = [
        "all",
        "running",
        "archived",
        "unreadable",
        "json",
        "limit",
        "on",
    ];
    group(line, "ls", &flags)
}

pub(crate) fn session_ls(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut all = line.lead == Some("all");
    let mut running = line.lead == Some("running");
    let mut archived = line.lead == Some("archived");
    let mut unreadable = line.lead == Some("unreadable");
    let mut json = line.lead == Some("json");
    let (mut limit, mut on) = (None, None);
    if line.lead == Some("on") {
        machine_name(&mut on, line.parser)?;
    }
    if line.lead == Some("limit") {
        session_limit(&mut limit, line.parser)?;
    }
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('a') | Long("all") => all = true,
            Long("running") => running = true,
            Long("archived") => archived = true,
            Long("unreadable") => unreadable = true,
            Short('j') | Long("json") => json = true,
            Short('l') | Long("limit") => session_limit(&mut limit, line.parser)?,
            Long("on") => machine_name(&mut on, line.parser)?,
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::SessionLs)),
            other => return Err(other.unexpected().into()),
        }
    }
    if unreadable && (running || archived) {
        let other = if running { "--running" } else { "--archived" };
        return Err(Fail::new(
            format!("--unreadable and {other} cannot be used together"),
            "a session that cannot be read does not say what it is, so ask for one of them",
        ));
    }
    if let Some(machine) = on {
        if unreadable {
            return Err(Fail::new(
                "--unreadable cannot be used with --on",
                format!("run it there: ssh {machine} servo session ls --unreadable"),
            ));
        }
        // Every one is listed, since this terminal is in no folder there.
        return Ok(Command::Session(SessionArgs::LsThere {
            machine,
            running,
            archived,
            json,
            limit,
        }));
    }
    Ok(Command::Session(SessionArgs::Ls {
        all,
        running,
        archived,
        unreadable,
        json,
        limit,
    }))
}

/// `servo session search <text> [--here] [--since DATE] [--limit N] [--json]`.
pub(crate) fn session_search(line: &mut Line<'_>) -> Result<Command, Fail> {
    let parser = &mut *line.parser;
    let mut words: Vec<String> = Vec::new();
    let (mut here, mut json) = (false, false);
    let (mut since, mut limit) = (None, None);
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::SessionSearch)),
            Short('H') | Long("here") => here = true,
            Short('j') | Long("json") => json = true,
            Short('l') | Long("limit") => session_limit(&mut limit, parser)?,
            Short('D') | Long("since") => since_day(&mut since, parser)?,
            Value(value) => words.push(value.into_string().map_err(|_| {
                Fail::new(
                    "what to search for has to be text",
                    "see servo session search --help",
                )
            })?),
            other => return Err(other.unexpected().into()),
        }
    }
    let text = words.join(" ");
    if text.trim().is_empty() {
        return Err(Fail::new(
            "session search needs the words to look for",
            "such as servo session search token bucket",
        ));
    }
    Ok(Command::Session(SessionArgs::Search(SearchArgs {
        text,
        here,
        since,
        limit,
        json,
    })))
}

/// Read the day after `--since`, which is given once.
fn since_day(since: &mut Option<Day>, parser: &mut lexopt::Parser) -> Result<(), Fail> {
    let text = parser.value()?.into_string().unwrap_or_default();
    let day = Day::parse(&text).ok_or_else(|| {
        Fail::new(
            format!("--since {text} is not a date"),
            "write it as YYYY-MM-DD, such as --since 2026-12-18",
        )
    })?;
    if since.replace(day).is_some() {
        return Err(Fail::new(
            "--since was given twice",
            "pass the one day to count from",
        ));
    }
    Ok(())
}

/// Read the number after `--limit`, which is given once.
fn session_limit(limit: &mut Option<usize>, parser: &mut lexopt::Parser) -> Result<(), Fail> {
    const HINT: &str = "pass how many to list, such as --limit 10";
    let value = parser
        .value()
        .map_err(|_| Fail::new("--limit takes a number", HINT))?;
    let typed = value.to_string_lossy();
    let number = typed
        .parse()
        .ok()
        .filter(|number| *number > 0)
        .ok_or_else(|| {
            Fail::new(
                format!("--limit {typed} is not a whole number of at least 1"),
                HINT,
            )
        })?;
    if limit.replace(number).is_some() {
        return Err(Fail::new("--limit was given twice", "give it once"));
    }
    Ok(())
}

pub(crate) fn session_resume(line: &mut Line<'_>) -> Result<Command, Fail> {
    let parser = &mut *line.parser;
    let mut resume = None;
    let mut terminal = TerminalArgs::default();
    while let Some(arg) = parser.next()? {
        if let Some(option) = StartOption::of(&arg) {
            option.read(parser, &mut terminal)?;
            continue;
        }
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::SessionResume)),
            Value(value) => {
                if resume.is_some() {
                    return Err(Fail::new(
                        "session resume takes one session",
                        "give the id servo session ls prints, or quote the words of a title",
                    ));
                }
                resume = Some(named_session(value)?);
            }
            other => return Err(other.unexpected().into()),
        }
    }
    terminal.resume = Some(resume.unwrap_or(Reopen::Latest));
    terminal.check()?;
    Ok(Command::Session(SessionArgs::Resume(Box::new(terminal))))
}

/// An option that starts a session. Bare `servo` and `servo session resume` take each of
/// them, so that the two spellings of a resume are one operation, and `servo run` takes
/// those that need no terminal and no other machine.
#[derive(Clone, Copy, Debug)]
enum StartOption {
    Prompt,
    Permissions,
    Model,
    Effort,
    Worktree,
    NoWorktree,
    Base,
    Fork,
    Agent,
    Attach,
    ReadOnly,
    Simple,
    Plugin,
    Name,
    On,
}

impl StartOption {
    fn of(arg: &lexopt::Arg<'_>) -> Option<Self> {
        Some(match arg {
            Short('p') | Long("prompt") => Self::Prompt,
            Short('P') | Long("permissions") => Self::Permissions,
            Short('m') | Long("model") => Self::Model,
            Short('e') | Long("effort") | Long("thinking") => Self::Effort,
            Short('w') | Long("worktree") => Self::Worktree,
            Short('W') | Long("no-worktree") => Self::NoWorktree,
            Short('b') | Long("base") => Self::Base,
            Short('f') | Long("fork") => Self::Fork,
            Short('A') | Long("agent") => Self::Agent,
            Short('i') | Long("attach") => Self::Attach,
            Short('R') | Long("read-only") => Self::ReadOnly,
            Short('S') | Long("simple") => Self::Simple,
            Short('n') | Long("name") => Self::Name,
            Long("plugin") => Self::Plugin,
            Long("on") => Self::On,
            _ => return None,
        })
    }

    fn is_of_a_run(self) -> bool {
        !matches!(self, Self::Prompt | Self::On)
    }

    /// Take the option into `terminal`. For one that is about the session which opens,
    /// gives its name and how to write it.
    fn read(
        self,
        parser: &mut lexopt::Parser,
        terminal: &mut TerminalArgs,
    ) -> Result<Option<(&'static str, &'static str)>, Fail> {
        let named = match self {
            Self::Prompt => {
                first_prompt(&mut terminal.prompt, parser)?;
                return Ok(None);
            }
            Self::Name => {
                session_name(&mut terminal.name, parser)?;
                return Ok(None);
            }
            Self::On => {
                machine_name(&mut terminal.on, parser)?;
                return Ok(None);
            }
            Self::Permissions => {
                terminal.permissions = Some(permission_mode(parser)?);
                ("--permissions", "--permissions manual")
            }
            Self::Model => {
                terminal.model = Some(model_name(parser)?);
                ("--model", "--model <model>")
            }
            Self::Effort => {
                set_effort(&mut terminal.effort, parser)?;
                ("--effort", "--effort <level>")
            }
            Self::Worktree => {
                new_worktree(&mut terminal.worktree, parser)?;
                ("--worktree", "--worktree")
            }
            Self::NoWorktree => {
                no_worktree(&mut terminal.worktree)?;
                ("--no-worktree", "--no-worktree")
            }
            Self::Base => {
                worktree_base(&mut terminal.base, parser)?;
                ("--base", "--worktree --base <ref>")
            }
            Self::Fork => {
                terminal.fork = true;
                ("--fork", "-r --fork")
            }
            Self::Agent => {
                agent_name(&mut terminal.agent, parser)?;
                ("--agent", "--agent <name>")
            }
            Self::Attach => {
                terminal.attach.push(attached_file(parser)?);
                ("--attach", "--attach <path>")
            }
            Self::ReadOnly => {
                terminal.read_only = true;
                ("--read-only", "--read-only")
            }
            Self::Simple => {
                terminal.simple = true;
                ("--simple", "--simple")
            }
            Self::Plugin => {
                terminal.plugins.push(plugin_folder(parser)?);
                ("--plugin", "--plugin <folder>")
            }
        };
        Ok(Some(named))
    }
}

/// The line `--prompt` sends once the terminal is open.
fn first_prompt(prompt: &mut Option<String>, parser: &mut lexopt::Parser) -> Result<(), Fail> {
    if prompt.is_some() {
        return Err(Fail::new(
            "the terminal takes one first message",
            "pass --prompt only once",
        ));
    }
    *prompt = parser
        .value()
        .ok()
        .and_then(|value| value.into_string().ok())
        .filter(|text| !text.trim().is_empty());
    match prompt {
        Some(_) => Ok(()),
        None => Err(Fail::new(
            "--prompt takes the message to send",
            "quote it, as in servo -p \"fix the failing test\"",
        )),
    }
}

/// `servo session stop <id>... | --all`.
pub(crate) fn session_stop(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut ids = Vec::new();
    let mut all = false;
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Short('a') | Long("all") => all = true,
            Value(value) => ids.push(value.into_string().map_err(|_| {
                Fail::new(
                    "a session id has to be text",
                    "see servo session ls --running",
                )
            })?),
            other => return Err(other.unexpected().into()),
        }
    }
    if all && !ids.is_empty() {
        return Err(Fail::new(
            "--all stops every running session, so it takes no session id",
            "pass the ids or --all",
        ));
    }
    if !all && (ids.is_empty() || ids.iter().any(String::is_empty)) {
        return Err(Fail::new(
            "session stop needs the sessions to stop",
            "servo session ls --running prints their ids, and --all stops every one",
        ));
    }
    Ok(Command::Session(SessionArgs::Stop { ids, all }))
}

/// `servo session send <id> <message|-> [options]`.
pub(crate) fn session_send(line: &mut Line<'_>) -> Result<Command, Fail> {
    let parser = &mut *line.parser;
    let mut id = None;
    let mut message = None;
    let (mut steer, mut wait) = (false, false);
    let (mut attach, mut from) = (Vec::new(), None);
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::SessionSend)),
            Long("steer") => steer = true,
            Long("wait") => wait = true,
            Short('i') | Long("attach") => attach.push(attached_file(parser)?),
            Short('F') | Long("from") => set_from(&mut from, parser)?,
            Value(value) if id.is_none() => id = Some(session_id(value)?),
            Value(value) => {
                let text = value.into_string().map_err(|_| {
                    Fail::new(
                        "the message has to be text",
                        "pass it as UTF-8 text, or - to read it from stdin",
                    )
                })?;
                let given = match text.as_str() {
                    "-" => Task::Stdin,
                    _ => Task::Text(text),
                };
                if message.replace(given).is_some() {
                    return Err(Fail::new(
                        "send takes one message",
                        "quote a message of several words",
                    ));
                }
            }
            other => return Err(other.unexpected().into()),
        }
    }
    let (Some(id), Some(message)) = (id.filter(|id| !id.is_empty()), message) else {
        return Err(Fail::new(
            "session send needs a session and a message",
            "for example: servo session send 01HX \"now fix the tests\"",
        ));
    };
    Ok(Command::Session(SessionArgs::Send(SendArgs {
        id,
        message,
        steer,
        attach,
        from,
        wait,
    })))
}

/// `servo session wait <id> [options]`.
pub(crate) fn session_wait(line: &mut Line<'_>) -> Result<Command, Fail> {
    const SECONDS: &str = "pass a whole number of seconds, such as --timeout 600";
    let parser = &mut *line.parser;
    let mut id = None;
    let (mut timeout, mut progress, mut json) = (None, false, false);
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::SessionWait)),
            Short('t') | Long("timeout") => {
                let value = parser
                    .value()
                    .map_err(|_| Fail::new("--timeout takes a number of seconds", SECONDS))?;
                let typed = value.to_string_lossy();
                // `parse` would take a sign.
                let digits = typed.bytes().all(|byte| byte.is_ascii_digit());
                let seconds = typed.parse().ok().filter(|seconds| digits && *seconds > 0);
                let seconds = seconds.ok_or_else(|| {
                    let problem = format!("--timeout {typed} is not a number of at least 1");
                    Fail::new(problem, SECONDS)
                })?;
                timeout = Some(Duration::from_secs(seconds));
            }
            Long("progress") => progress = true,
            Short('j') | Long("json") => json = true,
            Value(value) if id.is_none() => id = Some(session_id(value)?),
            Value(_) => {
                return Err(Fail::new(
                    "wait takes one session",
                    "wait for each session with a command of its own",
                ));
            }
            other => return Err(other.unexpected().into()),
        }
    }
    let Some(id) = id.filter(|id| !id.is_empty()) else {
        return Err(Fail::new(
            "session wait needs a session",
            "servo session ls prints their ids",
        ));
    };
    Ok(Command::Session(SessionArgs::Wait(WaitArgs {
        id,
        timeout,
        progress,
        json,
    })))
}

/// `servo session fork <id> [--at <turn>] [--here] [--files turn|now]`.
pub(crate) fn session_fork(line: &mut Line<'_>) -> Result<Command, Fail> {
    let parser = &mut *line.parser;
    let mut id = None;
    let mut at = None;
    let mut here = false;
    let mut files = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::SessionFork)),
            Short('H') | Long("here") => here = true,
            Long("files") => {
                let value = parser.value()?;
                files = Some(value.to_str().and_then(ForkFiles::parse).ok_or_else(|| {
                    Fail::new(
                        format!("--files {} is not known", value.to_string_lossy()),
                        "use turn for the files as the turn left them, or now",
                    )
                })?);
            }
            Long("at") => {
                let value = parser.value()?;
                let turn = value
                    .to_str()
                    .and_then(|text| text.parse::<u32>().ok())
                    .filter(|turn| *turn > 0)
                    .ok_or_else(|| {
                        Fail::new(
                            format!("--at {} is not a turn", value.to_string_lossy()),
                            "turns are counted from 1, in the order they ran",
                        )
                    })?;
                at = Some(turn);
            }
            Value(value) => {
                if id.is_some() {
                    return Err(Fail::new(
                        "session fork takes one session id",
                        "the id is what servo session ls prints",
                    ));
                }
                id = Some(value.into_string().map_err(|_| {
                    Fail::new("a session id has to be text", "see servo session ls")
                })?);
            }
            other => return Err(other.unexpected().into()),
        }
    }
    let id = id.ok_or_else(|| {
        Fail::new(
            "session fork needs the session to copy",
            "the id is what servo session ls prints",
        )
    })?;
    if here && files == Some(ForkFiles::Turn) {
        return Err(Fail::new(
            "--files turn does not go with --here",
            "the fork would rewrite files that its source is using, so leave one of them out",
        ));
    }
    let opts = ForkOpts::new(id).with_here(here).with_files(files);
    Ok(Command::Session(SessionArgs::Fork(match at {
        Some(turn) => opts.at(turn),
        None => opts,
    })))
}

/// `servo session move <id> <dir>`.
pub(crate) fn session_move(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut id = None;
    let mut dir = None;
    let needs = "name the session and its new folder, such as servo session move 01MAN5 ~/code/app";
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Value(value) if id.is_none() => {
                id = Some(value.into_string().map_err(|_| {
                    Fail::new("a session id has to be text", "see servo session ls")
                })?);
            }
            Value(value) if dir.is_none() => dir = Some(PathBuf::from(value)),
            other => return Err(other.unexpected().into()),
        }
    }
    match (id, dir) {
        (Some(id), Some(dir)) if !id.is_empty() && !dir.as_os_str().is_empty() => {
            Ok(Command::Session(SessionArgs::Move { id, dir }))
        }
        _ => Err(Fail::new(
            "session move takes a session id and a folder",
            needs,
        )),
    }
}

/// `servo session keep <id> [--off]`.
pub(crate) fn session_keep(line: &mut Line<'_>) -> Result<Command, Fail> {
    let (mut id, mut off) = (None, false);
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Long("off") => off = true,
            Value(value) if id.is_none() => id = Some(session_id(value)?),
            other => return Err(other.unexpected().into()),
        }
    }
    match id {
        Some(id) if !id.is_empty() => Ok(Command::Session(SessionArgs::Keep { id, off })),
        _ => Err(Fail::new(
            "session keep takes a session id",
            "such as servo session keep 01MAN5; see servo session ls",
        )),
    }
}

/// `servo session export <id> [--out FILE] [--json] [--thinking]`.
pub(crate) fn session_export(line: &mut Line<'_>) -> Result<Command, Fail> {
    let (mut id, mut out) = (None, None);
    let (mut json, mut thinking) = (false, false);
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::SessionExport)),
            Short('j') | Long("json") => json = true,
            Long("thinking") => thinking = true,
            Short('o') | Long("out") => {
                let file = PathBuf::from(line.parser.value()?);
                if file.as_os_str().is_empty() || out.replace(file).is_some() {
                    return Err(Fail::new(
                        "--out takes the one file to write",
                        "such as --out session.md",
                    ));
                }
            }
            Value(value) if id.is_none() => id = Some(session_id(value)?),
            other => return Err(other.unexpected().into()),
        }
    }
    let id = id.filter(|id| !id.is_empty()).ok_or_else(|| {
        Fail::new(
            "session export takes the id of a session",
            "such as servo session export 01MAN5; see servo session ls",
        )
    })?;
    Ok(Command::Session(SessionArgs::Export(ExportArgs {
        id,
        out,
        json,
        thinking,
    })))
}

/// `servo session archive <id>...`.
pub(crate) fn session_archive(line: &mut Line<'_>) -> Result<Command, Fail> {
    archives(line, true)
}

/// `servo session unarchive <id>...`.
pub(crate) fn session_unarchive(line: &mut Line<'_>) -> Result<Command, Fail> {
    archives(line, false)
}

fn archives(line: &mut Line<'_>, archived: bool) -> Result<Command, Fail> {
    let mut ids = Vec::new();
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Value(value) => ids.push(session_id(value)?),
            other => return Err(other.unexpected().into()),
        }
    }
    if ids.is_empty() || ids.iter().any(String::is_empty) {
        let (verb, listing) = match archived {
            true => ("archive", "servo session ls"),
            false => ("unarchive", "servo session ls --archived"),
        };
        return Err(Fail::new(
            format!("session {verb} takes the ids of sessions"),
            format!("such as servo session {verb} 01MAN5; see {listing}"),
        ));
    }
    Ok(Command::Session(SessionArgs::Archive { ids, archived }))
}

/// `servo session rm <id>... [--yes]`.
pub(crate) fn session_rm(line: &mut Line<'_>) -> Result<Command, Fail> {
    let (mut ids, mut yes) = (Vec::new(), false);
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Short('y') | Long("yes") => yes = true,
            Value(value) => ids.push(session_id(value)?),
            other => return Err(other.unexpected().into()),
        }
    }
    if ids.is_empty() || ids.iter().any(String::is_empty) {
        return Err(Fail::new(
            "session rm takes the ids of sessions",
            "such as servo session rm 01MAN5; see servo session ls",
        ));
    }
    Ok(Command::Session(SessionArgs::Rm { ids, yes }))
}

/// `servo session rename <id> <name>...`.
///
/// The words after the id are the name, joined by one space, so a name does not
/// have to be quoted. A name that starts with a dash follows `--`.
/// `servo session take <id> [--yes | --undo]`.
pub(crate) fn session_take(line: &mut Line<'_>) -> Result<Command, Fail> {
    let parser = &mut *line.parser;
    let mut id = None;
    let mut how = TakeHow::Ask;
    while let Some(arg) = parser.next()? {
        let asked = match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::SessionTake)),
            Short('y') | Long("yes") => TakeHow::Yes,
            Long("undo") => TakeHow::Undo,
            Value(value) if id.is_none() => {
                id = Some(value.into_string().map_err(|_| {
                    Fail::new("a session id has to be text", "see servo session ls")
                })?);
                continue;
            }
            Value(_) => {
                return Err(Fail::new(
                    "session take takes one session id",
                    "the id is the one of the fork, as servo session ls prints it",
                ));
            }
            other => return Err(other.unexpected().into()),
        };
        if how != TakeHow::Ask && how != asked {
            return Err(Fail::new(
                "--yes and --undo cannot be combined",
                "--undo does not ask, so leave out --yes",
            ));
        }
        how = asked;
    }
    let id = id.ok_or_else(|| {
        Fail::new(
            "session take needs the fork to take from",
            "the id is what servo session ls prints",
        )
    })?;
    Ok(Command::Session(SessionArgs::Take { id, how }))
}

pub(crate) fn session_rename(line: &mut Line<'_>) -> Result<Command, Fail> {
    let parser = &mut *line.parser;
    let mut id = None;
    let mut words: Vec<String> = Vec::new();
    let mut current = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::SessionRename)),
            Long("current") => current = true,
            Value(value) => {
                let text = value.into_string().map_err(|_| {
                    Fail::new("a name has to be text", "see servo session rename --help")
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
    if current {
        // With `--current` there is no id: the first word, wherever the flag sat,
        // is the start of the name.
        let words: Vec<String> = id.into_iter().chain(words).collect();
        if words.is_empty() {
            return Err(Fail::new(
                "session rename needs a name",
                "servo session rename --current <name>",
            ));
        }
        return Ok(Command::Session(SessionArgs::RenameCurrent {
            name: words.join(" "),
        }));
    }
    let id = id.ok_or_else(|| {
        Fail::new(
            "session rename needs the session to rename",
            "the id is what servo session ls prints",
        )
    })?;
    if words.is_empty() {
        return Err(Fail::new(
            "session rename needs a name",
            "servo session rename <id> <name>",
        ));
    }
    Ok(Command::Session(SessionArgs::Rename {
        id,
        name: words.join(" "),
    }))
}

/// The `servo secret` forms that take a name.
#[derive(Clone, Copy)]
pub(crate) enum SecretSub {
    Set,
    Get,
    Rm,
}

pub(crate) fn secret_named(line: &mut Line<'_>, sub: SecretSub) -> Result<Command, Fail> {
    let (parser, topic) = (&mut *line.parser, line.verb.topic);
    let mut name = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(topic)),
            Value(value) => {
                if name.is_some() {
                    return Err(match sub {
                        SecretSub::Set => Fail::new(
                            "secret set takes one name",
                            "pass the value on stdin, not as an argument",
                        ),
                        SecretSub::Get | SecretSub::Rm => Fail::new(
                            "secret takes one name",
                            "names look like provider/openai; see servo secret --help",
                        ),
                    });
                }
                name = Some(value.into_string().map_err(|_| {
                    Fail::new("a secret name has to be text", "see servo secret --help")
                })?);
            }
            other => return Err(other.unexpected().into()),
        }
    }
    let Some(name) = name else {
        return Err(match sub {
            SecretSub::Set => Fail::new(
                "secret set needs a name",
                "give it the logical name, such as provider/openai",
            ),
            SecretSub::Get => Fail::new(
                "secret get needs a name",
                "give it the logical name, such as provider/openai",
            ),
            SecretSub::Rm => Fail::new(
                "secret rm needs a name",
                "give it the logical name, such as provider/openai",
            ),
        });
    };
    Ok(Command::Secret(match sub {
        SecretSub::Set => SecretArgs::Set { name },
        SecretSub::Get => SecretArgs::Get { name },
        SecretSub::Rm => SecretArgs::Rm { name },
    }))
}

/// A server name given as the one bare word of `servo mcp <sub>`.
fn mcp_name(slot: &mut Option<String>, value: OsString, sub: &str) -> Result<(), Fail> {
    let text = value
        .into_string()
        .map_err(|_| Fail::new("a server name has to be text", "see servo mcp ls"))?;
    if slot.replace(text).is_some() {
        return Err(Fail::new(
            format!("mcp {sub} takes one server name"),
            "pass one name from servo mcp ls",
        ));
    }
    Ok(())
}

fn mcp_needs_name(name: Option<String>, sub: &str) -> Result<String, Fail> {
    name.ok_or_else(|| {
        Fail::new(
            format!("mcp {sub} needs a server name"),
            "pass a name from servo mcp ls",
        )
    })
}

pub(crate) fn mcp_tools(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut name = None;
    let mut json = false;
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::McpTools)),
            Short('j') | Long("json") => json = true,
            Value(value) => mcp_name(&mut name, value, "tools")?,
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Mcp(McpArgs::Tools {
        name: mcp_needs_name(name, "tools")?,
        json,
    }))
}

/// `servo mcp login <name>` and `approve <name>`: one server name and no options.
pub(crate) fn mcp_named(
    line: &mut Line<'_>,
    command: fn(String) -> McpArgs,
) -> Result<Command, Fail> {
    let (sub, topic) = (line.verb.name, line.verb.topic);
    let mut name = None;
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(topic)),
            Value(value) => mcp_name(&mut name, value, sub)?,
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Mcp(command(mcp_needs_name(name, sub)?)))
}

pub(crate) fn mcp_rm(line: &mut Line<'_>) -> Result<Command, Fail> {
    let (name, scope) = match mcp_scoped(line)? {
        Some(asked) => asked,
        None => return Ok(Command::Help(line.verb.topic)),
    };
    Ok(Command::Mcp(McpArgs::Rm { name, scope }))
}

pub(crate) fn mcp_enable(line: &mut Line<'_>) -> Result<Command, Fail> {
    mcp_switch(line, false)
}

pub(crate) fn mcp_disable(line: &mut Line<'_>) -> Result<Command, Fail> {
    mcp_switch(line, true)
}

fn mcp_switch(line: &mut Line<'_>, disabled: bool) -> Result<Command, Fail> {
    let (name, scope) = match mcp_scoped(line)? {
        Some(asked) => asked,
        None => return Ok(Command::Help(line.verb.topic)),
    };
    Ok(Command::Mcp(McpArgs::Switch {
        name,
        scope,
        disabled,
    }))
}

/// `<name> [--scope user|project]`, or `None` when help was asked for.
fn mcp_scoped(line: &mut Line<'_>) -> Result<Option<(String, ConfigScope)>, Fail> {
    let sub = line.verb.name;
    let parser = &mut *line.parser;
    let mut name = None;
    let mut scope = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(None),
            Short('s') | Long("scope") => mcp_scope(&mut scope, parser, sub)?,
            Value(value) => mcp_name(&mut name, value, sub)?,
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Some((
        mcp_needs_name(name, sub)?,
        scope.unwrap_or(ConfigScope::User),
    )))
}

/// Read the value of `--scope`, which is given once.
fn mcp_scope(
    scope: &mut Option<ConfigScope>,
    parser: &mut lexopt::Parser,
    sub: &str,
) -> Result<(), Fail> {
    let value = parser.value()?.into_string().map_err(|_| {
        Fail::new(
            "--scope takes user or project",
            format!("see servo mcp {sub} --help"),
        )
    })?;
    let parsed = parse_scope(&value).map_err(mcp_fail)?;
    if scope.replace(parsed).is_some() {
        return Err(Fail::new("--scope was given twice", "give it once"));
    }
    Ok(())
}

/// `servo mcp add-json [<name>] <json|-> [--scope user|project]`: the last word is the
/// JSON, and one before it the name.
pub(crate) fn mcp_add_json(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut words = Vec::new();
    let mut scope = None;
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::McpAddJson)),
            Short('s') | Long("scope") => mcp_scope(&mut scope, line.parser, "add-json")?,
            Value(value) => words.push(value.into_string().map_err(|_| {
                Fail::new(
                    "a server's name and its JSON have to be text",
                    "see servo mcp add-json --help",
                )
            })?),
            other => return Err(other.unexpected().into()),
        }
    }
    let mut words = words.into_iter();
    let (name, json) = match (words.next(), words.next(), words.next()) {
        (Some(json), None, _) => (None, json),
        (Some(name), Some(json), None) => (Some(name), json),
        (None, ..) => {
            return Err(Fail::new(
                "mcp add-json needs the server's JSON",
                "pass it as one quoted word, or - to read it from standard input",
            ));
        }
        _ => {
            return Err(Fail::new(
                "mcp add-json takes a name and the server's JSON, and nothing after them",
                "quote the JSON whole, as in servo mcp add-json github '{ ... }'",
            ));
        }
    };
    Ok(Command::Mcp(McpArgs::AddJson {
        name,
        json,
        scope: scope.unwrap_or(ConfigScope::User),
    }))
}

/// The flag of `servo mcp add` that `letter` is short for. The letters are the ones
/// `claude mcp add` has, so that a line written for it means the same here.
fn mcp_add_flag(letter: char) -> Option<&'static str> {
    Some(match letter {
        'e' => "env",
        'H' => "header",
        's' => "scope",
        't' => "type",
        'u' => "url",
        _ => return None,
    })
}

/// `servo mcp add <name> [flags] [-- <command> [args...]]`.
///
/// The program after `--` is cut off before the flags are read, because `lexopt`
/// would swallow the `--` and hand the program's own flags back as options. What
/// each flag means, and what a request needs to be valid, is the plugin's
/// [`AddRequest`], which `/mcp add` reads the same way.
pub(crate) fn mcp_add(line: &mut Line<'_>) -> Result<Command, Fail> {
    let parser = &mut *line.parser;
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
            Short(letter) if mcp_add_flag(letter).is_some() => {
                let flag = mcp_add_flag(letter).unwrap_or_default().to_owned();
                let value = inner.value()?.into_string().map_err(|_| {
                    Fail::new(format!("--{flag} takes text"), "see servo mcp add --help")
                })?;
                given.push((flag, value));
            }
            Long(flag) if flag == "insecure" => {
                let flag = flag.to_owned();
                let value = match inner.optional_value() {
                    Some(value) => value.into_string().map_err(|_| {
                        Fail::new("--insecure takes true or false", "see servo mcp add --help")
                    })?,
                    None => "true".to_owned(),
                };
                given.push((flag.to_owned(), value));
            }
            Long(flag) => {
                let flag = flag.to_owned();
                let value = inner.value()?.into_string().map_err(|_| {
                    Fail::new(format!("--{flag} takes text"), "see servo mcp add --help")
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
                        "see servo mcp add --help",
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

pub(crate) fn doctor_args(line: &mut Line<'_>) -> Result<Command, Fail> {
    let parser = &mut *line.parser;
    let mut mode = DoctorArgs::Human;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::Doctor)),
            Short('j') | Long("json") => {
                if mode == DoctorArgs::Diagnostic {
                    return Err(Fail::new(
                        "--json and --diagnostic cannot be used together",
                        "choose one output format",
                    ));
                }
                mode = DoctorArgs::Json;
            }
            Short('d') | Long("diagnostic") => {
                if mode == DoctorArgs::Json {
                    return Err(Fail::new(
                        "--json and --diagnostic cannot be used together",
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

pub(crate) fn completions_args(line: &mut Line<'_>) -> Result<Command, Fail> {
    let hint = "write it as servo completions zsh, bash, or fish";
    let parser = &mut *line.parser;
    let named = match parser.next()? {
        None => return Err(Fail::new("completions needs a shell", hint)),
        Some(Short('h') | Long("help")) => return Ok(Command::Help(HelpTopic::Completions)),
        Some(Value(named)) => named,
        Some(other) => return Err(other.unexpected().into()),
    };
    let shell = named.to_str().and_then(Shell::parse).ok_or_else(|| {
        let named = named.to_string_lossy();
        Fail::new(format!("{named} is not a shell servo completes in"), hint)
    })?;
    // Taken whole: the words are another command line, flags and all.
    let mut rest = parser.raw_args()?;
    let args = match rest.next() {
        None => CompletionsArgs::Script(shell),
        Some(end) if end == "--" => CompletionsArgs::Answer {
            shell,
            words: rest.collect(),
        },
        Some(flag) if flag == "--help" || flag == "-h" => {
            return Ok(Command::Help(HelpTopic::Completions));
        }
        Some(extra) => {
            return Err(Fail::new(
                format!(
                    "completions takes one shell, but {} came after it",
                    extra.to_string_lossy()
                ),
                hint,
            ));
        }
    };
    Ok(Command::Completions(args))
}

pub(crate) fn docs_args(line: &mut Line<'_>) -> Result<Command, Fail> {
    let parser = &mut *line.parser;
    let mut named = None;
    while let Some(arg) = parser.next()? {
        let asked = match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::Docs)),
            Short('g') | Long("grep") => DocsArgs::Grep(docs_text(parser.value()?)?),
            Value(value) => DocsArgs::Page(docs_text(value)?),
            other => return Err(other.unexpected().into()),
        };
        if named.replace(asked).is_some() {
            return Err(Fail::new(
                "servo docs takes one page or one --grep",
                "quote a search of several words; see servo docs --help",
            ));
        }
    }
    Ok(Command::Docs(named.unwrap_or(DocsArgs::List)))
}

fn docs_text(value: std::ffi::OsString) -> Result<String, Fail> {
    value
        .into_string()
        .ok()
        .filter(|text| !text.is_empty())
        .ok_or_else(|| Fail::new("servo docs needs text", "see servo docs --help"))
}

/// The words and options of `servo memory show`, `search`, or `rm`.
struct MemoryLine {
    words: Vec<String>,
    everywhere: bool,
    json: bool,
}

/// `None` when help was asked for. `scoped` is whether it takes `--everywhere`.
fn memory_line(line: &mut Line<'_>, scoped: bool) -> Result<Option<MemoryLine>, Fail> {
    let (mut words, mut everywhere, mut json) = (Vec::new(), false, false);
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(None),
            Long("everywhere") if scoped => everywhere = true,
            Short('j') | Long("json") => json = true,
            Value(value) => words.push(
                value
                    .into_string()
                    .map_err(|_| Fail::new("servo memory needs text", "see servo memory --help"))?,
            ),
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Some(MemoryLine {
        words,
        everywhere,
        json,
    }))
}

/// `servo memory show` or `rm`, which are about one memory.
pub(crate) fn memory_named(
    line: &mut Line<'_>,
    of: fn(String, bool, bool) -> MemoryArgs,
) -> Result<Command, Fail> {
    let topic = line.verb.topic;
    let Some(read) = memory_line(line, true)? else {
        return Ok(Command::Help(topic));
    };
    match <[String; 1]>::try_from(read.words) {
        Ok([name]) => Ok(Command::Memory(of(name, read.everywhere, read.json))),
        Err(_) => Err(Fail::new(
            format!("memory {} takes the name of one memory", line.verb.name),
            "servo memory ls lists them",
        )),
    }
}

pub(crate) fn memory_search(line: &mut Line<'_>) -> Result<Command, Fail> {
    let Some(read) = memory_line(line, false)? else {
        return Ok(Command::Help(HelpTopic::MemorySearch));
    };
    let text = read.words.join(" ");
    if text.trim().is_empty() {
        return Err(Fail::new(
            "memory search needs text to look for",
            "servo memory ls lists all of them",
        ));
    }
    Ok(Command::Memory(MemoryArgs::Search {
        text,
        json: read.json,
    }))
}

pub(crate) fn skill_load(line: &mut Line<'_>) -> Result<Command, Fail> {
    let parser = &mut *line.parser;
    let mut name = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::SkillLoad)),
            Value(value) => {
                let text = value.into_string().map_err(|_| {
                    Fail::new("a skill name has to be text", "see servo skill --help")
                })?;
                if name.replace(text).is_some() {
                    return Err(Fail::new(
                        "only one skill name is accepted",
                        "pass one name from servo skill ls",
                    ));
                }
            }
            other => return Err(other.unexpected().into()),
        }
    }
    let Some(name) = name else {
        return Err(Fail::new(
            "skill load needs a skill name",
            "pass a name from servo skill ls",
        ));
    };
    Ok(Command::Skill(SkillArgs::Load { name }))
}

pub(crate) fn workflow_ls(line: &mut Line<'_>) -> Result<Command, Fail> {
    json_only(line, |json| {
        let ask = Ask::List;
        Command::Workflow(WorkflowArgs { ask, json })
    })
}

pub(crate) fn workflow_show(line: &mut Line<'_>) -> Result<Command, Fail> {
    workflow_named(line, HelpTopic::WorkflowShow, "show", Ask::Show)
}

pub(crate) fn workflow_check(line: &mut Line<'_>) -> Result<Command, Fail> {
    workflow_named(line, HelpTopic::WorkflowCheck, "check", Ask::Check)
}

/// `servo workflow setup <name>`: a run that is not saved and only prepares the workflow.
pub(crate) fn workflow_setup(line: &mut Line<'_>) -> Result<Command, Fail> {
    const HINT: &str = "pass one name from servo workflow ls";
    let mut name = None;
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::WorkflowSetup)),
            Value(value) => {
                let text = value
                    .into_string()
                    .map_err(|_| Fail::new("a workflow name has to be text", HINT))?;
                if name.replace(text).is_some() {
                    return Err(Fail::new("only one workflow name is accepted", HINT));
                }
            }
            other => return Err(other.unexpected().into()),
        }
    }
    let name = name.ok_or_else(|| Fail::new("workflow setup needs a workflow name", HINT))?;
    Ok(Command::Run(Box::new(RunArgs {
        workflow: Some(name),
        sets_up: true,
        no_session: true,
        worktree: WorktreeChoice::Off,
        ..RunArgs::nothing()
    })))
}

fn workflow_named(
    line: &mut Line<'_>,
    topic: HelpTopic,
    verb: &str,
    ask: fn(String) -> Ask,
) -> Result<Command, Fail> {
    const HINT: &str = "pass one name from servo workflow ls";
    let parser = &mut *line.parser;
    let (mut name, mut json) = (None, false);
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(topic)),
            Short('j') | Long("json") => json = true,
            Value(value) => {
                let text = value
                    .into_string()
                    .map_err(|_| Fail::new("a workflow name has to be text", HINT))?;
                if name.replace(text).is_some() {
                    return Err(Fail::new("only one workflow name is accepted", HINT));
                }
            }
            other => return Err(other.unexpected().into()),
        }
    }
    let name =
        name.ok_or_else(|| Fail::new(format!("workflow {verb} needs a workflow name"), HINT))?;
    let ask = ask(name);
    Ok(Command::Workflow(WorkflowArgs { ask, json }))
}

/// `servo usage [--session <id>] [--since <date>] [--json]`.
pub(crate) fn usage_args(line: &mut Line<'_>) -> Result<Command, Fail> {
    let parser = &mut *line.parser;
    let mut args = UsageArgs {
        session: None,
        here: false,
        since: None,
        json: false,
    };
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(HelpTopic::Usage)),
            Short('j') | Long("json") => args.json = true,
            Short('H') | Long("here") => args.here = true,
            Short('s') | Long("session") => {
                let id = parser.value()?.into_string().map_err(|_| {
                    Fail::new("a session id has to be text", "see servo session ls")
                })?;
                if args.session.replace(id).is_some() {
                    return Err(Fail::new(
                        "--session was given twice",
                        "report on one session, or leave it out for all of them",
                    ));
                }
            }
            Short('D') | Long("since") => since_day(&mut args.since, parser)?,
            Value(_) => {
                return Err(Fail::new(
                    "usage takes no arguments",
                    "name one session with --session <id>; see servo usage --help",
                ));
            }
            other => return Err(other.unexpected().into()),
        }
    }
    if args.here && args.session.is_some() {
        return Err(Fail::new(
            "--here reports on a project, and --session on one session",
            "pass one of them",
        ));
    }
    Ok(Command::Usage(args))
}

/// `servo plugin enable <name>` and `disable <name>`.
pub(crate) fn plugin_named(
    line: &mut Line<'_>,
    command: fn(String, bool) -> PluginArgs,
) -> Result<Command, Fail> {
    let (parser, verb, topic) = (&mut *line.parser, line.verb.name, line.verb.topic);
    let mut name = None;
    let mut json = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(topic)),
            Short('j') | Long("json") => json = true,
            Value(value) => {
                let text = value.into_string().map_err(|_| {
                    Fail::new("a plugin name has to be text", "see servo plugin --help")
                })?;
                if name.replace(text).is_some() {
                    return Err(Fail::new(
                        "only one plugin name is accepted",
                        "pass one plugin id from servo plugin ls",
                    ));
                }
            }
            other => return Err(other.unexpected().into()),
        }
    }
    let Some(name) = name else {
        return Err(Fail::new(
            format!("plugin {verb} needs a plugin name"),
            "pass a plugin id from servo plugin ls",
        ));
    };
    Ok(Command::Plugin(command(name, json)))
}

/// `servo plugin add <source> [<name>]`.
pub(crate) fn plugin_add(line: &mut Line<'_>) -> Result<Command, Fail> {
    let (parser, topic) = (&mut *line.parser, line.verb.topic);
    let mut words = Vec::new();
    let (mut yes, mut install_packages) = (false, false);
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(topic)),
            Short('y') | Long("yes") => yes = true,
            Long("install-packages") => install_packages = true,
            Value(value) => words.push(value.into_string().map_err(|_| {
                Fail::new("a source has to be text", "see servo plugin add --help")
            })?),
            other => return Err(other.unexpected().into()),
        }
    }
    let mut words = words.into_iter();
    let (source, name) = match (words.next(), words.next(), words.next()) {
        (Some(source), name, None) => (source, name),
        (None, ..) => {
            return Err(Fail::new(
                "plugin add needs to know where the plugin is",
                "pass the address of a repository, owner/repository on GitHub, or a folder",
            ));
        }
        (Some(_), ..) => {
            return Err(Fail::new(
                "plugin add takes a source and one name",
                "see servo plugin add --help",
            ));
        }
    };
    Ok(Command::Plugin(PluginArgs::Add(AddPackage {
        source,
        name,
        yes,
        install_packages,
    })))
}

/// `servo plugin new <name>`.
pub(crate) fn plugin_new(line: &mut Line<'_>) -> Result<Command, Fail> {
    let (mut name, mut language) = (None, None);
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Long("python") if language.is_none() => language = Some(PluginLanguage::Python),
            Long("rust") if language.is_none() => language = Some(PluginLanguage::Rust),
            Value(value) if name.is_none() => name = Some(value.to_string_lossy().into_owned()),
            other => return Err(other.unexpected().into()),
        }
    }
    let name = name.ok_or_else(|| {
        Fail::new(
            "plugin new needs a name",
            "such as servo plugin new deploys",
        )
    })?;
    let language = language.unwrap_or_default();
    Ok(Command::Plugin(PluginArgs::New { name, language }))
}

/// `servo plugin check <folder>`.
pub(crate) fn plugin_check(line: &mut Line<'_>) -> Result<Command, Fail> {
    let (mut folder, mut write) = (None, false);
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Long("write") => write = true,
            Value(value) if folder.is_none() => folder = Some(PathBuf::from(value)),
            other => return Err(other.unexpected().into()),
        }
    }
    let folder = folder.ok_or_else(|| {
        Fail::new(
            "plugin check needs the folder of a plugin",
            "such as servo plugin check ./deploys",
        )
    })?;
    Ok(Command::Plugin(PluginArgs::Check { folder, write }))
}

/// `servo plugin update [<name>]`.
pub(crate) fn plugin_update(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut asked = UpdatePackages::default();
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Long("latest") => asked.latest = true,
            Short('y') | Long("yes") => asked.yes = true,
            Long("install-packages") => asked.install_packages = true,
            Value(value) => {
                let text = value.into_string().map_err(|_| {
                    Fail::new(
                        "a plugin name has to be text",
                        "see servo plugin update --help",
                    )
                })?;
                if asked.name.replace(text).is_some() {
                    return Err(Fail::new(
                        "only one plugin name is accepted",
                        "pass one Agent Plugin from servo plugin ls, or none for all of them",
                    ));
                }
            }
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Plugin(PluginArgs::Update(asked)))
}

/// `servo plugin rm <name>`.
pub(crate) fn plugin_rm(line: &mut Line<'_>) -> Result<Command, Fail> {
    let (parser, topic) = (&mut *line.parser, line.verb.topic);
    let mut name = None;
    let mut yes = false;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(topic)),
            Short('y') | Long("yes") => yes = true,
            Value(value) => {
                let text = value.into_string().map_err(|_| {
                    Fail::new("a plugin name has to be text", "see servo plugin rm --help")
                })?;
                if name.replace(text).is_some() {
                    return Err(Fail::new(
                        "only one plugin name is accepted",
                        "pass one Agent Plugin from servo plugin ls",
                    ));
                }
            }
            other => return Err(other.unexpected().into()),
        }
    }
    let name = name.ok_or_else(|| {
        Fail::new(
            "plugin rm needs a plugin name",
            "pass an Agent Plugin from servo plugin ls",
        )
    })?;
    Ok(Command::Plugin(PluginArgs::Rm { name, yes }))
}

/// `servo config ls`, whose flags may also stand on bare `servo config`.
pub(crate) fn config_ls(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut json = line.lead == Some("json");
    let mut resolved = line.lead == Some("resolved");
    while let Some(arg) = line.parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(line.verb.topic)),
            Short('j') | Long("json") => json = true,
            Long("resolved") => resolved = true,
            other => return Err(other.unexpected().into()),
        }
    }
    Ok(Command::Config(ConfigArgs::List { json, resolved }))
}

pub(crate) fn config_get(line: &mut Line<'_>) -> Result<Command, Fail> {
    let mut resolved = false;
    config_key(line, Some(&mut resolved), |key| ConfigArgs::Get {
        key,
        resolved: false,
    })
    .map(|command| match command {
        Command::Config(ConfigArgs::Get { key, .. }) => {
            Command::Config(ConfigArgs::Get { key, resolved })
        }
        other => other,
    })
}

pub(crate) fn config_unset(line: &mut Line<'_>) -> Result<Command, Fail> {
    config_key(line, None, |key| ConfigArgs::Unset { key })
}

/// The one key `config get` and `config unset` take.
fn config_key(
    line: &mut Line<'_>,
    mut resolved: Option<&mut bool>,
    command: fn(String) -> ConfigArgs,
) -> Result<Command, Fail> {
    let (parser, verb, topic) = (&mut *line.parser, line.verb.name, line.verb.topic);
    let mut key = None;
    while let Some(arg) = parser.next()? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help(topic)),
            Value(value) => {
                let text = value
                    .into_string()
                    .map_err(|_| Fail::new("a key has to be text", "see servo config --help"))?;
                if key.replace(text).is_some() {
                    return Err(Fail::new(
                        format!("config {verb} takes one key"),
                        "quote a key segment that holds a space",
                    ));
                }
            }
            Long("resolved") if resolved.is_some() => {
                if let Some(resolved) = &mut resolved {
                    **resolved = true;
                }
            }
            other => return Err(other.unexpected().into()),
        }
    }
    let key = key.ok_or_else(|| {
        Fail::new(
            format!("config {verb} needs a key"),
            "name one, such as tui.bash_verbosity",
        )
    })?;
    Ok(Command::Config(command(key)))
}

pub(crate) fn config_set(line: &mut Line<'_>) -> Result<Command, Fail> {
    let parser = &mut *line.parser;
    let text = |value: OsString| {
        value.into_string().map_err(|_| {
            Fail::new(
                "a key and a value have to be text",
                "see servo config set --help",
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
                        "config set takes one value, but {} came after it",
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
            "config set needs a key and a value",
            "such as servo config set tui.bash_verbosity output",
        ),
        Some(key) => Fail::new(
            format!("config set {key} needs a value"),
            "pass the value after the key; servo config unset removes a key",
        ),
    })
}

/// What `servo session inspect` can show: the flag, and its sub-commands.
fn inspect_subjects() -> String {
    let named: Vec<String> = std::iter::once("--system-prompt")
        .chain(verbs::children(HelpTopic::SessionInspect).map(|verb| verb.name))
        .map(|name| name.to_string())
        .collect();
    format!("the subjects are {}", verbs::series(&named, "and"))
}

pub(crate) fn session_inspect(line: &mut Line<'_>) -> Result<Command, Fail> {
    let parser = &mut *line.parser;
    let Some(arg) = parser.next()? else {
        return Err(Fail::new(
            "session inspect needs a subject",
            format!("{}; see servo session inspect --help", inspect_subjects()),
        ));
    };
    match arg {
        Short('h') | Long("help") => Ok(Command::Help(HelpTopic::SessionInspect)),
        Long("system-prompt") => {
            let mut json = false;
            while let Some(arg) = parser.next()? {
                match arg {
                    Short('j') | Long("json") => json = true,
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
                .map_err(|_| Fail::new("an inspect subject has to be text", "try request"))?;
            let Some(verb) = verbs::resolve(HelpTopic::SessionInspect, &subject) else {
                return Err(Fail::new(
                    format!("session inspect {subject} is not a subject"),
                    inspect_subjects(),
                ));
            };
            line.run(verb)
        }
        other => Err(other.unexpected().into()),
    }
}

/// `session inspect request|response <id> <seq>`.
pub(crate) fn inspect_event(line: &mut Line<'_>) -> Result<Command, Fail> {
    let (parser, subject, topic) = (&mut *line.parser, line.verb.name, line.verb.topic);
    let response = topic == HelpTopic::SessionInspectResponse;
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
                    "see servo session inspect --help",
                )
            })?),
            Short('j') | Long("json") if response => json = true,
            Short('h') | Long("help") => return Ok(Command::Help(topic)),
            other => return Err(other.unexpected().into()),
        }
    }
    let [session, seq] = <[String; 2]>::try_from(positionals).map_err(|_| {
        Fail::new(
            format!("session inspect {subject} takes a session and a seq"),
            "both come from servo session ls --json",
        )
    })?;
    let seq = seq.parse().map_err(|_| {
        Fail::new(
            format!("{seq} is not an event number"),
            format!("it is the seq of a {event} event"),
        )
    })?;
    let inspect = if response {
        InspectArgs::Response { session, seq, json }
    } else {
        InspectArgs::Request { session, seq }
    };
    Ok(Command::Session(SessionArgs::Inspect(inspect)))
}

/// The help text for one command, written rather than generated.
///
/// Help is progressive disclosure: [`HelpTopic::Root`] is the index a model can
/// afford to read at any time, so it carries the command list and nothing else,
/// and a command's options are paid for only when its own `--help` is asked for.
/// Both are product surface, so every line is written out here and reviewed.
pub(crate) fn help(topic: HelpTopic, access: Access) -> String {
    let text = verbs::page(topic).map_or("", |verb| verb.help);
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
                HelpTopic::Root => without_options(&text, &ROOT_FOR_A_PERSON)
                    .replace("List, enable, or disable plugins", "List plugins")
                    .replace("List or remove git worktrees", "List git worktrees")
                    .replace(
                        "List, add, or remove MCP servers, or log in to one",
                        "List MCP servers and their tools",
                    ),
                HelpTopic::Run => without_workflow(&without_options(&text, &RUN_FOR_A_PERSON)),
                HelpTopic::Session | HelpTopic::SessionLs => without_options(&text, &["--on"]),
                _ => text,
            }
        }
    }
}

/// `servo run --help` without the usage line and the sentence about `--workflow`, which are
/// no option rows.
fn without_workflow(page: &str) -> String {
    page.replace(
        "       servo run --workflow <name> [--input <name=value>]... [options]\n",
        "",
    )
    .replace(
        "Run one task or one workflow headlessly",
        "Run one task headlessly",
    )
    .replace(
        " With --workflow it is also 1 when the\nworkflow did not finish, whatever the answer \
         says, and 4 when a limit held it up.",
        "",
    )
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

/// The options of bare `servo` that only a person can use.
const ROOT_FOR_A_PERSON: [&str; 19] = [
    "-p",
    "-s",
    "-c",
    "--cwd",
    "--on",
    "-r",
    "-m",
    "--permissions",
    "--effort",
    "--worktree",
    "--no-worktree",
    "--base",
    "--fork",
    "--agent",
    "--attach",
    "--name",
    "--read-only",
    "--simple",
    "--plugin",
];

/// The options of `servo run` that only a person can use.
const RUN_FOR_A_PERSON: [&str; 12] = [
    "--cwd",
    "--workflow",
    "--input",
    "--worktree",
    "--no-worktree",
    "--base",
    "--fork",
    "--simple",
    "--plugin",
    "--trust",
    "--allow",
    "--detach",
];

/// The spellings of the option that a line of a help page begins: `-m` and `--model`.
fn option_names(line: &str) -> impl Iterator<Item = &str> {
    let mut more = true;
    line.split_whitespace().map_while(move |word| {
        let named = more && word.starts_with('-');
        more = word.ends_with(',');
        named.then(|| word.trim_end_matches(',').split(['[', '=']).next())?
    })
}

/// Where a help page puts an option that has no short form.
const LONG_ONLY_INDENT: usize = 6;

/// A help page with the options that begin with one of `flags` removed, along
/// with the lines that continue their descriptions.
///
/// A description that wraps continues on lines indented deeper than its flag, so
/// a filter by line prefix alone would leave the wrapped half behind. A flag with no
/// short form is indented past one that has it, and starts an option of its own.
fn without_options(text: &str, flags: &[&str]) -> String {
    let mut kept = String::with_capacity(text.len());
    let mut dropping: Option<usize> = None;
    for line in text.lines() {
        let indent = line.len() - line.trim_start().len();
        if let Some(depth) = dropping {
            let option = indent <= LONG_ONLY_INDENT && line.trim_start().starts_with('-');
            if indent > depth && !line.trim().is_empty() && !option {
                continue;
            }
            dropping = None;
        }
        if option_names(line).any(|name| flags.contains(&name)) {
            dropping = Some(indent);
            continue;
        }
        kept.push_str(line);
        kept.push('\n');
    }
    kept
}

pub(crate) const ROOT_HELP: &str = "\
Usage: servo [options] [command]

Commands:
  (none)                 Start an interactive session in the terminal
  run <task|->           Run one task headlessly and exit
  session <cmd>          List, resume, fork, or inspect a session
  skill <cmd>            List the skills a session here can load, or print one
  workflow <cmd>         List, show, or check the workflows a session here can start
  memory <cmd>           List, read, search, or remove what Servo remembers
  mcp <cmd>              List, add, or remove MCP servers, or log in to one
  usage [options]        Report the tokens and cost stored sessions used
  storage [options]      Show what stored sessions take on disk, or free some of it
  permissions <cmd>      Say what would decide a command here
  provider <cmd>         Add, list, check, and remove model providers
  plugin <cmd>           List, enable, or disable plugins
  sandbox <cmd>          Show how commands would be confined
  trust <cmd>            Show, grant, or revoke trust for this project root
  automation <cmd>       List, write, or change the tasks that start by themselves
  worktree <cmd>         List or remove git worktrees
  github <cmd>           Sign in to GitHub, or out, or see who is
  secret <cmd>           Store, list, and remove secrets from the OS keychain
  config <cmd>           Read or change the user config file
  voice <cmd>            Remove the model that voice input downloaded
  doctor [options]       Diagnose the installation and environment
  docs [page]            Read or search the manual built into servo
  completions <shell>    Print a completion script for zsh, bash, or fish
  acp                    Run Servo inside an editor, such as Zed or a JetBrains IDE
  import [<tool>]        Copy your setup from Claude Code, Codex, and other tools
  update [options]       Install the newest version of Servo
  uninstall [options]    Remove Servo from this computer
  help [command]         Show this text, or one command's

Options:
  -c <key>=<value>       Set a config key for this run only; repeatable
      --cwd <dir>        Run as if servo had been started in this folder; also
                         accepted after `run`
      --on <machine>     With no command: open a session on another machine, over
                         SSH. Servo has to be installed there. Add `-r` for a
                         stored session, or `--cwd` with a folder there for a new
                         one
  -r, --resume [<session>]
                         With no command: open a stored session in the terminal,
                         by its id or words from its title. Without either, one
                         that is running in this repository, or the latest one a
                         person started in this checkout
  -s, --sessions         With no command: open the list of sessions, of which the
                         running ones are from every project. Of the other options
                         only `--cwd` goes with it
  -p, --prompt <text>    With no command: open the terminal and send this as if
                         typed there, so /name and !command work
  -P, --permissions <mode>
                         With no command: start the session in permission mode
                         `all`, `auto`, or `manual`
  -m, --model <model>    With no command: work on this model, as provider/model or
                         just model
  -e, --effort <level>   With no command: work at this reasoning level, one the
                         model supports; --thinking is the same
  -w, --worktree[=<name>]
                         With no command: work in a new git worktree on branch
                         `<prefix>/<name>`, which is random without a name
  -W, --no-worktree      With no command: work in this directory even when
                         worktree.auto is on
  -b, --base <ref>       With --worktree: start the branch at this branch, tag, or
                         commit, which git has to know here already, in place of
                         HEAD
  -f, --fork             With -r: go on in a copy of the session, up to its last
                         finished turn, in a git worktree of its own
  -A, --agent <name>     With no command: work as an agent definition, as `run`
                         does
  -i, --attach <path>    With no command: put a file in the prompt field, to send
                         with your message; repeatable
  -n, --name <title>     With no command: name the new session
  -R, --read-only        With no command: let no command write to the project, and
                         keep it so in a resume. Warns where the sandbox cannot
                         enforce it, such as on Linux
  -S, --simple           With no command: start without skills, hooks, MCP servers,
                         instruction files, and agents, to see whether one of them
                         is the cause of a problem
      --plugin <folder>  With no command: add the plugin in this folder to the
                         session. Its program runs outside the sandbox;
                         repeatable
  -h, --help             Show this text, or the one for a command
  -V, --version          Print the version and the build target

Run `servo <command> --help` for its arguments, options, and output.
";

pub(crate) const DOCS_HELP: &str = "\
Usage: servo docs [<page>]
       servo docs --grep <text>

Read the manual built into this servo, which needs no network and describes this
version. With no argument, list the pages.

Arguments:
  <page>         A page as the list names it (use/sessions), its address on the
                 site (/docs/use/sessions/), or its last part when only one page
                 has it

Options:
  -g, --grep <text>  Print the lines of any page that hold the text, ignoring case,
                     as page:line: words; at most 100 lines

A page or a search that finds nothing exits 1.
";

pub(crate) const RPC_HELP: &str = "\
Usage: servo rpc [--plugin <folder>]...

Serve one app: it writes JSON-RPC 2.0 messages to standard input, one on each
line, and reads the answers and events from standard output. With them it lists
sessions, opens, drives, and stops them. Each session runs in a process of its
own, and goes on when the app leaves it.

This is for Servo's own apps, not for use by hand. The protocol can change with
any version. In a script, use `servo run` and `servo session send`.

Options:
      --plugin <folder>  Add the plugin in this folder to the sessions that start here;
                         repeatable

Exits 2 when the app sends something that is not JSON-RPC.
";

pub(crate) const ACP_HELP: &str = "\
Usage: servo acp [options]

Run Servo as an agent inside an editor that speaks the Agent Client Protocol,
such as Zed or a JetBrains IDE. The editor starts this command itself: it is
named in the editor's settings. `servo docs use/editors` says how.

Each conversation is a session like any other. It goes on when the editor quits,
and `servo session resume` opens it in the terminal.

Options:
      --setup            Choose a provider and sign in, then end. An editor offers
                         this when there is none

Exits 2 when the editor sends something that is not JSON-RPC.
";

pub(crate) const APP_HELP: &str = "\
Usage: servo app

Open the Servo app for macOS on the current folder, with a new session there. When
the app runs already, its window comes to the front.

Exits 2 when the app is not on this computer.
";

pub(crate) const WEB_HELP: &str = "\
Usage: servo web [options]
       servo web password [--remove]
       servo web status [--json]
       servo web forget <browser> | --all

Show Servo in a browser on this computer, until Ctrl+C. It prints a link that signs
one browser in, once, within 5 minutes. After that the browser is known, and
http://localhost:5470 is enough. Sessions go on when this ends.

While it runs, `servo web` in another terminal prints a new link.

It listens on this computer only. Whoever is signed in can run commands as you.

Commands:
  password           Set a password that is asked for on top of the link
  status             Say where it runs, and which browsers are signed in
  forget             Sign a browser out, and those that it let in

Options:
      --port <N>         Listen on this port instead of 5470. A browser signs in for
                         one port. 0 takes any free one
      --plugin <folder>  Add the plugin in this folder to the sessions that start here;
                         repeatable

Exits 1 when the port is taken.
";

pub(crate) const WEB_PASSWORD_HELP: &str = "\
Usage: servo web password [--remove]

Set an access password for the web interface, of at least 8 characters. A browser
gives it after its link, and again when it was away for 12 hours. After 5 wrong ones
in a row it is signed out and needs a new link. Browsers that are signed in are asked
for it at once.

It is typed here and does not show. Without a terminal it is read from stdin. Run this
again to set another one, also when you forgot it.

Options:
      --remove           Ask for no password. A new browser still needs a link
";

pub(crate) const WEB_STATUS_HELP: &str = "\
Usage: servo web status [--json]

Say where the web interface runs, whether an access password is set, and which
browsers are signed in.

Options:
  -j, --json             Print it as JSON

Exits 1 when the web interface is not running.
";

pub(crate) const WEB_FORGET_HELP: &str = "\
Usage: servo web forget <browser> | --all

Sign out a browser, by its name or ID from `servo web status`, together with those
that it let in. Its open pages end at once. What it told Servo to do is not undone.

Options:
      --all              Sign out every browser
";

pub(crate) const COMPLETIONS_HELP: &str = "\
Usage: servo completions <shell>
       servo completions <shell> -- <word>...

Print a script that completes servo's commands, flags, and stored names, such as
session ids, in your shell. Load it from the shell's config file:

  zsh     eval \"$(servo completions zsh)\"      in ~/.zshrc
  bash    eval \"$(servo completions bash)\"     in ~/.bashrc
  fish    servo completions fish | source      in ~/.config/fish/config.fish

Arguments:
  <shell>    zsh, bash, or fish
  <word>     What was typed after `servo`. Prints what can complete the last word,
             which is how the script asks

The script asks the installed servo each time, so an update needs no new script. No
answer uses the network, opens the keychain, or reads the config of a project you
do not trust.
";

pub(crate) const USAGE_HELP: &str = "\
Usage: servo usage [options]

Report the turns, requests, tokens, and cost that stored sessions recorded. It
reads the sessions' own logs and contacts no provider.

Options:
  -s, --session <id>   One session, by a unique prefix of its id. Without it, the
                       session this command runs inside (SERVO_SESSION_ID) when
                       there is one, else every stored session, children included
  -H, --here           The sessions of this repository and its worktrees, children
                       included, or of this directory outside Git
  -D, --since <date>   Count only requests sent on this UTC day or later, written
                       YYYY-MM-DD
  -j, --json           Write one JSON object (schema_version, scope, rows, total,
                       unpriced_requests) instead of a table

The first line says what the report covers. The table has a row for each UTC day
and model, then a TOTAL. Cost uses the prices known now: the config's, under
`providers.<name>.pricing` or `providers.<name>.models.<id>.pricing`, with
`caching.read_per_mtok` and `caching.write_per_mtok` for cached and written
input, else nothing for a local model such as Ollama's, else the models.dev
catalog's; a model with no known price shows `-` and is counted below the table. CACHE READ,
CACHE WRITE, and HIT RATE show what the providers reported; `-` means no request
in the row reported it. Run from the model's bash tool, CACHE READ, CACHE WRITE,
and HIT RATE show `-` (`null` in JSON) and cost counts all input at the input
rate, so that nothing the model reads depends on a cache hit. Needs the
`budgeting` plugin, which `servo plugin enable budgeting` turns on.
";

pub(crate) const STORAGE_HELP: &str = "\
Usage: servo storage [--json]
       servo storage <cmd>

Show the disk space that stored sessions take, by kind, against the limit in
`session.storage.limit`, and what the next cleanup removes. Servo cleans up by
itself after a start, at most once a day, and never removes a conversation.

Sub-commands:
  trim [options] [<kind>...]
                 Remove old checkpoints, saved output, and job logs now

Options:
  -j, --json         Write one JSON object instead of the report
";

pub(crate) const STORAGE_TRIM_HELP: &str = "\
Usage: servo storage trim [options] [<kind>...]

Remove files that stored sessions can do without. With no arguments it does what
the daily cleanup does: the kinds in `session.storage.trim` go from every session
unused for `session.storage.trim_after_days`, and then from the least recently used
sessions until the total is under `session.storage.limit`. The temporary folders of
closed sessions are emptied too, unless you name a kind. It says what goes and asks
first.

Arguments:
  <kind>              Remove only this: `checkpoints`, `outputs`, or `jobs`; one
                      that the setting leaves out is allowed here. Repeatable

Options:
      --dry-run           Say what would go, and remove nothing
  -y, --yes               Do not ask
      --older-than <days> Trim the sessions unused for this many days, whatever the
                          settings say about age and size
  -s, --session <id>      Trim this session and its agents, however recent it is

A session that is open, kept with `servo session keep`, or was cut off with commands
that may still run is left alone. A trimmed session still resumes and forks.
";

pub(crate) const IMPORT_HELP: &str = "\
Usage: servo import [<tool>] [options]

Copy your own setup from other coding tools: instructions, MCP servers, and rules
about commands. In a terminal it shows what it found, and you choose what to copy.
Their files are never changed, and keys go to the keychain.

Without a tool it looks for all six: claude, codex, cursor, copilot, opencode, pi.

Options:
      --dry-run    Print what it found, and write nothing
  -y, --yes        Copy what is ticked at the start, without asking. Commands that
                   another tool allows are not ticked

Exits 2 when something cannot be written.
";

pub(crate) const UPDATE_HELP: &str = "\
Usage: servo update [options]

Install the newest release of Servo in place of this one. The download comes from
GitHub, is checked against the release's checksum, and has to start here before it
takes the place of the old one. An open session moves to it the next time it is
idle, unless the release is older than the one it runs.

A servo that Cargo installed or that was built from source is not replaced: the
command says what to run for it.

Options:
      --check          Say which version is the newest, and change nothing. Exits 7
                       when it is newer than this one, and 0 when it is not
  -V, --version <v>    Install this release, which can be a release candidate. An
                       older one asks first
  -y, --yes            Install an older one without asking
  -j, --json           Write one JSON object instead of the text

Exits 1 when the update did not work, and nothing is changed then. A servo that
this command does not replace, and a release that does not exist, exit 2.
";

pub(crate) const UNINSTALL_HELP: &str = "\
Usage: servo uninstall [options]

Remove Servo from this computer. It lists what goes and what stays, and asks first.
Your data stays unless you say otherwise: config, sessions, and secrets.

Options:
      --data       Also delete what Servo made in its home, and the secrets it keeps
                   in the OS keychain. A file it did not make stays, and so does a
                   worktree with work that is saved nowhere else
      --dry-run    Print the list, and remove nothing
  -y, --yes        Do not ask

Open sessions are stopped first, whatever they are doing. It says how many there are
before it asks, and --yes agrees to that too. A servo that Cargo installed or that was
built from source is left where it is, and the command says how to remove it.
";

pub(crate) const RUN_HELP: &str = "\
Usage: servo run <task|-> [options]
       servo run --workflow <name> [--input <name=value>]... [options]

Run one task or one workflow headlessly, then exit.

Arguments:
  <task>    What to do. `-` reads the task from stdin. Beside a task, text piped to
            stdin goes to the model after it

Options:
      --cwd <dir>       Run as if servo had been started in this folder. The paths
                        given to --attach and --output-schema stay relative to
                        the folder you are in
  -j, --json            Write every event to stdout as JSON lines
  -i, --attach <path>   Send a file with the task: a PNG, JPEG, GIF, or WebP
                        image, a PDF, or a WAV or MP3 audio recording. Repeat
                        it for more than one
  -F, --from <name>     Say where the task came from when it is not your own words,
                        such as an issue or an email: `acme/app#7`, `mail`. The
                        model is told that it is not from you. At most 40 letters,
                        digits, and -_./#:
  -N, --no-stream       Ask for the whole reply at once instead of the deltas as
                        they arrive, so the answer prints when the turn ends
                        rather than as it comes
  -O, --output-schema <file|->
                        Hold the answer to a JSON Schema, read from a file or
                        stdin: the model is asked to follow it, and the answer
                        is checked and printed as JSON. The model has to support
                        structured output
      --max-requests <n>
                        Stop after this many model requests
      --max-tokens <n>  Stop after this many input and output tokens
      --max-cost <usd>  Stop after this many US dollars, such as 0.50. The limits
                        cover this run and the agents it starts, and nothing the
                        session used before
  -t, --max-time <time> Stop after this long on the clock, such as 90s, 30m, or
                        2h, and exit 4
  -v, --bash-verbosity LEVEL
                        What a command block shows: description, command, or
                        output (default: command)
  -q, --quiet           Keep the command block, drop its output and progress
  -A, --agent <name>    Run as an agent definition, with its instructions, model,
                        effort, commands, limits, and restrictions. The options
                        given here win over it
      --workflow <name> Start this workflow in place of a task, and end with what
                        the session says about its results. One with a step that
                        asks you something is refused. `servo workflow ls` lists
                        them
      --input <name=value>
                        What the workflow is given. Repeatable, also for one name
                        that takes a list
  -m, --model <spec>    Use `provider/model`, or `model` on the default provider
  -e, --effort LEVEL, --thinking LEVEL
                        Ask for a reasoning effort level the model supports
  -r, --resume [<id>]   Continue a session: the id right after it, when a task is
                        given too, or after `=`. Without an id, the
                        latest one started in this checkout by a person, not a
                        child session (a child resumes by its id while the
                        session that started it is still stored)
  -d, --detach          Print the ID of the session and return once the run has
                        begun. It goes on by itself: `servo session wait` waits
                        for its answer, and `servo session stop` ends it. What
                        it asks waits for you for as long as
                        session.on_ask_detached says, and with `--on-ask wait`
                        for as long as it takes
  -n, --name <name>     Call the session this in place of a generated title. With
                        --resume it renames the session
  -f, --fork            With -r: go on in a copy of the session, up to its last
                        finished turn, in a git worktree of its own
      --no-session      Delete the session and those of its agents when the run
                        ends, so that it is never listed or resumed
  -w, --worktree[=<name>]
                        Work in a new git worktree on branch `<prefix>/<name>`,
                        branched from this directory's HEAD (default name:
                        random)
  -b, --base <ref>      With --worktree: start the branch at this branch, tag, or
                        commit in place of HEAD. git has to know it here already:
                        nothing is fetched
  -W, --no-worktree     Work in this directory even when worktree.auto is set
  -R, --read-only       Let no command write to the project, also not one of an
                        agent, and keep it so in a resume. Warns where the
                        sandbox cannot enforce it, such as on Linux
      --approve POLICY  When the sandbox refuses a command: `never` rerun it, or
                        `always` rerun it once with the narrow grant when it is
                        within permissions.approval.roots and .hosts (default:
                        permissions.approval.headless, else never)
  -P, --permissions MODE
                        What happens to a command no entry in
                        permissions.commands decides: `all` runs it, `auto`
                        has a model review it, `manual` needs permission
                        (default: permissions.mode, else auto)
      --on-ask ACTION   When a command needs permission, which nobody can give
                        here: `refuse` it and go on (the default), or `fail` the
                        run at the first one
      --allow <command> Run this command without permission in this run, as an entry
                        in permissions.commands would. Any other entry that denies
                        it still wins. Repeatable
      --deny <command>  Never run this command in this run. Repeatable
      --trust           Trust this project as it is for this run and its agents.
                        Nothing is saved, and its MCP servers still need approval
  -S, --simple          Run without skills, hooks, MCP servers, instruction files,
                        and agents, to see whether one of them is the cause of a
                        problem
      --plugin <folder>
                        Add the plugin in this folder to the run. Its program
                        runs outside the sandbox. Repeatable

The answer goes on stdout and progress on stderr. Commands refused for want of
permission are listed on stderr at the end. Exits 0 when the turn completed, 1
on a model or tool failure, 2 on a usage or config problem, 3 when interrupted,
4 when a budget or time limit stopped it, 5 when `--on-ask fail` did, and 6 when
the answer does not fit --output-schema. With --workflow it is also 1 when the
workflow did not finish, whatever the answer says, and 4 when a limit held it up.
";

pub(crate) const SESSION_HELP: &str = "\
Usage: servo session <cmd>

Work with sessions, those that are running and those that are stored. Without a
command, list them: on a screen to open one from, or as `ls` prints them where there
is no terminal.

Sub-commands:
  ls [options]       List sessions, newest first (alias: list)
  search <text>      Find sessions of every project by what was said in them
  resume [session]   Open a session in the terminal, running or stored
  stop <id>...       End running sessions
  send <id> <message|->
                     Send a session a message, and go on without it
  wait <id>          Wait until a session is finished, and print its last answer
  fork <id> [--at <turn>] [--here] [--files turn|now]
                     Copy a session up to a finished turn into a new one
  take <id> [--yes | --undo]
                     Bring the changes of a fork back to where it was forked from
  rename <id> <name>
                     Give a session a name
  move <id> <dir>    Give a closed session another folder
  export <id>        Write a session down as Markdown or JSON
  archive <id>...    Hide sessions from the lists until you go on in them
  unarchive <id>...  Bring archived sessions back
  keep <id> [--off]  Never remove this session's files to free disk space
  rm <id>...         Delete sessions for good (aliases: remove, delete)
  inspect <subject>  Show the system prompt, re-encode a request, or show a response
";

pub(crate) const SESSION_LS_HELP: &str = "\
Usage: servo session ls [options]

List sessions, newest first. By default only those started in this git repository,
in any folder of any of its worktrees, or in this directory outside one.
Aliases: `list`.

Options:
  -a, --all        List sessions from every directory
      --running    List only the sessions that are running, from every directory
      --archived   List only the archived sessions, which are left out otherwise
      --unreadable
                   List only the sessions that cannot be read, from every directory,
                   and why, such as those a newer Servo wrote
      --on <machine>
                   List every session of another machine, which SSH reaches
  -l, --limit N    List only the N newest of them
  -j, --json       Print one JSON object per session
";

pub(crate) const SESSION_SEARCH_HELP: &str = "\
Usage: servo session search <text> [options]

Find sessions by their titles, what you typed, what the model replied, and the
commands that ran. Sessions of this repository come first, then those last used.
Output of commands, thinking, and the contents of files are not searched.

Arguments:
  <text>          The words to look for, in any order and in any case. All of them
                  have to be in one message. Quotes keep words together, so quote
                  them for your shell too: '\"token bucket\" refill'

Options:
  -H, --here          Search only the sessions of this repository and its worktrees,
                      or of this directory outside Git
  -D, --since <date>  Search only what was said on this UTC day or later, written
                      YYYY-MM-DD
  -l, --limit N       Find at most N sessions (default: 50)
  -j, --json          Print one JSON object for each matching line

Shows the newest three matching lines of each session. Exits 0 when nothing matches.
";

pub(crate) const SESSION_RESUME_HELP: &str = "\
Usage: servo session resume [options] [<session>]

Open a session in the terminal: join it where it is while it runs, or go on from its
transcript once it has ended. `servo --resume` is the same operation.

Arguments:
  <session>    A session id, or enough of one to name it, as `servo session ls`
               prints it; or words from the title of a session in this repository,
               its worktrees included. Without it, the session that is running
               in this checkout, or else in another worktree of the repository,
               or in this directory outside git; it asks when there are several.
               When none is, the latest a person started, in the same order

Options:
  -m, --model <model>     Continue on this model instead of the stored one
  -e, --effort <level>    Continue at this reasoning level, one the model supports;
                          --thinking is the same
  -P, --permissions <mode>
                          Continue in permission mode `all`, `auto`, or
                          `manual`
  -p, --prompt <text>     Send this once the session is open, as if typed there
  -f, --fork              Go on in a copy of the session, up to its last finished
                          turn, in a git worktree of its own
  -A, --agent <name>      Continue as an agent definition
  -i, --attach <path>     Put a file in the prompt field; repeatable
  -R, --read-only         Let no command write to the project from now on
  -S, --simple            Continue without skills, hooks, MCP servers, instruction
                          files, and agents
      --plugin <folder>   Add the plugin in this folder to the session; repeatable
  -b, --base <ref>        With --fork and --worktree: start the branch at this
                          branch, tag, or commit
      --on <machine>      Resume on another machine, reached over ssh

Words that name several sessions list them and exit 2; a child session resumes by
its id while the session that started it is still stored.
";

pub(crate) const SESSION_STOP_HELP: &str = "\
Usage: servo session stop <id>...
       servo session stop --all

End running sessions. What each works on is interrupted, its jobs and agents are
stopped, and the session is saved. One that has not ended after 10 seconds is
killed.

Arguments:
  <id>    A session id, or enough of one to name it, as
          `servo session ls --running` prints it

Options:
  -a, --all   End every running session, from every directory

A session that another command has open, such as `servo run`, is named and goes on:
end it where it runs. Exits 2 when a session could not be ended.
";

pub(crate) const SESSION_SEND_HELP: &str = "\
Usage: servo session send <id> <message|-> [options]

Send a session a message, and go on without it. A session that is working reads it
after its current turn, and a session that is not running is started for it.

Arguments:
  <id>              A session id, or enough of one to name it, as
                    `servo session ls` prints it
  <message>         What to say, as plain text: `@` names, skills, and slash
                    commands do nothing in it. `-` reads it from stdin

Options:
      --steer          Give it to the turn that runs now, which reads it before its
                       next request to the model
  -i, --attach <path>  Send a file with it: a PNG, JPEG, GIF, or WebP image, a PDF,
                       or a WAV or MP3 audio recording. Repeat it for more than one
  -F, --from <name>    Say where the message came from when it is not your own words,
                       such as an issue or an email: `acme/app#7`, `mail`. The model
                       is told that it is not from you. At most 40 letters, digits,
                       and -_./#:
      --wait           Then wait until the session is finished, and print its last
                       answer, as `servo session wait` does

The message is in the session's log when this exits 0. It answers no question: a
session that asks you something reads it after your answer. `servo session resume`
opens the session.

A session that another command has open, such as `servo run`, is refused with exit 2,
and nothing is sent.
";

pub(crate) const SESSION_WAIT_HELP: &str = "\
Usage: servo session wait <id> [options]

Wait until a session is finished, and print its last answer. It is finished when no
turn runs, no message waits, and no agent or background job is still to report. One
that needs an answer from you is named on stderr, and is waited for all the same.

Arguments:
  <id>    A session id, or enough of one to name it, as `servo session ls` prints it

Options:
  -t, --timeout <seconds>  Give up after this long and exit 124. The session goes on
      --progress           Write what the session does from now on to stderr, as
                           `servo run` does
  -j, --json               Print one JSON object: session_id, reason, exit_code,
                           answer, and result when the answer was held to a schema

Exits as `servo run` would have: 0 when the last turn completed, 1 on a model or
tool failure or when the session's process crashed, 3 when it was interrupted, 4
when a budget or time limit stopped it, 5 when a command without permission did, and
6 when the answer does not fit its schema. Exits 2 when the session cannot be waited
for.
";

pub(crate) const SESSION_FORK_HELP: &str = "\
Usage: servo session fork <id> [--at <turn>] [--here] [--files turn|now]

Copy a session up to the end of a finished turn into a new session. The session is
left as it was, and may be running.

The copy gets a git worktree on a branch of its own, with the files as they are now,
uncommitted ones too. Files that git ignores are not copied, apart from those that
.worktreeinclude names. Outside a git checkout, it works in the same directory and says
why.

If the session went on after the turn and files changed since, --files has to say which
ones the copy gets.

Arguments:
  <id>         A session id, or enough of one to name it, as `servo session ls`
               prints it

Options:
      --at <turn>  The turn to end on, counted from 1 (default: the latest finished)
  -H, --here       Work in the session's own directory, and make no worktree
      --files turn|now
                   Start with the files as the turn left them, or as they are now

Prints the new session's id, its worktree and branch, and how to resume it.
";

pub(crate) const SESSION_TAKE_HELP: &str = "\
Usage: servo session take <id> [--yes | --undo]

Bring what is new in a fork into the checkout it was forked from, committed or not. It
shows the files and asks, and then writes all of them, or none if one does not fit. They
are left uncommitted there. Taking again brings what is new since.

Arguments:
  <id>     The fork's session id, or enough of one to name it, as `servo session ls`
           prints it

Options:
  -y, --yes    Do not ask
      --undo   Reverse the last take. Its changes can be taken again

A fork that is open has to be closed first, and the session it was forked from cannot be
running a turn. Submodules and `.servo.json` files are not taken.
";

pub(crate) const SESSION_RENAME_HELP: &str = "\
Usage: servo session rename <id> <name>
       servo session rename --current <name>

Give a session a name, which a listing shows as its title in place of the first
line of its first message. Naming it again replaces the name.

Arguments:
  <id>         A session id, or enough of one to name it, as `servo session ls`
               prints it
  <name>       The words after the id, joined by single spaces. One line, cut to
               60 characters; a name that starts with a dash follows `--`

A session another servo process is running cannot be renamed by its id. Inside a
session, `--current` names that session, as `/rename` does. Prints the name as it
is stored.
";

pub(crate) const SESSION_KEEP_HELP: &str = "\
Usage: servo session keep <id> [--off]

Keep every file of a session and its agents: neither the daily cleanup nor `servo
storage trim` removes anything from it. The session can be open.

Arguments:
  <id>     A session id, or enough of one to name it

Options:
  --off    Stop keeping it
";

pub(crate) const SESSION_EXPORT_HELP: &str = "\
Usage: servo session export <id> [options]

Write a session down as Markdown, for reading and sharing: what you typed, what the
model replied, and the commands that ran with the output the model saw. Files that
came with a message are named only. A running session is written as far as it has come.

Arguments:
  <id>          A session id, or enough of one to name it

Options:
  -o, --out <file>  Write a file that only you can read, instead of standard output.
                    A file that exists is never overwritten
  -j, --json        Write the session's log instead, one JSON event on each line
      --thinking    Include what the model thought, which --json always does

Secrets Servo knows are removed. Others can still be in it, so read it before you
share it.
";

pub(crate) const SESSION_ARCHIVE_HELP: &str = "\
Usage: servo session archive <id>...

Hide sessions and their agents from `servo session ls` and from /sessions, and pass
over them when a session is resumed without an id. Nothing is deleted. A search
still finds them, and going on in one brings it back. A running session cannot be
archived.

Arguments:
  <id>     A session id, or enough of one to name it

`servo session ls --archived` lists them, and `servo session unarchive` brings one
back without opening it.
";

pub(crate) const SESSION_UNARCHIVE_HELP: &str = "\
Usage: servo session unarchive <id>...

Bring archived sessions back into the lists.

Arguments:
  <id>     A session id, or enough of one to name it, as `servo session ls
           --archived` prints it
";

pub(crate) const SESSION_RM_HELP: &str = "\
Usage: servo session rm <id>... [--yes]

Delete sessions and their agents for good: their conversations and files, their prompts
in the history, and their cost in `servo usage`. It says what goes and what stays, then
asks. A running session cannot be deleted. To only hide one, use `servo session archive`.
Aliases: `remove`, `delete`.

A worktree Servo made for a session goes with it unless there is work in it. Such a
worktree stays and is named, as does a branch that is not merged. Forks stay too.

Arguments:
  <id>     A session id, or enough of one to name it

Options:
  -y, --yes    Do not ask. Refused for a session you keep, and for one whose deletion
               could lose the only copy of uncommitted work

Exits 1 when a session cannot be deleted, or when the answer is no.
";

pub(crate) const SESSION_MOVE_HELP: &str = "\
Usage: servo session move <id> <dir>

Give a stored session another folder, for a project that was renamed or moved. Its
agents that worked in the old folder, or below it, move with it. No file is moved.
Config, trust, and the sandbox of the new folder apply from the next resume.

Arguments:
  <id>    A session id, or enough of one to name it
  <dir>   A folder that exists

A session that is open cannot be moved, nor an agent's on its own. What you allowed
in the old folder is not carried over, and /undo starts over in the new one.
";

pub(crate) const SESSION_INSPECT_HELP: &str = "\
Usage: servo session inspect <subject>

Subjects:
  --system-prompt [--json]  The rendered prompt, its tool schema, and the size of
                            each contribution
  request <session> <seq>   Re-encode a stored request and check its hash
  response <session> <seq> [--json]
                            Read a stored response and check its parsed reply
";

pub(crate) const SESSION_INSPECT_REQUEST_HELP: &str = "\
Usage: servo session inspect request <session> <seq>

Re-encode one stored request and compare the bytes with the recorded hash.

Arguments:
  <session>    A session id, as `servo session ls` prints it
  <seq>        The `seq` of that session's `model.request` event
";

pub(crate) const SESSION_INSPECT_RESPONSE_HELP: &str = "\
Usage: servo session inspect response <session> <seq> [--json]

Read the parsed reply recorded by a `model.response` event and verify its blob.

The stored bytes are Servo's parsed reply, not provider wire bytes; raw wire
bytes and SSE frames are not stored. Verification succeeds only when the blob
hashes to the name the event cites and matches every field of the event.

Arguments:
  <session>    A session id, as `servo session ls` prints it
  <seq>        The `seq` of that session's `model.response` event

Options:
  -j, --json    Print one JSON report
";

pub(crate) const SECRET_HELP: &str = "\
Usage: servo secret <cmd>

Manage secrets in the system keychain. Without a command, list them.

Sub-commands:
  ls [options]       List stored secrets and when each was last updated (alias: list)
  set <name>         Store a value read from stdin, replacing any existing value
  get <name>         Print a secret's value to stdout
  rm <name>          Remove a secret (aliases: remove, delete)
";

pub(crate) const SECRET_LS_HELP: &str = "\
Usage: servo secret ls [options]

List stored secrets, without the keychain prefix and never their values, with
when each was last updated as a UTC date and time and how many whole days ago.
Aliases: `list`.

Options:
  -j, --json    Print one JSON object per secret, with its name and update time
";

pub(crate) const SECRET_SET_HELP: &str = "\
Usage: servo secret set <name>

Store a secret in the system keychain, replacing any existing value. The value
is read from stdin, so it stays out of shell history and the process list; one
trailing newline is removed and an empty value is rejected. A name under `mcp/`
is refused, because those names hold MCP logins.

Arguments:
  <name>    The logical name, such as `provider/openai`
";

pub(crate) const SECRET_GET_HELP: &str = "\
Usage: servo secret get <name>

Print a secret's value to stdout, with nothing else on stdout. Exits nonzero
when no secret has that name.

Arguments:
  <name>    The logical name, such as `provider/openai`
";

pub(crate) const SECRET_RM_HELP: &str = "\
Usage: servo secret rm <name>

Remove a secret from the system keychain and report whether it existed.
Aliases: `remove`, `delete`.

Arguments:
  <name>    The logical name, such as `provider/openai`
";

pub(crate) const SANDBOX_HELP: &str = "\
Usage: servo sandbox <cmd>

How commands would be confined in this directory, without starting a session.

Sub-commands:
  status [options]   Show the executor, network policy, and protected paths
";

pub(crate) const SANDBOX_STATUS_HELP: &str = "\
Usage: servo sandbox status [options]

Report the `sandbox.mode` executor this build selected, whether it is available,
the effective network policy, the writable and protected paths, whether hosted
commands run outside containment, and the egress broker when one is used.

Options:
  -j, --json    Print one versioned JSON object (schema_version 1)
";

pub(crate) const DOCTOR_HELP: &str = "\
Usage: servo doctor [options]

Check the installation, configuration, plugins, credentials, trust, terminal,
Git, and diagnostic log without changing anything. It never reads secret values
or keychain entries.

Options:
  -j, --json             Print one versioned JSON object (schema_version 1)
  -d, --diagnostic       Print a bounded diagnostic bundle for a bug report

Exit status is 1 when any check fails, and 0 otherwise.
";

pub(crate) const SKILL_HELP: &str = "\
Usage: servo skill <cmd>

The skills a session in this directory could load. Without a command, list them.
A skill is a directory holding a `SKILL.md`, found in the user's and the
project's skill directories (see the `skills` config entry). Project skills load
only once the project is trusted.

Sub-commands:
  ls [options]       List the skills, and what was left out (alias: list)
  load <name>        Print a skill's instructions and the files it carries
";

pub(crate) const SKILL_LS_HELP: &str = "\
Usage: servo skill ls [options]

List every skill a session here can load, with where it came from, then the
skills that share a name with an earlier one, the ones skipped as invalid and
why, and any project skills withheld because the project is not trusted.
Aliases: `list`.

Options:
  -j, --json    Print one versioned JSON object (schema_version 1)
";

pub(crate) const SKILL_LOAD_HELP: &str = "\
Usage: servo skill load <name>

Print what the model gets from `skill <name>`: the skill's instructions (the
first 200 lines), the path to its directory, and the other files it carries.

Arguments:
  <name>    A skill name from `servo skill ls`
";

pub(crate) const WORKFLOW_HELP: &str = "\
Usage: servo workflow <cmd>

The workflows a session in this directory could start. Without a command, list
them. A workflow is a directory holding a `WORKFLOW.md`, in `.servo/workflows` of
the project or in `workflows` of `$SERVO_HOME`. Project workflows are read only
once the project is trusted. Start one in a session with `/<name>`.

Sub-commands:
  ls [options]            List the workflows, and what was left out (alias: list)
  show [options] <name>   Print a workflow's steps, inputs, and limits
  check [options] <name>  Say everything that is wrong with a workflow
  setup <name>            Run a workflow's `setup` before its first start
";

pub(crate) const WORKFLOW_LS_HELP: &str = "\
Usage: servo workflow ls [options]

List every workflow a session here can start, with where it came from and its
inputs, those that can be left out in brackets. Then the workflows that share a
name with one of the project, the broken ones, and how many were not read because
the project is not trusted. Aliases: `list`.

Options:
  -j, --json    Print one versioned JSON object (schema_version 1)
";

pub(crate) const WORKFLOW_SHOW_HELP: &str = "\
Usage: servo workflow show [options] <name>

Print what a workflow is given, its steps with those of a group below it, and its
limits.

Arguments:
  <name>    A workflow name from `servo workflow ls`

Options:
  -j, --json    Print one versioned JSON object (schema_version 1)
";

pub(crate) const WORKFLOW_CHECK_HELP: &str = "\
Usage: servo workflow check [options] <name>

Say everything that is wrong with a workflow, with the line it is on. Nothing
runs.

Arguments:
  <name>    A workflow name from `servo workflow ls`, or the path of a workflow
            directory, which has a `/` in it

Options:
  -j, --json    Print one versioned JSON object (schema_version 1)

Exit status is 1 when anything is wrong, and 0 otherwise.
";

pub(crate) const WORKFLOW_SETUP_HELP: &str = "\
Usage: servo workflow setup <name>

Run the `setup` of a workflow, and of the workflows it uses, so that its first start
does not wait for that. Servo keeps the result for every later run, until a file of
the workflow changes. The command runs in the sandbox and by the permission rules of
a session here. What they would ask about is refused, because nobody is asked: start
the workflow in a session for that.

Arguments:
  <name>  A workflow name from `servo workflow ls`

Exit status is 1 when `setup` fails, and 0 otherwise.
";

pub(crate) const GITHUB_HELP: &str = "\
Usage: servo github <cmd>

Your sign-in to GitHub. Servo uses it when you mention an issue or a pull request by
its number in a message, such as `fix the crash in #123`, and for `/auto-merge`.
Without a command, show who is signed in. In a session, `/github` does the same.

Sub-commands:
  sign-in               Sign in with a code that you enter on GitHub
  status [options]      Show who is signed in, and with what
  sign-out              Forget the sign-in on this computer
";

pub(crate) const GITHUB_SIGN_IN_HELP: &str = "\
Usage: servo github sign-in

Print a code, and wait until you have entered it on GitHub. Servo keeps the sign-in
in the system keychain, and it is used before the one of gh.
";

pub(crate) const GITHUB_STATUS_HELP: &str = "\
Usage: servo github status [options]

Show who is signed in to GitHub, with Servo or with gh.

Options:
  -j, --json    Print one versioned JSON object (schema_version 1)
";

pub(crate) const GITHUB_SIGN_OUT_HELP: &str = "\
Usage: servo github sign-out

Forget Servo's sign-in on this computer. The one of gh stays, and is used from then
on.
";

pub(crate) const MEMORY_HELP: &str = "\
Usage: servo memory <cmd>

What Servo remembers of the project here, and in every project. Without a
command, list it. In a session, `/memory` shows the same, and can edit and undo.

Sub-commands:
  ls [options]               List the memories (alias: list)
  show <name> [options]      Print one with its details
  search <text> [options]    Find the memories that have a text anywhere
  rm <name> [options]        Remove one (aliases: remove, delete)
";

pub(crate) const MEMORY_LS_HELP: &str = "\
Usage: servo memory ls [options]

List the memories of the project here, then those for every project.
Aliases: `list`.

Options:
  -j, --json    Print one versioned JSON object (schema_version 1)
";

pub(crate) const MEMORY_SHOW_HELP: &str = "\
Usage: servo memory show <name> [options]

Print one memory: what it says, who saved it and when, and its details.

Arguments:
  <name>    A name from `servo memory ls`

Options:
      --everywhere    The one for every project, when this project has the name too
  -j, --json          Print one versioned JSON object (schema_version 1)
";

pub(crate) const MEMORY_SEARCH_HELP: &str = "\
Usage: servo memory search <text> [options]

Find the memories that have a text in their name, their line, or their details,
in upper or lower case.

Arguments:
  <text>    What to look for

Options:
  -j, --json    Print one versioned JSON object (schema_version 1)
";

pub(crate) const MEMORY_RM_HELP: &str = "\
Usage: servo memory rm <name> [options]

Remove one memory, whoever wrote it. For 90 days, `/memory` in a session can
bring it back. Aliases: `remove`, `delete`.

Arguments:
  <name>    A name from `servo memory ls`

Options:
      --everywhere    The one for every project, when this project has the name too
  -j, --json          Print one versioned JSON object (schema_version 1)
";

pub(crate) const TRUST_HELP: &str = "\
Usage: servo trust <cmd>

Manage trust for the current project workspace and its `.servo.json`. Without a
command, show whether this project is trusted. Trust is keyed by the canonical
project root and stored in `$SERVO_HOME/trust.json`, outside project config.

Sub-commands:
  status [options]   Show the project root and whether it is trusted
  grant              Trust this project
  revoke [<path>]    Revoke trust for this project, or for another one
  ls [options]       List every trusted project (alias: list)
";

pub(crate) const TRUST_STATUS_HELP: &str = "\
Usage: servo trust status [options]

Show the canonical project root for the current directory and whether this
project is trusted.

Options:
  -j, --json    Print one JSON object with `root` and `trusted`
";

pub(crate) const TRUST_GRANT_HELP: &str = "\
Usage: servo trust grant

Trust this project and allow its `.servo.json` to load. The project root is the
canonical directory, or the nearest ancestor holding `.git`.
";

pub(crate) const TRUST_REVOKE_HELP: &str = "\
Usage: servo trust revoke [<path>]

Remove trust for this project, or for the project <path> is in. A folder that is
gone is named by the root `servo trust ls` shows. Takes effect on the next start.
";

pub(crate) const TRUST_LS_HELP: &str = "\
Usage: servo trust ls [options]

List every project that was granted trust: trusted, changed when it has to be
trusted again, or missing when the folder is gone. A worktree that inherits trust
has no row.
Aliases: `list`.

Options:
  -j, --json    Print one JSON array of `root`, `status`, and `approvals`, the number
                of approved MCP servers
";

pub(crate) const WORKTREE_HELP: &str = "\
Usage: servo worktree <cmd>

The worktrees of this repository. Without a command, list them.

Sub-commands:
  ls [options]                 List every worktree (alias: list)
  rm <name|path> [options]     Remove one Servo created (aliases: remove, delete)
";

pub(crate) const WORKTREE_LS_HELP: &str = "\
Usage: servo worktree ls [options]

List every worktree of this repository with its branch, whether Servo created it,
the session open in it, and its uncommitted and unmerged counts.
Aliases: `list`.

Options:
  -j, --json    Print one JSON array
";

pub(crate) const WORKTREE_RM_HELP: &str = "\
Usage: servo worktree rm <name|path> [--yes]

Remove a worktree Servo created, after showing what is lost and asking. Its branch
is kept unless git has merged it. The main checkout, a locked worktree, and one a
session is open in are never removed. A `worktree_remove` hook can block it.
Aliases: `remove`, `delete`.

Options:
  -y, --yes    Do not ask. Refused when uncommitted work or commits would be lost
";

pub(crate) const AUTOMATION_HELP: &str = "\
Usage: servo automation <cmd>

Tasks that Servo starts by itself, at set times or when something new turns up. Without
a command, list them. Each is one file in ~/.servo/automations, and it runs only once
you have seen all of it and turned it on.

Sub-commands:
  ls [options]               List them, with when each runs next (alias: list)
  show <name> [options]      Print one: its settings, its task, and its last runs
  add <name>                 Write a new one in your editor, then turn it on
  enable <name>              Show all of it, and turn it on when you say so
  disable <name>             Turn it off
  run <name>                 Start a run now, and print the ID of its session
  test <name> [options]      Run its check once, and start nothing
  log <name> [options]       List what it did
  rm <name> [options]        Delete it. Its sessions stay (aliases: remove, delete)
  serve                      Start the runs that are due, as the background service does
";

pub(crate) const AUTOMATION_LS_HELP: &str = "\
Usage: servo automation ls [options]

List your automations: whether each is on, when it runs next, how its last run ended,
and what it cost today.
Aliases: `list`.

Options:
  -j, --json    Print one JSON object
";

pub(crate) const AUTOMATION_SHOW_HELP: &str = "\
Usage: servo automation show <name> [options]

Print an automation: its settings, its task, its script, when it runs next, and its
last runs.

Options:
  -j, --json    Print one JSON object
";

pub(crate) const AUTOMATION_ADD_HELP: &str = "\
Usage: servo automation add <name>

Open a new automation in $VISUAL or $EDITOR, starting from a template that works in
this folder. Once you save it, Servo shows what it will do and asks whether to turn it
on. A name has small letters, digits, and hyphens.
";

pub(crate) const AUTOMATION_ENABLE_HELP: &str = "\
Usage: servo automation enable <name>

Show all of an automation, or what is different since you approved it, and turn it on
when you say so. The first one that is on installs a small background service, which
starts the runs while you are logged in.
";

pub(crate) const AUTOMATION_DISABLE_HELP: &str = "\
Usage: servo automation disable <name>

Turn an automation off. A run that is at work goes on. The background service goes with
the last one that is on.
";

pub(crate) const AUTOMATION_RUN_HELP: &str = "\
Usage: servo automation run <name>

Start a run of an automation now, inside its limits, and print the ID of its session.
You must have turned it on once, and its file must be as you approved it.
";

pub(crate) const AUTOMATION_TEST_HELP: &str = "\
Usage: servo automation test <name> [options]

Look once for what would start an automation, and print what was found and which of it
is new. A script runs as it does in the background, with the same limits. No run
starts, and nothing counts as seen. For one that starts at set times, print the next
three. You are shown a script that you have not approved, and asked, before it runs.

Options:
  -j, --json    Print one JSON object
";

pub(crate) const AUTOMATION_LOG_HELP: &str = "\
Usage: servo automation log <name> [options]

List what an automation did, oldest first: its runs, how each ended and what it cost,
and the times at which it did not start and why.

Options:
  -l, --limit <n>    Only the newest <n> entries (default: 20)
  -j, --json         Print one JSON object on each line
";

pub(crate) const AUTOMATION_RM_HELP: &str = "\
Usage: servo automation rm <name> [options]

Delete an automation, its script, and its log, after asking. The sessions of its runs stay.
Aliases: `remove`, `delete`.

Options:
  -y, --yes    Do not ask
";

pub(crate) const AUTOMATION_SERVE_HELP: &str = "\
Usage: servo automation serve

Start the runs of your automations when they are due, until none is on. This is what
the background service runs, so you need it only where Servo cannot install one. A
second one ends at once.
";

pub(crate) const PERMISSIONS_HELP: &str = "\
Usage: servo permissions <cmd>

Permission rules. Without a command, check one.

Sub-commands:
  check <command> [options]    Say what would decide a command here
";

pub(crate) const PERMISSIONS_CHECK_HELP: &str = "\
Usage: servo permissions check <command> [--mode all|auto|manual] [--json]

Say whether this folder's config would allow, review, ask about, or deny
<command>, then what decides each command and file in it. Nothing is run and no session starts.
Answers given in a session, hooks, and the sandbox are not covered. A tool of an
MCP server is not asked what it does, so `manual` shows its command as asked.
In `auto` nothing is sent to the reviewer.

Options:
  -P, --mode <mode>   Decide in all, auto, or manual mode, over the configured one
  -j, --json          Print one JSON object
";

pub(crate) const PROVIDER_HELP: &str = "\
Usage: servo provider <cmd>

Model providers. Without a command, list them.

Sub-commands:
  ls                            List the providers in your config (alias: list)
  show <name>                   Show how one is set up, without its key
  add <preset|url> [options]    Add one, after checking its key
  rm <name>                     Remove one, and its stored key (aliases: remove, delete)
  test <name> [options]         Ask one for its models and show what is known of yours
";

pub(crate) const PROVIDER_LS_HELP: &str = "\
Usage: servo provider ls

List the providers in your config: the API each is asked over, where its key comes
from, and whether it is there. The one new sessions start on is marked `default`.
Aliases: `list`.
";

pub(crate) const PROVIDER_SHOW_HELP: &str = "\
Usage: servo provider show <name>

Show how a provider is set up: its preset, API, address, where its key comes from,
how its prompt cache is used, and the models your config sets up for it. The key is
never printed.
";

pub(crate) const PROVIDER_ADD_HELP: &str = "\
Usage: servo provider add <preset|url> [options]

Add a provider to your config. A preset brings the API, the address, and the variable
its key is usually in:

  anthropic, openai, google, xai, deepseek, mistral, moonshot, zai, zai-coding,
  minimax, groq, cerebras, openrouter, vercel, opencode, opencode-go
  typesafe, whose models only review commands
  ollama, lmstudio, and llamacpp for a server on this machine, which needs no key

For any other provider give its URL, with --name and --api.

The provider is asked for its models first, which costs nothing. When it cannot be
reached or refuses the key, nothing is written and the command exits 1. Nothing is
ever asked on the terminal, except for the key with --key-stdin.

Options:
  -n, --name <name>  What to call it (default: the preset's name)
      --api <api>    The API it speaks: chat_completions, messages, responses,
                     generate_content, interactions, or systemone
  -m, --model <id>   A model of it to set up
      --default      Start new sessions on that model
      --reviewer     Have that model review commands in the permission mode auto.
                     With typesafe it is the newest Jev unless --model names another
  -k, --key-env <var>
                     Read the key from this environment variable
      --key-stdin    Read the key from stdin and keep it in the keychain
      --no-check     Add it without asking it anything
";

pub(crate) const PROVIDER_RM_HELP: &str = "\
Usage: servo provider rm <name>

Remove a provider from your config, with everything set under it, and its key from the
keychain when no other provider uses it. Refused while one of the models in `model`
is served by it.
Aliases: `remove`, `delete`.
";

pub(crate) const PROVIDER_TEST_HELP: &str = "\
Usage: servo provider test <name> [--probe]

Ask the provider for its list of models, which costs nothing, and keep the list.
Then show what is known about each model your config names for it, and who says so:
your config, the provider's list, a probe, or the models.dev catalog. Starting a
session never asks for the list.

With --probe, also send short requests that the provider bills, to find out which
effort levels and parameters a model rejects. Servo says how many before it sends
them. What is rejected is kept and refused from then on. What is accepted is only
shown, because a provider can accept something and ignore it. The model is the
default one when this provider serves it, else the only one configured for it.

Options:
  --probe    Send the billed requests too
";

pub(crate) const PLUGIN_HELP: &str = "\
Usage: servo plugin <cmd>

The plugins that are part of Servo, and the Agent Plugins you installed. An Agent
Plugin is a folder of skills, commands, agents, hooks, and MCP servers, in the format of
Claude Code or of the Agent Plugins specification. Without a command, list them.

Sub-commands:
  ls [options]             List every plugin, whether it is on, and what it adds (alias: list)
  add <source> [<name>]    Install an Agent Plugin
  update [<name>] [options]
                           Bring Agent Plugins to a newer version
  rm <name> [options]      Remove an Agent Plugin (aliases: remove, delete)
  enable <name> [options]  Turn a plugin on in the user config
  disable <name> [options] Turn a plugin off in the user config
  new <name>               Start a harness plugin of your own
  check <folder> [--write] See what a harness plugin adds, and write it down
";

pub(crate) const PLUGIN_LS_HELP: &str = "\
Usage: servo plugin ls [options]

List every plugin this build links, in load order, with whether the settings left
it on and what it contributes: its commands, hooks, prompt blocks, slash commands,
frontends, providers, executors, context policies, external commands, secret
stores, and redactors. A plugin that is off is still listed, because it is still
in the build. Aliases: `list`.

The Agent Plugins you installed follow, each with its version, whether it is on and
what it lacks, and where it came from.

Options:
  -j, --json    Print one JSON object per plugin
";

pub(crate) const PLUGIN_ADD_HELP: &str = "\
Usage: servo plugin add <source> [<name>] [options]

Install an Agent Plugin. Servo fetches it, shows what is in it and what it would
run, and asks before it installs anything. Nothing of it runs before that.

The source is one of:
  owner/repository         A repository on GitHub
  https://...              A git repository anywhere else
  ./folder                 A folder on this machine

Add `@` and a tag, a branch, or a whole commit to a repository to get that version.
When the source is a list of plugins, <name> says which one.

Servo asks separately about each variable of your environment that the plugin
names, and about fetching the npm packages it needs.

A plugin can also have a harness plugin in it, which is a program beside each session.
Servo shows what that says it can do. It runs as you, outside the sandbox.

Options:
  -y, --yes             Install without asking. It gives the plugin no variable and
                        fetches no npm packages
  --install-packages    Fetch the npm packages the plugin needs without asking
";

pub(crate) const PLUGIN_UPDATE_HELP: &str = "\
Usage: servo plugin update [<name>] [options]

Bring an Agent Plugin, or all of them, to a newer version. Servo shows what changes,
with what runs outside the sandbox first, and asks before it installs anything.

Servo takes a new version only once it has known it for `packages.min_age_days`,
which is 7 unless you change it. That leaves time for a harmful one to be found. A
plugin that you added at a tag or a commit stays there. One from a folder is copied
from it again.

If the files of a plugin were changed after you approved it, this gets the approved
ones back.

Options:
  --latest              Take the newest version, however young it is
  -y, --yes             Update without asking. It gives the plugin no variable and
                        fetches no npm packages
  --install-packages    Fetch the npm packages the plugin needs without asking
";

pub(crate) const PLUGIN_RM_HELP: &str = "\
Usage: servo plugin rm <name> [options]

Remove an Agent Plugin and what the config says of it. If its programs saved files,
Servo asks whether to delete those too. Aliases: `remove`, `delete`.

Options:
  -y, --yes    Delete the files its programs saved without asking
";

pub(crate) const PLUGIN_NEW_HELP: &str = "\
Usage: servo plugin new <name> [options]

Make a folder with a harness plugin in TypeScript, which gives the model one command.
Start Servo with it: servo --plugin ./<name>

Options:
  --python    Write it in Python
  --rust      Write it in Rust
";

pub(crate) const PLUGIN_CHECK_HELP: &str = "\
Usage: servo plugin check <folder> [options]

Start a harness plugin, outside the sandbox, and show what it adds. Its `package.json`
has to say the same before anybody can install it. Without that, the status is 1.

Options:
  --write    Write what it adds into its `package.json`
";

pub(crate) const PLUGIN_ENABLE_HELP: &str = "\
Usage: servo plugin enable <name> [options]

Remove `<name>.disabled` from the user config, then report the rebuilt
contributions and when they take effect. Refused for a plugin this build or the
running session cannot run without. An Agent Plugin has its setting under
`packages.overrides`.

Options:
  -j, --json    Print one JSON object for the resulting plugin
";

pub(crate) const PLUGIN_DISABLE_HELP: &str = "\
Usage: servo plugin disable <name> [options]

Write `<name>.disabled = true` in the user config, preserving comments and
formatting, then report the rebuilt contributions and when they take effect.
Refused for a required plugin, the active frontend, a provider, executor, or
context policy the session is using, or the secret store a provider key in use
is read from.

Options:
  -j, --json    Print one JSON object for the resulting plugin
";

pub(crate) const MCP_HELP: &str = "\
Usage: servo mcp <cmd>

The MCP servers this install is configured with. Without a command, list them.

Sub-commands:
  ls [options]             List every server with its status and tool count (alias: list)
  tools <name> [options]   List one server's tools
  add <name> [options]     Add a server to the config
  add-json [<name>] <json> Add a server from the JSON its documentation gives
  rm <name> [options]      Remove a server from the config (aliases: remove, delete)
  login <name>             Log in to a remote server with OAuth
  logout <name>            Delete a server's stored login and keep its entry
  approve <name>           Approve one project server's exact definition
  enable <name>            Turn a disabled server back on
  disable <name>           Keep a server's entry and stop using it
";

pub(crate) const MCP_LS_HELP: &str = "\
Usage: servo mcp ls [options]

Connect to every configured server and list it with its type, scope, status, tool
count, and the file that defines it. A definition that a nearer file overrides is
listed as shadowed. A server that cannot be started is a row with its reason, not
a failed command. Aliases: `list`.

Options:
  -j, --json    Print an array of objects: name, type, scope, source, status, and,
                where they apply, error, tools, and shadowed_by
";

pub(crate) const MCP_ENABLE_HELP: &str = "\
Usage: servo mcp enable <name> [--scope user|project]

Turn a disabled server back on, by removing `disabled` from its entry. It applies
with the next session, or after /reload in a running one.

Options:
  -s, --scope <scope>   The file that holds the entry: user (default) or project
";

pub(crate) const MCP_DISABLE_HELP: &str = "\
Usage: servo mcp disable <name> [--scope user|project]

Keep a server's entry and stop using it: it registers no command and is not
started. Its login and its approval are kept. It applies with the next session,
or after /reload in a running one.

Options:
  -s, --scope <scope>   The file that holds the entry: user (default) or project
";

pub(crate) const MCP_TOOLS_HELP: &str = "\
Usage: servo mcp tools <name> [options]

List the tools of one server, as `mcp-<name>` does: each tool's name and the first
line of its description. Exits 1 when the server cannot be started or reached.

Arguments:
  <name>    A server name, as `servo mcp ls` prints it

Options:
  -j, --json    Print an array of objects: name, title, description, and input_schema
";

pub(crate) const MCP_ADD_HELP: &str = "\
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
  -s, --scope SCOPE          Write to the `user` config (default), or to the
                             trusted project's `.servo.json`
      --description TEXT     The server's line in the command index
  -e, --env KEY=VALUE        Set an environment variable for the program
      --env-secret KEY=SECRET
                             Set one from a stored secret
  -t, --type TYPE            `stdio`, `http` (Streamable HTTP), or `sse` (legacy
                             HTTP+SSE); `http` when --url is given
  -u, --url URL              The server's address
      --insecure             Allow a plain http URL, for a trusted local server
  -H, --header NAME=VALUE    Send a header with every request
      --header-secret NAME=SECRET
                             Send a header whose value is a stored secret
      --oauth-client-id ID   Use a pre-registered OAuth client
      --oauth-client-secret SECRET
                             The stored secret holding that client's secret
      --oauth-scope SCOPE    Ask for an OAuth scope (repeatable)
      --oauth-callback-port PORT
                             Listen for the login callback on this port
";

pub(crate) const MCP_ADD_JSON_HELP: &str = "\
Usage: servo mcp add-json [<name>] <json|-> [options]

Add a server from the JSON that its documentation gives: one server's object, or an
`mcpServers` object that holds one server, whose name is used when <name> is left
out. An object with a `url` and no `type` is an `http` server. The entry is checked
and written as `servo mcp add` does it, and a field Servo does not have is refused.

A value in the JSON is written to the config as it stands. Keep a secret out of it:
store it with `servo secret set <name>`, and write `{ \"secret\": \"<name>\" }` where
the value goes.

Arguments:
  <name>    What to call the server, in place of the name in `mcpServers`
  <json>    The JSON as one quoted word. `-` reads it from stdin.

Options:
  -s, --scope SCOPE    Write to the `user` config (default), or to the trusted
                       project's `.servo.json`
";

pub(crate) const MCP_RM_HELP: &str = "\
Usage: servo mcp rm <name> [options]

Remove a server from the config, keeping the file's comments and formatting. In
project scope that is the nearest project file that defines it. When no other file
still defines the name, its stored OAuth login is deleted too. The server stops
with the next session, or after `/reload` in a running one. Aliases: `remove`,
`delete`.

Options:
  -s, --scope SCOPE    Remove from the `user` config (default), or from the project's
                       `.servo.json`
";

pub(crate) const MCP_LOGIN_HELP: &str = "\
Usage: servo mcp login <name>

Log in to a remote (`http` or `sse`) server with OAuth: print the authorization
URL, open it in the browser, and wait up to five minutes for the callback. The
credentials are stored in the secret store as `mcp/<name>`. Refused for a stdio
server.
";

pub(crate) const MCP_LOGOUT_HELP: &str = "\
Usage: servo mcp logout <name>

Delete a server's stored OAuth login and keep its entry in the config. Without a
login it says so, and exits 0. The service may still list the access it gave Servo:
only the service can revoke that, in its own settings.
";

pub(crate) const MCP_APPROVE_HELP: &str = "\
Usage: servo mcp approve <name>

Approve one MCP server defined in the trusted project's config. Approval covers
that exact anchored definition; any change to the server's definition invalidates
it. A project server does not start, connect, or log in until it is approved.
User-scoped servers are always approved and need no approval.
";

pub(crate) const VOICE_HELP: &str = "\
Usage: servo voice <cmd>

Voice input's downloads. Speak into the prompt field with /voice in a session.

Sub-commands:
  rm    Remove the model and the program that runs it (aliases: remove, delete)
";

pub(crate) const VOICE_RM_HELP: &str = "\
Usage: servo voice rm

Remove the model that voice input downloaded, and the program that runs it, which
gives back about 700 MB for each model. Using /voice asks to download them again.
Aliases: `remove`, `delete`.
";

pub(crate) const CONFIG_HELP: &str = "\
Usage: servo config <cmd>

Read and write the user config file: `~/.servo/config.json`, or `$SERVO_CONFIG`.
Without a command, list the keys the file sets. With `--resolved`, `ls` and `get`
read every layer instead: project files, the environment, and `-c` too. A project's
`.servo.json` is never written here.

Sub-commands:
  get <key> [options]    Print the value the user config sets at a key
  set <key> <value>      Set a key, keeping comments and formatting
  ls [options]           List every key the user config sets (alias: list)
  unset <key>            Remove a key
  edit                   Open the user config in $VISUAL or $EDITOR

A key is dot-separated, such as `tui.bash_verbosity`. Quote a name that holds a
dot, `providers.openai.models.\"gpt-4.1\".context_window`, or bracket it,
`providers.openai.models[gpt-4.1].context_window`.
";

pub(crate) const CONFIG_GET_HELP: &str = "\
Usage: servo config get <key> [options]

Print the value the user config file sets at <key>: a string as it is, anything
else as JSON. Exits 1 with no output when the file does not set the key, and 2
when this build does not read that key.

Options:
  --resolved    Print the value in force in this folder, whichever layer sets it,
                and say on stderr what set it. `-c` before `config` counts.
";

pub(crate) const CONFIG_SET_HELP: &str = "\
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

pub(crate) const CONFIG_LIST_HELP: &str = "\
Usage: servo config ls [options]

List every key the user config file sets, with its value as JSON. Project files,
the environment, and `-c` are shown only with `--resolved`. Aliases: `list`.

Options:
      --resolved    List every key that any layer sets in this folder, with the value
                    in force and its source: a file, an environment variable, or
                    `-c`, which goes before `config`. What a project that is not
                    trusted sets is listed as waiting for trust. Defaults are not
                    listed.
  -j, --json        Print one JSON object per key, with `key` and `value`, and with
                    `--resolved` also `source` and `waits_for_trust`
";

pub(crate) const CONFIG_UNSET_HELP: &str = "\
Usage: servo config unset <key>

Remove <key> from the user config file, keeping everything else as it is written.
The block it was in stays, even when it is left empty. Validated and reported as
`servo config set` is; a key the file does not set is left alone.
";

pub(crate) const CONFIG_EDIT_HELP: &str = "\
Usage: servo config edit

Open a copy of the user config file in $VISUAL, or $EDITOR when that is unset, and
write it back when the editor exits 0 and the result is valid. A nonzero exit
leaves the config untouched. A result that does not validate, or a config that
changed while you edited, is refused too, and the draft is kept where the hint
says. Then it says when a running servo applies each changed key.
";

/// `help [command]`, where the command names a [`HelpTopic`].
pub(crate) fn help_args(line: &mut Line<'_>) -> Result<Command, Fail> {
    let parser = &mut *line.parser;
    let mut topic = HelpTopic::Root;
    while let Some(arg) = parser.next()? {
        let name = match arg {
            Value(value) => value
                .into_string()
                .map_err(|_| Fail::new("arguments have to be text", "see servo --help"))?,
            other => return Err(other.unexpected().into()),
        };
        topic = match verbs::resolve(topic, &name) {
            Some(verb) => verb.topic,
            None if topic == HelpTopic::Root => {
                return Err(Fail::new(
                    format!("{name} is not a command"),
                    "the commands are listed by servo --help",
                ));
            }
            None => {
                return Err(Fail::new(
                    format!("{name} is not a subject of the command before it"),
                    "see servo --help for the commands that take a subject",
                ));
            }
        };
    }
    Ok(Command::Help(topic))
}

#[cfg(test)]
mod tests;
