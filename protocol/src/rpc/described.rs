//! An agent that a program describes, in place of the config of the person who runs Servo.

use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::super::connection::GivenServer;
use crate::SpendLimits;

/// What a session is when a program builds it: nothing of the config, skills, hooks, memory, and
/// MCP servers of the person or of a project is read, and a command is there because it is on a
/// list of this.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DescribedAgent {
    /// The model it runs on, as `provider/model`.
    pub model: String,
    /// What the model reads first, in place of Servo's own introduction.
    #[serde(default)]
    pub instructions: String,
    /// The commands of the program, which run in it. The app offers to run them with
    /// [`OfferCommands`](super::super::connection::OfferCommands).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<DescribedTool>,
    /// The commands of Servo that it has, by name. Those that need to know more are not among
    /// them: they come with `memory`, `subagents`, `web`, and `mcp_servers`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<String>,
    /// The folders that its skills are in, each with one folder for a skill.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<PathBuf>,
    /// Settings by their key, such as `memory.approve`. They are all the config there is.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub settings: Map<String, Value>,
    /// Whose notes its `memory` command has.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory: Option<DescribedMemory>,
    /// The agents that it can start with its `agent` command.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subagents: Vec<DescribedSubagent>,
    /// The commands, its tools among them, that only its `subagents` have. It is not offered them
    /// itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only_below: Vec<String>,
    /// Where the program wants to be asked, with
    /// [`RunHook`](super::super::connection::RunHook). It holds for the `subagents` too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hooks: Vec<DescribedHook>,
    /// What it reads of the web with `fetch` and `search`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub web: Option<DescribedWeb>,
    /// The MCP servers whose tools it has, each as one command.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mcp_servers: Vec<GivenServer>,
    /// Whether it reads the `AGENTS.md` of its workspace first.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub context_files: bool,
    /// The shell it has, whose folder is an empty one when nothing is said of it.
    #[serde(default)]
    pub shell: DescribedShell,
    /// The key of its provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<SecretKey>,
}

impl DescribedAgent {
    /// Whether it has the command of Servo with this name, of those that go by name.
    #[must_use]
    pub fn has_command(&self, name: &str) -> bool {
        self.commands.iter().any(|command| command == name)
    }

    /// Whether it starts what goes on by itself, so that it can wait for that.
    #[must_use]
    pub fn has_to_wait(&self) -> bool {
        self.has_command("job") || !self.subagents.is_empty()
    }

    #[must_use]
    pub fn new(model: impl Into<String>, instructions: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            instructions: instructions.into(),
            ..Self::default()
        }
    }

    with_fields!(
        with_tools => tools: Vec<DescribedTool>,
        with_commands => commands: Vec<String>,
        with_skills => skills: Vec<PathBuf>,
        with_settings => settings: Map<String, Value>,
        with_memory => memory: Option<DescribedMemory>,
        with_subagents => subagents: Vec<DescribedSubagent>,
        with_only_below => only_below: Vec<String>,
        with_hooks => hooks: Vec<DescribedHook>,
        with_web => web: Option<DescribedWeb>,
        with_mcp_servers => mcp_servers: Vec<GivenServer>,
        with_context_files => context_files: bool,
        with_shell => shell: DescribedShell,
        with_key => key: Option<SecretKey>,
    );
}

/// A place where the program of an agent is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DescribedHook {
    ToolBefore,
    ToolAfter,
    ModelBefore,
}

/// Which notes the `memory` command of an agent has: those of one user, or those that all its
/// sessions share. No session sees any other.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DescribedMemory {
    /// Who the notes are about, by any text that the program knows them by. Without it all
    /// sessions share them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
}

impl DescribedMemory {
    #[must_use]
    pub fn new(user: Option<String>) -> Self {
        Self { user }
    }
}

/// An agent that another one can start. It works with the tools and the shell of the one that
/// starts it, in a conversation of its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DescribedSubagent {
    /// What the model starts it by.
    pub name: String,
    /// What it is for, which the model reads to choose one.
    pub about: String,
    /// What it reads first.
    pub instructions: String,
    /// The model it runs on, as `provider/model`, when it is another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// The commands it has of those that the agent above it has. Absent for all but `agent`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commands: Option<Vec<String>>,
    /// The most that each may use. The limits of the run hold for all agents together.
    #[serde(default, skip_serializing_if = "SpendLimits::is_empty")]
    pub limits: SpendLimits,
    /// Whether its shell cannot write in the workspace.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
}

