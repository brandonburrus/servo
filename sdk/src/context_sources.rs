//! Which files a project tells agents how to work with, for a plugin that suggests changes to
//! them.
//!
//! The `context_files` plugin knows them, because it loads them, and contributes a
//! [`ContextSources`]. The others reach it through [`ContextSourcesHandle`], which is empty
//! when that plugin is off. The contract is `spec/tech/reflection.md`.

use std::fmt;
use std::path::Path;
use std::sync::{Arc, OnceLock};

/// One way that a project tells agents how to work, such as its `AGENTS.md` files.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ContextStrategy {
    /// What a person knows it as, such as `AGENTS.md` or `Copilot`.
    pub name: String,
    /// The lines of text in its files, without blank ones and front matter.
    pub lines: usize,
    /// Whether it holds enough of the project's instructions to get new ones.
    pub is_main: bool,
    /// The files that hold its text, by their path in the project.
    pub files: Vec<String>,
}

impl ContextStrategy {
    #[must_use]
    pub fn new(name: impl Into<String>, lines: usize, files: Vec<String>) -> Self {
        Self {
            name: name.into(),
            lines,
            is_main: false,
            files,
        }
    }

    with_fields!(with_is_main => is_main: bool);
}

/// How a project tells agents how to work.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProjectContext {
    /// The strategies in use, the heaviest first.
    pub strategies: Vec<ContextStrategy>,
    /// Files that say they are generated. A change to one would be undone.
    pub generated: Vec<String>,
    /// Files for agents that Servo does not load.
    pub not_loaded: Vec<String>,
    /// Files that are longer than what is loaded of one, so that their end is not.
    pub too_long: Vec<String>,
}

impl ProjectContext {
    #[must_use]
    pub fn new(strategies: Vec<ContextStrategy>) -> Self {
        Self {
            strategies,
            ..Self::default()
        }
    }

    with_fields!(
        with_generated => generated: Vec<String>,
        with_not_loaded => not_loaded: Vec<String>,
        with_too_long => too_long: Vec<String>,
    );
}

/// A change to one file of a project.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct ContextDraft {
    /// Its path in the project, with `/` between the parts.
    pub path: String,
    /// What it says now. `None` when it is not there.
    pub old: Option<String>,
    pub new: String,
}

impl ContextDraft {
    #[must_use]
    pub fn new(path: impl Into<String>, old: Option<String>, new: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            old,
            new: new.into(),
        }
    }
}

/// Why no line can be added.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum NoDraft {
    /// Every file that would get it says it already.
    Said,
    /// This file has as many lines as are loaded of it.
    Full(String),
    /// No file here can get it, such as when all are generated or turned off.
    Nowhere,
}

/// What knows the context files of a project. It reads the disk and runs git, so it is not
/// called where that holds something up.
pub trait ContextSources: Send + Sync + 'static {
    /// What there is in the project at `root` now.
    fn find(&self, root: &Path) -> ProjectContext;

    /// The change that adds `line` to every main strategy, in the form of each. It is for the
    /// whole project, or for the files in `folder`. Nothing is written.
    fn add(
        &self,
        root: &Path,
        line: &str,
        folder: Option<&str>,
    ) -> Result<Vec<ContextDraft>, NoDraft>;
}

/// Where a plugin finds the [`ContextSources`] once every plugin has registered.
#[derive(Clone, Default)]
pub struct ContextSourcesHandle(Arc<OnceLock<Option<Arc<dyn ContextSources>>>>);

impl ContextSourcesHandle {
    /// A handle that already has `sources` behind it.
    #[cfg(any(feature = "host", test))]
    #[must_use]
    pub fn of(sources: Arc<dyn ContextSources>) -> Self {
        let handle = Self::default();
        handle.provide(Some(sources));
        handle
    }

    /// The sources, or `None` when no plugin loads context files.
    #[must_use]
    pub fn sources(&self) -> Option<Arc<dyn ContextSources>> {
        self.0.get().cloned().flatten()
    }

    /// Fill it. The host does this once, when every plugin has registered.
    #[cfg(any(feature = "host", test))]
    pub fn provide(&self, sources: Option<Arc<dyn ContextSources>>) {
        let _ = self.0.set(sources);
    }
}

/// Two handles are the same when they were cloned from one.
impl PartialEq for ContextSourcesHandle {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for ContextSourcesHandle {}

impl fmt::Debug for ContextSourcesHandle {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ContextSourcesHandle")
            .field("provided", &self.sources().is_some())
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handle_is_empty_until_the_host_fills_it() {
        let handle = ContextSourcesHandle::default();
        assert!(handle.sources().is_none());
        assert_eq!(
            format!("{handle:?}"),
            "ContextSourcesHandle { provided: false }"
        );
        handle.provide(None);
        assert_eq!(handle, handle.clone());
        assert_ne!(handle, ContextSourcesHandle::default());
    }
}
