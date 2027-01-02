//! The hooks that config sets, for a plugin that suggests one.
//!
//! The `hooks` plugin reads them, and contributes a [`HookSources`]. The others reach it through
//! [`ServiceHandle`](crate::ServiceHandle), which is empty when that plugin is off. The contract is
//! `spec/tech/reflection.md`.

use serde::{Deserialize, Serialize};

/// An entry of `hooks.handlers` that runs a program.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct CommandHook {
    /// The event as config spells it, such as `turn_end`.
    pub event: String,
    /// An absolute path, or the name of a program on `PATH`.
    pub command: String,
    pub args: Vec<String>,
}

impl CommandHook {
    #[must_use]
    pub fn new(event: impl Into<String>, command: impl Into<String>, args: Vec<String>) -> Self {
        Self {
            event: event.into(),
            command: command.into(),
            args,
        }
    }
}

/// What knows the hooks of this session.
pub trait HookSources: Send + Sync + 'static {
    /// The programs that run, but for those of Agent Plugins and those with a matcher.
    fn find(&self) -> Vec<CommandHook>;

    /// The same with those that have a matcher, which run only for some of their events.
    fn find_all(&self) -> Vec<CommandHook>;
}

crate::service::services!(dyn HookSources => "a finder of hooks");
