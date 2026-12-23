use serde::{Deserialize, Serialize};

/// What a prompt contribution may say about the session it is rendered into.
///
/// The prompt is built at session start, resume, and `/reload` (tech spec A5), so
/// every value here is fixed while a process holds the session: a contribution that renders something
/// time-varying would make two sessions look different for no reason, and the
/// prompt is hashed into `session.created`.
///
/// Paths are strings rather than `PathBuf` because the prompt is text and a
/// contribution may render it for a human as readily as for the model.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct PromptEnv {
    /// The operating system, as `std::env::consts::OS` names it, e.g. `macos`.
    pub os: String,
    /// The architecture, as `std::env::consts::ARCH` names it, e.g. `aarch64`.
    pub arch: String,
    /// The root the session's commands run in.
    pub workspace_root: String,
    /// The date the prompt was rendered, as `YYYY-MM-DD`: the day the session
    /// started, or the day it was last resumed or reloaded, because each of those
    /// renders the prompt again.
    pub date: String,
    /// The Servo commands the session offers, when the host said. A block about a
    /// command leaves itself out of a session that does not have it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commands: Option<Vec<String>>,
}

impl PromptEnv {
    /// Build the four values the base prompt states.
    pub fn new(
        os: impl Into<String>,
        arch: impl Into<String>,
        workspace_root: impl Into<String>,
        date: impl Into<String>,
    ) -> Self {
        Self {
            os: os.into(),
            arch: arch.into(),
            workspace_root: workspace_root.into(),
            date: date.into(),
            commands: None,
        }
    }

    /// The commands the session offers.
    #[must_use]
    pub fn with_commands(mut self, commands: Vec<String>) -> Self {
        self.commands = Some(commands);
        self
    }

    /// Whether the session offers `command`. A host that did not say is taken to.
    #[must_use]
    pub fn offers(&self, command: &str) -> bool {
        self.commands
            .as_ref()
            .is_none_or(|commands| commands.iter().any(|offered| offered == command))
    }
}

#[cfg(test)]
mod tests;
