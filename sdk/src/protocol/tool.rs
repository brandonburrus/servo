use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The one name the model can call. See ADR-0001.
pub const BASH_TOOL_NAME: &str = "bash";

/// The default `timeout`, in seconds, unless `bash.default_timeout_s` sets another.
pub const DEFAULT_TIMEOUT_S: u64 = 120;

/// What happens to a call without a `timeout`, after how many seconds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum DefaultTimeout {
    /// It is killed.
    Kills(u64),
    /// It goes on as a background job.
    BecomesJob(u64),
}

impl Default for DefaultTimeout {
    fn default() -> Self {
        Self::Kills(DEFAULT_TIMEOUT_S)
    }
}

/// The arguments a `bash` call carries, as [`bash_tool_schema`] declares them.
///
/// The schema is a JSON document and this is its typed twin; the loop parses
/// with this so a malformed call is caught once, before anything runs.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct BashArgs {
    pub command: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// Seconds. `None` means [`DEFAULT_TIMEOUT_S`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<u64>,
    /// The named shell to run in. `None` starts clean.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shell: Option<String>,
}

/// The longest name a shell can have.
const LONGEST_SHELL_NAME: usize = 32;

impl BashArgs {
    #[must_use]
    pub fn new(
        command: String,
        description: String,
        dir: Option<String>,
        timeout: Option<u64>,
    ) -> Self {
        Self {
            command,
            description,
            dir,
            timeout,
            shell: None,
        }
    }

    /// The same call, in the shell called `shell`.
    #[must_use]
    pub fn with_shell(mut self, shell: Option<String>) -> Self {
        self.shell = shell;
        self
    }

    /// Whether `shell` is a name a shell can have, when there is one.
    #[must_use]
    pub fn has_valid_shell(&self) -> bool {
        self.shell.as_ref().is_none_or(|name| {
            (1..=LONGEST_SHELL_NAME).contains(&name.len())
                && name
                    .bytes()
                    .all(|c| matches!(c, b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_'))
        })
    }
}

/// What a `tool_after` hook records about a result, beside the text the model
/// reads. It is stored with the result and never sent to a provider, so a
/// plugin can rebuild what it knows from the transcript without trusting what a
/// command printed.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct OutputAnnotation {
    /// The plugin that recorded it. The host sets this.
    pub plugin: String,
    /// What `data` describes, in the plugin's own words.
    pub kind: String,
    pub data: Value,
}

impl OutputAnnotation {
    #[must_use]
    pub fn new(kind: impl Into<String>, data: Value) -> Self {
        Self {
            plugin: String::new(),
            kind: kind.into(),
            data,
        }
    }
}

/// A tool offered to the model, in the shape the Chat Completions wire uses.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ToolDefinition {
    #[serde(rename = "type")]
    pub kind: ToolKind,
    pub function: FunctionDefinition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum ToolKind {
    Function,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct FunctionDefinition {
    pub name: String,
    pub description: String,
    /// A JSON Schema object.
    pub parameters: Value,
}

/// The `description` parameter's guidance, kept apart so the schema and the test
/// that pins it read the same text.
const DESCRIPTION_PARAM: &str = "What the command does, in one plain sentence of about 5-10 words in the \
user's language, who often reads it without the command. Active voice, no flags or paths. For example, git \
status -> \"Show working tree status\".";

/// The same for a session without a shell, whose example is none of its commands.
const COMMAND_DESCRIPTION_PARAM: &str = "What the command does, in one plain sentence of about 5-10 words \
in the user's language, who often reads it without the command. Active voice, no flags.";

/// How the tool works without a shell. The system prompt lists the commands.
const COMMAND_TOOL_DESCRIPTION: &str = "Run one of your commands. Returns `exit=<code> <duration>`, then \
stdout and stderr merged.\n\n\
There is no shell behind it: a call is one command with its arguments, and no other program can be run. The \
command is stopped after `timeout` seconds. Long output is cut in the middle, and where all of it is kept, \
the marker there names the file.";

/// The `dir` parameter's guidance, kept apart so the schema and the test that
/// pins it read the same text.
const DIR_PARAM: &str = "Existing directory to run in: absolute, `~`, or relative to the session cwd. \
Default: the session cwd.";

/// The `shell` parameter's guidance.
const SHELL_PARAM: &str = "Name of a shell to share, such as `py`: lower-case letters, digits, `-`, `_`. \
Omit to start clean.";

/// How the tool works. The system prompt states none of this: the tool definition
/// is what the model reads when it decides how to call it.
#[must_use]
pub fn bash_tool_description(default: DefaultTimeout) -> String {
    let limit = match default {
        DefaultTimeout::Kills(_) => {
            "The command's process group is killed after `timeout` seconds.".to_owned()
        }
        DefaultTimeout::BecomesJob(seconds) => format!(
            "With `timeout`, the command's process group is killed after that many seconds. Without it, a \
command still running after {seconds} seconds goes on as a background job, and you are woken when it ends."
        ),
    };
    format!(
        "Run a bash command. Returns `exit=<code> <duration>`, then stdout and stderr merged.\n\n\
Each call is a fresh `bash -c` in the session cwd, with no stdin: nothing persists between calls, so chain \
dependent steps with `&&`. Calls that share a `shell` name keep their folder and exported variables, but not \
functions or aliases. {limit} Long output is cut in the middle, and the marker there names the file that holds \
all of it."
    )
}

/// The only tool the model sees (`spec/tech/agent-loop.md`, "Bash tool").
///
/// `description` is required because the person often reads it without the
/// command, and it is recorded in `tool.started` for exactly that reason. It comes
/// first because a model writes the arguments in the order they are listed in, so the
/// person can read it while the command is still being written.
///
/// `default` is what a call without a `timeout` gets.
#[must_use]
pub fn bash_tool_schema(default: DefaultTimeout) -> ToolDefinition {
    let timeout = match default {
        DefaultTimeout::Kills(seconds) => {
            format!("Seconds before the command is killed. Default {seconds}.")
        }
        DefaultTimeout::BecomesJob(_) => {
            "Seconds before the command is killed. Omit to let a long command go on as a job."
                .to_owned()
        }
    };
    ToolDefinition {
        kind: ToolKind::Function,
        function: FunctionDefinition {
            name: BASH_TOOL_NAME.to_owned(),
            description: bash_tool_description(default),
            parameters: json!({
                "type": "object",
                "properties": {
                    "description": {
                        "type": "string",
                        "description": DESCRIPTION_PARAM
                    },
                    "command": {
                        "type": "string",
                        "description": "Bash command to run."
                    },
                    "dir": {
                        "type": "string",
                        "description": DIR_PARAM
                    },
                    "timeout": {
                        "type": "integer",
                        "description": timeout
                    },
                    "shell": {
                        "type": "string",
                        "description": SHELL_PARAM
                    }
                },
                "required": ["description", "command"]
            }),
        },
    }
}

/// The tool where no shell is behind it, so that a call is one of the session's own commands.
///
/// It keeps the name and the arguments that still mean something, so a stored call reads the
/// same whichever session made it. `seconds` is what a call without a `timeout` gets.
fn command_tool_schema(seconds: u64) -> ToolDefinition {
    ToolDefinition {
        kind: ToolKind::Function,
        function: FunctionDefinition {
            name: BASH_TOOL_NAME.to_owned(),
            description: COMMAND_TOOL_DESCRIPTION.to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "description": {
                        "type": "string",
                        "description": COMMAND_DESCRIPTION_PARAM
                    },
                    "command": {
                        "type": "string",
                        "description": "Command to run, with its arguments."
                    },
                    "timeout": {
                        "type": "integer",
                        "description": format!("Seconds before the command is stopped. Default {seconds}.")
                    }
                },
                "required": ["description", "command"]
            }),
        },
    }
}

