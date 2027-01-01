//! Saying that a compaction is running, for as long as one is.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use servo_agent_plugin_sdk::StatusContribution;

/// What the person is shown in the conversation until the outcome takes its place.
pub(crate) const RUNNING: &str = "Compaction is running...";

/// How many compactions are running now, shared by everything that starts one and
/// the status that shows it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Activity(Arc<AtomicUsize>);

impl Activity {
    /// Count a compaction as running until the guard is dropped, which a cancelled
    /// command's is with everything else it held.
    pub(crate) fn begin(&self) -> Running {
        self.0.fetch_add(1, Ordering::Relaxed);
        Running(Arc::clone(&self.0))
    }
}

/// A compaction that is running.
#[derive(Debug)]
pub(crate) struct Running(Arc<AtomicUsize>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

impl StatusContribution for Activity {
    fn id(&self) -> &str {
        "compacting"
    }

    fn status(&self) -> Option<String> {
        (self.0.load(Ordering::Relaxed) > 0).then(|| "Compacting".to_owned())
    }
}

#[cfg(test)]
mod tests;
