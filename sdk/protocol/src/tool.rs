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
pub struct BashArgs {
    pub command: String,
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dir: Option<String>,
    /// Seconds. `None` means [`DEFAULT_TIMEOUT_S`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout: Option<u64>,
}

/// A tool offered to the model, in the shape the Chat Completions wire uses.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ToolDefinition {
    #[serde(rename = "type")]
    pub kind: ToolKind,
    pub function: FunctionDefinition,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolKind {
    Function,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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

/// How the tool works. The system prompt states none of this: the tool definition
/// is what the model reads when it decides how to call it.
#[must_use]
pub fn bash_tool_description() -> &'static str {
    "Run a bash command and return its combined stdout and stderr, then the exit code.\n\n\
Each call is a fresh `bash -c` at the session cwd: nothing persists between calls, so chain dependent steps \
with `&&`. Pass `dir` to run somewhere else. Commands run as the user who started servo. The process group is \
killed after `timeout` seconds. Output over the inline limit is truncated in the middle and the full text is \
saved to a file whose path the truncation marker names; read that file with bash. A long job survives the call \
if you detach it: `nohup CMD > LOG 2>&1 &`, then read LOG."
}

/// The only tool the model sees (`spec/tech/agent-loop.md`, "Bash tool").
///
/// `description` is required because the person often reads it without the
/// command, and it is recorded in `tool.started` for exactly that reason.
///
/// The first slice omits `session`: offering a field that always errors would
/// mislead the model, and persistent shells arrive with the shell manager.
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
mod tests {
    use super::*;

    /// The spec's JSON is the contract the model sees, so drift here is a wire
    /// change, not a refactor.
    #[test]
    fn bash_schema_matches_the_spec() {
        let expected = json!({
            "type": "function",
            "function": {
                "name": "bash",
                "description": bash_tool_description(),
                "parameters": {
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
                            "description": "Seconds before the command is killed. Default 120."
                        }
                    },
                    "required": ["command", "description"]
                }
            }
        });
        assert_eq!(serde_json::to_value(bash_tool_schema()).unwrap(), expected);
    }

    #[test]
    fn dir_is_optional_and_timeout_is_in_seconds() {
        let schema = serde_json::to_value(bash_tool_schema()).unwrap();
        let parameters = &schema["function"]["parameters"];
        assert_eq!(parameters["properties"]["dir"]["type"], "string");
        assert_eq!(parameters["properties"]["timeout"]["type"], "integer");
        assert!(
            parameters["properties"]["timeout_s"].is_null(),
            "the argument is `timeout`; the unit lives in its description"
        );
        assert!(
            !parameters["required"]
                .as_array()
                .expect("required is an array")
                .iter()
                .any(|name| name == "dir"),
            "dir is optional"
        );
    }

    const CWD: &str = "/work/repo";
    const HOME: &str = "/home/u";

    fn resolved(dir: Option<&str>) -> PathBuf {
        resolve_dir(Path::new(CWD), dir, Some(Path::new(HOME)))
    }

    #[test]
    fn a_dir_that_starts_with_a_slash_is_absolute() {
        assert_eq!(resolved(None), PathBuf::from(CWD));
        assert_eq!(resolved(Some("/tmp/x")), PathBuf::from("/tmp/x"));
    }

    #[test]
    fn a_relative_dir_is_appended_to_the_cwd() {
        assert_eq!(
            resolved(Some("crates/core")),
            PathBuf::from("/work/repo/crates/core")
        );
        assert_eq!(
            resolved(Some("../other")),
            PathBuf::from("/work/repo/../other")
        );
        assert_eq!(resolved(Some("")), PathBuf::from(CWD));
    }

    #[test]
    fn a_leading_tilde_expands_to_the_home_directory() {
        assert_eq!(resolved(Some("~")), PathBuf::from(HOME));
        assert_eq!(resolved(Some("~/src")), PathBuf::from("/home/u/src"));
    }

    /// `~user` is left alone: resolving it means reading another user's home out
    /// of the password database, and a shell would not necessarily agree.
    #[test]
    fn another_users_tilde_is_not_expanded() {
        assert_eq!(
            resolved(Some("~root/src")),
            PathBuf::from("/work/repo/~root/src")
        );
    }

    /// Without a home directory there is nothing to expand to, so the path stays
    /// literal and later fails the existence check instead of guessing.
    #[test]
    fn a_tilde_without_a_home_stays_literal() {
        let cwd = Path::new(CWD);
        assert_eq!(
            resolve_dir(cwd, Some("~"), None),
            PathBuf::from("/work/repo/~")
        );
        assert_eq!(
            resolve_dir(cwd, Some("~/src"), None),
            PathBuf::from("/work/repo/~/src")
        );
    }

    /// The label is what a person reads instead of the command, so it may not be
    /// optional.
    #[test]
    fn description_is_required() {
        let schema = serde_json::to_value(bash_tool_schema()).unwrap();
        let required = schema["function"]["parameters"]["required"]
            .as_array()
            .expect("required is an array")
            .clone();
        assert!(
            required.iter().any(|name| name == "description"),
            "{required:?}"
        );
    }

    #[test]
    fn offers_exactly_one_tool() {
        let tools = ToolDefinition::bash();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].function.name, BASH_TOOL_NAME);
    }

    /// `session` is the one deliberate deviation from the spec's schema.
    #[test]
    fn omits_the_session_parameter() {
        let schema = serde_json::to_value(bash_tool_schema()).unwrap();
        assert!(schema["function"]["parameters"]["properties"]["session"].is_null());
    }
}
