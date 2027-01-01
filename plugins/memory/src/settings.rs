//! `memory` in the config.

use serde::Deserialize;
use servo_agent_plugin_sdk::{PluginConfig, Result};

/// Whose changes wait for the owner.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub(crate) enum Approve {
    /// Nobody's.
    #[default]
    None,
    /// The model's.
    Model,
    /// Those that reflection makes from a finished session.
    Reflection,
    Both,
}

impl Approve {
    pub(crate) fn models(self) -> bool {
        matches!(self, Self::Model | Self::Both)
    }

    pub(crate) fn reflections(self) -> bool {
        matches!(self, Self::Reflection | Self::Both)
    }
}

/// The settings as written.
#[derive(Debug, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Raw {
    /// Whose changes to memories wait until you approve them in `/memory`: `none`,
    /// `model` for those that the model makes, `reflection` for those learned from a finished
    /// session, or `both`. Some of reflection's always wait. Only your own config can set it.
    pub(crate) approve: Approve,
    /// Whether the model is reminded to save, at most twice in a session, when it has worked
    /// for a while and saved nothing. Only your own config can set it.
    pub(crate) remind: bool,
}

impl Default for Raw {
    fn default() -> Self {
        Self {
            approve: Approve::default(),
            remind: true,
        }
    }
}

impl Raw {
    pub(crate) fn read(config: &PluginConfig) -> Result<Self> {
        config.parse()
    }
}