impl DescribedSubagent {
    #[must_use]
    pub fn new(
        name: impl Into<String>,
        about: impl Into<String>,
        instructions: impl Into<String>,
    ) -> Self {
        Self {
            name: name.into(),
            about: about.into(),
            instructions: instructions.into(),
            model: None,
            commands: None,
            limits: SpendLimits::default(),
            read_only: false,
        }
    }

    with_fields!(
        with_model => model: Option<String>,
        with_commands => commands: Option<Vec<String>>,
        with_limits => limits: SpendLimits,
        with_read_only => read_only: bool,
    );
}

/// What an agent reads of the web.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DescribedWeb {
    /// The hosts that `fetch` opens, as `example.com`, `example.com:443`, or `*.example.com`.
    /// Absent for every public one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_hosts: Option<Vec<String>>,
    /// Who answers `search`. Without it there is no such command.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub search: Option<DescribedSearch>,
}

impl DescribedWeb {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    with_fields!(
        with_allow_hosts => allow_hosts: Option<Vec<String>>,
        with_search => search: Option<DescribedSearch>,
    );
}

/// A service that searches the web.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "service", rename_all = "snake_case")]
#[non_exhaustive]
pub enum DescribedSearch {
    Exa {
        key: SecretKey,
    },
    Firecrawl {
        key: SecretKey,
    },
    Tavily {
        key: SecretKey,
    },
    /// A server of the program's own.
    Searxng {
        url: String,
    },
}

/// What a shell of an agent reaches: the programs of the system, the folder it works in, and one
/// for temporary files.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DescribedShell {
    /// The folder it works in, which is also that of the session. Without one the session is a
    /// chat, with an empty folder of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<PathBuf>,
    /// Whether it cannot write there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub read_only: bool,
    /// The hosts it reaches, as `example.com`, `example.com:443`, or `*.example.com`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allow_hosts: Vec<String>,
    /// Whether it runs without a sandbox, with everything that the user of the program can do.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unsandboxed: bool,
    /// The home folder of whoever runs the program, where keys and the like stay closed also
    /// when the workspace is above them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub home: Option<PathBuf>,
}

impl DescribedShell {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    with_fields!(
        with_workspace => workspace: Option<PathBuf>,
        with_read_only => read_only: bool,
        with_allow_hosts => allow_hosts: Vec<String>,
        with_unsandboxed => unsandboxed: bool,
        with_home => home: Option<PathBuf>,
    );
}

/// A command that runs in the program that described the agent.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct DescribedTool {
    /// Its name in `bash`: `^[a-z][a-z0-9-]{1,31}$`.
    pub name: String,
    /// What it is for, in one line for the list and the rest for its help.
    pub about: String,
    /// The JSON Schema of what it takes, which is an object.
    #[serde(default)]
    pub input: Map<String, Value>,
    /// Whether the user is asked before each call.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub asks: bool,
    /// Whether it changes nothing, so that nobody has to be asked about it and a read-only
    /// session has it too.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reads: bool,
    /// Its subcommands. With any, it takes nothing itself.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subtools: Vec<DescribedTool>,
}

impl DescribedTool {
    #[must_use]
    pub fn new(name: impl Into<String>, about: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            about: about.into(),
            input: Map::new(),
            asks: false,
            reads: false,
            subtools: Vec::new(),
        }
    }

    with_fields!(
        with_input => input: Map<String, Value>,
        with_asks => asks: bool,
        with_reads => reads: bool,
        with_subtools => subtools: Vec<DescribedTool>,
    );
}

/// A key, which no debug output shows.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(transparent)]
pub struct SecretKey(String);

impl SecretKey {
    #[must_use]
    pub fn new(key: impl Into<String>) -> Self {
        Self(key.into())
    }

    /// The key itself.
    #[must_use]
    pub fn reveal(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SecretKey(..)")
    }
}
