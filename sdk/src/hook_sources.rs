//! The hooks that config sets, for a plugin that suggests one.
//!
//! The `hooks` plugin reads them, and contributes a [`HookSources`]. The others reach it through
//! [`HookSourcesHandle`], which is empty when that plugin is off. The contract is
//! `spec/tech/reflection.md`.

use std::fmt;
use std::sync::{Arc, OnceLock};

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
}

/// Where a plugin finds the [`HookSources`] once every plugin has registered.
#[derive(Clone, Default)]
pub struct HookSourcesHandle(Arc<OnceLock<Option<Arc<dyn HookSources>>>>);

impl HookSourcesHandle {
    /// A handle that already has `sources` behind it.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn of(sources: Arc<dyn HookSources>) -> Self {
        let handle = Self::default();
        handle.provide(Some(sources));
        handle
    }

    /// The sources, or `None` when no plugin runs hooks.
    #[must_use]
    pub fn sources(&self) -> Option<Arc<dyn HookSources>> {
        self.0.get().cloned().flatten()
    }

    /// Fill it. The host does this once, when every plugin has registered.
    #[cfg(any(feature = "host", test))]
    pub fn provide(&self, sources: Option<Arc<dyn HookSources>>) {
        let _ = self.0.set(sources);
    }
}

/// Two handles are the same when they were cloned from one.
impl PartialEq for HookSourcesHandle {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for HookSourcesHandle {}

impl fmt::Debug for HookSourcesHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HookSourcesHandle")
            .field("provided", &self.sources().is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handle_is_empty_until_the_host_fills_it() {
        let handle = HookSourcesHandle::default();
        assert!(handle.sources().is_none());
        let shown = "HookSourcesHandle { provided: false }";
        assert_eq!(format!("{handle:?}"), shown);
        handle.provide(None);
        assert_eq!(handle, handle.clone());
        assert_ne!(handle, HookSourcesHandle::default());
    }
}
