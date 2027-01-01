//! What the session and everything below it spent, asked of the plugin that keeps count.
//!
//! The session's owner asks while a turn runs, so this is a cell that the session, its
//! handle, and a reload share, as [`ChangeSources`](crate::ChangeSources) is.

use std::fmt;
use std::panic::AssertUnwindSafe;
use std::sync::{Arc, PoisonError, RwLock};

use futures::FutureExt as _;
use servo_agent_plugin_sdk::{Error, Result, SessionOps, SpendingReport, SpendingSource};

/// The source of the enabled plugins, which a reload replaces. The first one is asked.
#[derive(Clone, Default)]
pub struct SpendingSources(Arc<RwLock<Option<Arc<dyn SpendingSource>>>>);

impl fmt::Debug for SpendingSources {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let first = self.kept();
        let id = first.as_ref().map(|source| source.id());
        f.debug_tuple("SpendingSources").field(&id).finish()
    }
}

impl SpendingSources {
    #[must_use]
    pub fn new(source: Option<Arc<dyn SpendingSource>>) -> Self {
        let cell = Self::default();
        cell.set(source);
        cell
    }

    /// Ask `source` from now on.
    pub fn set(&self, source: Option<Arc<dyn SpendingSource>>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = source;
    }

    fn kept(&self) -> Option<Arc<dyn SpendingSource>> {
        self.0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// What `session` and everything below it spent, or `None` when nothing keeps count.
    pub(crate) async fn report(&self, session: &dyn SessionOps) -> Result<Option<SpendingReport>> {
        let Some(source) = self.kept() else {
            return Ok(None);
        };
        AssertUnwindSafe(source.report(session))
            .catch_unwind()
            .await
            .map_err(|_| Error::Other("the plugin that keeps count failed".to_owned()))?
            .map(Some)
    }
}

#[cfg(test)]
mod tests;
