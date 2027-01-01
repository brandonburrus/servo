//! What `plan` is configured with.

#[cfg(feature = "schema")]
use schemars::JsonSchema;
use serde::Deserialize;
use servo_agent_plugin_sdk::NarrowRule;

/// The plugin id, which is also the config entry it is switched off under.
pub const ID: &str = "plan";

/// How the owner works is not for a project to say.
pub(crate) const NARROW: &[NarrowRule] = &[NarrowRule::user_only("model_starts")];

/// Whether the model may start a plan by itself.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
pub(crate) enum ModelStarts {
    /// It does so before work that isn't trivial.
    #[default]
    Allow,
    /// It asks you first.
    Ask,
    /// Only you start one, with `/plan`.
    Never,
}

/// The block as written.
#[derive(Default, Deserialize)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Raw {
    /// Whether the model may start a plan by itself, before work that isn't trivial.
    pub(crate) model_starts: ModelStarts,
}
