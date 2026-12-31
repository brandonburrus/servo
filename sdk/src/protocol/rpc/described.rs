//! An agent that a program describes, in place of the config of the person who runs Servo.

use std::fmt;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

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
    /// The commands of Servo that it has, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<String>,
    /// The folders that its skills are in, each with one folder for a skill.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub skills: Vec<PathBuf>,
    /// Settings by their key, such as `memory.approve`. They are all the config there is.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub settings: Map<String, Value>,
    /// The shell it has. Without one, `bash` runs the commands of the agent and nothing else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<DescribedShell>,
    /// The key of its provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<SecretKey>,
}

impl DescribedAgent {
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
        with_shell => shell: Option<DescribedShell>,
        with_key => key: Option<SecretKey>,
    );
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
            subtools: Vec::new(),
        }
    }

    with_fields!(
        with_input => input: Map<String, Value>,
        with_asks => asks: bool,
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
