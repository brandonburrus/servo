//! Where a value Servo resolved about a model came from.

use servo_agent_plugin_sdk::ReasoningEffort;

/// Who said a model takes a level, a kind of input, or a window of some size.
///
/// The order is the order they are believed in: the first that says anything about
/// a value settles it, except where [`ReasoningProfile`](super::ReasoningProfile)
/// says that two are compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum FactSource {
    /// The config declares it. Nothing overrides that.
    Declared,
    /// The endpoint's own list of models states it.
    Endpoint,
    /// The endpoint rejected it when the owner had it tried.
    Probe,
    /// The models.dev catalog lists it.
    Catalog,
}

impl FactSource {
    /// The source in the words a message uses, after "from" or "according to".
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Declared => "your config",
            Self::Endpoint => "the provider's model list",
            Self::Probe => "a probe of the provider",
            Self::Catalog => "the models.dev catalog",
        }
    }
}

impl std::fmt::Display for FactSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// A level someone else published, when it is one: a short plain word. It is
/// printed, sent, and offered to a person, so anything else is dropped.
pub(crate) fn published_level(value: &str) -> Option<ReasoningEffort> {
    let plain = value.len() <= 32
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    ReasoningEffort::parse(value).ok().filter(|_| plain)
}
