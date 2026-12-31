//! Which program an agent is, as the log and every surface have it.

use std::fmt;

use serde::{Deserialize, Serialize};

/// A program that can be an agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "kebab-case")]
#[non_exhaustive]
pub enum AgentProgram {
    ClaudeCode,
    Codex,
}

impl AgentProgram {
    /// Every one there is.
    pub const ALL: [Self; 2] = [Self::ClaudeCode, Self::Codex];

    /// What its agent is called.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ClaudeCode => "claude-code",
            Self::Codex => "codex",
        }
    }

    /// What the program is called.
    #[must_use]
    pub fn title(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude Code",
            Self::Codex => "Codex",
        }
    }

    /// The plan that can pay for its work.
    #[must_use]
    pub fn plan(self) -> &'static str {
        match self {
            Self::ClaudeCode => "Claude plan",
            Self::Codex => "ChatGPT plan",
        }
    }

    /// The one whose agent is called `name`.
    #[must_use]
    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|it| it.as_str() == name)
    }
}

impl fmt::Display for AgentProgram {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A program that is an agent, as the log records it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ProgramVersion {
    pub name: AgentProgram,
    pub version: String,
    /// Whether a plan of the owner pays for it, by what it says of its sign-in.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub on_plan: bool,
}

impl ProgramVersion {
    #[must_use]
    pub fn new(name: AgentProgram, version: impl Into<String>) -> Self {
        Self {
            name,
            version: version.into(),
            on_plan: false,
        }
    }

    #[must_use]
    pub fn with_on_plan(mut self, on_plan: bool) -> Self {
        self.on_plan = on_plan;
        self
    }

    /// Who pays for its work, in place of a cost.
    #[must_use]
    pub fn paid_by(&self) -> &'static str {
        match self.on_plan {
            true => self.name.plan(),
            false => "its own account",
        }
    }
}

/// A program that is an agent, for whoever lists it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct ProgramInfo {
    #[serde(flatten)]
    pub program: ProgramVersion,
    /// What the program calls its conversation, once it has said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// The tokens it says it used. Its plan pays for them, so no budget counts them.
    pub input_tokens: u64,
    pub output_tokens: u64,
}

impl ProgramInfo {
    #[must_use]
    pub fn new(program: ProgramVersion, session: Option<String>) -> Self {
        Self {
            program,
            session,
            input_tokens: 0,
            output_tokens: 0,
        }
    }

    #[must_use]
    pub fn with_tokens(mut self, input: u64, output: u64) -> Self {
        self.input_tokens = input;
        self.output_tokens = output;
        self
    }

    /// The command that opens its conversation in the program itself.
    #[must_use]
    pub fn opens_with(&self) -> Option<String> {
        let session = self.session.as_deref()?;
        Some(match self.program.name {
            AgentProgram::ClaudeCode => format!("claude --resume {session}"),
            AgentProgram::Codex => format!("codex resume {session}"),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_is_found_by_the_name_of_its_agent() {
        for program in AgentProgram::ALL {
            assert_eq!(AgentProgram::named(program.as_str()), Some(program));
            assert_eq!(
                serde_json::to_value(program).unwrap(),
                serde_json::json!(program.to_string())
            );
        }
        assert_eq!(AgentProgram::named("Codex"), None);
    }

    #[test]
    fn its_conversation_opens_with_its_own_command() {
        let info = |name, session: Option<&str>| {
            ProgramInfo::new(ProgramVersion::new(name, "1"), session.map(str::to_owned))
                .opens_with()
        };
        assert_eq!(info(AgentProgram::Codex, None), None);
        assert_eq!(
            info(AgentProgram::Codex, Some("a")).as_deref(),
            Some("codex resume a")
        );
        assert_eq!(
            info(AgentProgram::ClaudeCode, Some("b")).as_deref(),
            Some("claude --resume b")
        );
    }
}