/// Resolve a bash call's `dir` argument against the session cwd.
///
/// A `dir` that starts with `/` is absolute, `~` and `~/…` expand to `home`,
/// anything else is appended to `cwd`. Only the bare `~` form expands: `~user`
/// stays a literal name, because resolving it would mean reading the password
/// database for a guess a shell would not necessarily agree with.
///
/// Expansion needs a home directory, so a caller that has none passes `None` and
/// `~` stays literal. Such a path almost never exists, so the call fails the
/// existence check rather than running somewhere unexpected.
#[must_use]
pub fn resolve_dir(cwd: &Path, dir: Option<&str>, home: Option<&Path>) -> PathBuf {
    match dir {
        None => cwd.to_path_buf(),
        Some(dir) if dir.starts_with('/') => PathBuf::from(dir),
        Some("~") => home.map_or_else(|| cwd.join("~"), Path::to_path_buf),
        Some(dir) => match (dir.strip_prefix("~/"), home) {
            (Some(rest), Some(home)) => home.join(rest),
            _ => cwd.join(dir),
        },
    }
}

impl ToolDefinition {
    /// The tool list a request carries: exactly one tool. Adding a second one is a
    /// design change (ADR-0001).
    #[must_use]
    pub fn bash() -> Vec<Self> {
        Self::bash_with_timeout(DefaultTimeout::default())
    }

    /// The same, stating what else a call without a `timeout` gets.
    #[must_use]
    pub fn bash_with_timeout(default: DefaultTimeout) -> Vec<Self> {
        vec![bash_tool_schema(default)]
    }

    /// The same where no shell is behind the tool, for calls that get `seconds`.
    #[must_use]
    pub fn commands_with_timeout(seconds: u64) -> Vec<Self> {
        vec![command_tool_schema(seconds)]
    }
}

#[cfg(test)]
mod tests;
