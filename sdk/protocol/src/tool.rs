use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

/// The one name the model can call. See ADR-0001.
pub const BASH_TOOL_NAME: &str = "bash";

/// The default `timeout_s`, also stated in the tool description.
pub const DEFAULT_TIMEOUT_S: u64 = 120;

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

/// How the tool works. The system prompt states none of this: the tool definition
/// is what the model reads when it decides how to call it.
#[must_use]
pub fn bash_tool_description() -> &'static str {
    "Run a bash command and return its combined stdout and stderr, then the exit code.\n\n\
Each call is a fresh `bash -c` at the session cwd: nothing persists between calls, so chain dependent steps \
with `&&`. Commands run as the user who started servo. The process group is killed after `timeout_s` seconds. \
Output over the inline limit is truncated in the middle and the full text is saved to a file whose path the \
truncation marker names; read that file with bash. A long job survives the call if you detach it: \
`nohup CMD > LOG 2>&1 &`, then read LOG."
}

/// The only tool the model sees (`spec/tech-spec.md`, "Bash tool").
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
                    "timeout_s": {
                        "type": "integer",
                        "description": format!("Seconds before the command is killed. Default {DEFAULT_TIMEOUT_S}.")
                    }
                },
                "required": ["command", "description"]
            }),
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
                        "timeout_s": {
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
