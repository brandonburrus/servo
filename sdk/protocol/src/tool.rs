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

#[must_use]
pub fn bash_tool_description() -> &'static str {
    "Run a bash command. Returns combined stdout/stderr and the exit code."
}

/// The only tool the model sees (`spec/tech-spec.md`, "Bash tool").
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
                    "timeout_s": {
                        "type": "integer",
                        "description": format!("Seconds before the command is killed. Default {DEFAULT_TIMEOUT_S}.")
                    }
                },
                "required": ["command"]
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
                "description": "Run a bash command. Returns combined stdout/stderr and the exit code.",
                "parameters": {
                    "type": "object",
                    "properties": {
                        "command": {
                            "type": "string",
                            "description": "Bash command to run."
                        },
                        "timeout_s": {
                            "type": "integer",
                            "description": "Seconds before the command is killed. Default 120."
                        }
                    },
                    "required": ["command"]
                }
            }
        });
        assert_eq!(serde_json::to_value(bash_tool_schema()).unwrap(), expected);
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
