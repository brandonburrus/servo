//! Which files the owner keeps from being read into a prompt or copied, for a plugin that
//! does either because a file of the project says so.

use std::fmt;
use std::path::Path;
use std::sync::Arc;

type Closed = dyn Fn(&Path) -> bool + Send + Sync;

/// Whether a file is one that the model may not read by itself: a `read` rule of the
/// permissions asks about it or denies it, or the sandbox keeps it from commands, whether or
/// not one runs.
///
/// A host attaches it to the context that plugins register with
/// ([`HostContext::extension`](crate::HostContext::extension)).
#[derive(Clone)]
pub struct ClosedFiles(Arc<Closed>);

impl ClosedFiles {
    /// `closed` answers for an absolute path whose links have been followed.
    #[must_use]
    pub fn new(closed: impl Fn(&Path) -> bool + Send + Sync + 'static) -> Self {
        Self(Arc::new(closed))
    }

    /// Whether the file at `path` is closed. `path` is absolute, with its links followed.
    #[must_use]
    pub fn has(&self, path: &Path) -> bool {
        (self.0)(path)
    }
}

impl PartialEq for ClosedFiles {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl fmt::Debug for ClosedFiles {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ClosedFiles")
    }
}
