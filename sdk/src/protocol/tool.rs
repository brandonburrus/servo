use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The one name the model can call. See ADR-0001.
pub const BASH_TOOL_NAME: &str = "bash";

/// The default `timeout`, in seconds, also stated in the tool description.
pub const DEFAULT_TIMEOUT_S: u64 = 120;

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
const DESCRIPTION_PARAM: &str = "Required. One plain sentence, in the user's language, saying what this command \
does: active voice, and no echo of the command's text, flags or paths. The person often reads this without \
seeing the command, so it has to stand alone. Keep simple commands short (about 5-10 words), for example ls \
-> \"List files in this directory\" and git status -> \"Show working tree status\". Add context for commands \
that are hard to read at a glance, for example find . -name \"*.tmp\" -delete -> \"Find and delete temporary \
files recursively\".";

/// The `dir` parameter's guidance, kept apart so the schema and the test that
/// pins it read the same text.
const DIR_PARAM: &str = "Directory to run the command in. A path starting with / is absolute, `~` is your home \
directory, and anything else is relative to the session cwd. It must exist and be a directory, or the command is \
not run.";

/// The `shell` parameter's guidance.
const SHELL_PARAM: &str = "Name of a shell. Commands with the same name share a folder and exported variables. \
Omit to start clean.";

/// How the tool works. The system prompt states none of this: the tool definition
/// is what the model reads when it decides how to call it.
#[must_use]
pub fn bash_tool_description() -> &'static str {
    "Run a bash command and return its combined stdout and stderr, then the exit code.\n\n\
Each call is a fresh `bash -c` at the session cwd: nothing persists between calls, so chain dependent steps \
with `&&`. Pass `dir` to run somewhere else. Only calls that share a `shell` name keep their folder and \
exported variables, and never functions or aliases, such as the `deactivate` of a virtual environment. \
Commands run as the user who started servo. The process group is \
killed after `timeout` seconds. Output over the inline limit is truncated in the middle and the full text is \
saved to a file whose path the truncation marker names; read that file with bash. A long job survives the call \
if you detach it: `nohup CMD > LOG 2>&1 &`, then read LOG."
}

/// The only tool the model sees (`spec/tech/agent-loop.md`, "Bash tool").
///
/// `description` is required because the person often reads it without the
/// command, and it is recorded in `tool.started` for exactly that reason.
#[must_use]
pub fn bash_tool_schema() -> ToolDefinition {
    ToolDefinition {
        kind: ToolKind::Function,
        function: FunctionDefinition {
            name: BASH_TOOL_NAME.to_owned(),
            description: bash_tool_description().to_owned(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": {
                        "type": "string",
                        "description": "Bash command to run."
                    },
                    "description": {
                        "type": "string",
                        "description": DESCRIPTION_PARAM
                    },
                    "dir": {
                        "type": "string",
                        "description": DIR_PARAM
                    },
                    "timeout": {
                        "type": "integer",
                        "description": format!("Seconds before the command is killed. Default {DEFAULT_TIMEOUT_S}.")
                    },
                    "shell": {
                        "type": "string",
                        "description": SHELL_PARAM
                    }
                },
                "required": ["command", "description"]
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
    /// The tool list every request in this slice carries: exactly one tool.
    /// Adding a second one is a design change (ADR-0001).
    #[must_use]
    pub fn bash() -> Vec<Self> {
        vec![bash_tool_schema()]
    }
}

#[cfg(test)]
mod tests;
