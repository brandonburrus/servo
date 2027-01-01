//! What the plugin is doing with git that takes long enough to be worth saying.

use std::sync::atomic::{AtomicUsize, Ordering};

use servo_agent_plugin_sdk::StatusContribution;

/// Worktrees being added and removed in this process. Held here rather than by
/// the plugin, because the host runs both through [`crate::git`] without one.
pub(crate) static ACTIVITY: Activity = Activity::new();

pub(crate) struct Activity {
    adding: AtomicUsize,
    removing: AtomicUsize,
}

/// Counts one piece of work until it is dropped.
pub(crate) struct Busy<'a>(&'a AtomicUsize);

impl Drop for Busy<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

impl Activity {
    const fn new() -> Self {
        Self {
            adding: AtomicUsize::new(0),
            removing: AtomicUsize::new(0),
        }
    }

    pub(crate) fn adding(&self) -> Busy<'_> {
        self.adding.fetch_add(1, Ordering::Relaxed);
        Busy(&self.adding)
    }

    pub(crate) fn removing(&self) -> Busy<'_> {
        self.removing.fetch_add(1, Ordering::Relaxed);
        Busy(&self.removing)
    }

    fn label(&self) -> Option<&'static str> {
        if self.adding.load(Ordering::Relaxed) > 0 {
            Some("Creating a worktree")
        } else if self.removing.load(Ordering::Relaxed) > 0 {
            Some("Removing worktree")
        } else {
            None
        }
    }
}

/// [`ACTIVITY`] as the status a surface shows.
pub(crate) struct Status;

impl StatusContribution for Status {
    fn id(&self) -> &str {
        "activity"
    }

    fn status(&self) -> Option<String> {
        ACTIVITY.label().map(str::to_owned)
    }
}

#[cfg(test)]
mod tests;
