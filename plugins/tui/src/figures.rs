//! What the session and its agents spent, and the lines the session changed, as numbers for
//! the title row.

use servo_agent_sdk::ChangeSet;

/// The numbers. What is not known is absent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Figures {
    /// What the session and everything below it cost, in the units of
    /// [`COST_UNITS_PER_USD`](servo_agent_sdk::COST_UNITS_PER_USD). Absent before the first
    /// reply, and with a model that has no known price.
    pub(crate) cost: Option<u64>,
    /// The cost limit of the session, in the same units.
    pub(crate) cost_limit: Option<u64>,
    /// Absent when nothing changed, or when it cannot be told.
    pub(crate) lines: Option<Lines>,
}

/// What changed in the session.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct Lines {
    pub(crate) added: u64,
    pub(crate) removed: u64,
    pub(crate) files: usize,
}

impl Lines {
    /// How much `set` changes, or nothing when that is no file.
    pub(crate) fn of(set: &ChangeSet) -> Option<Self> {
        let mut lines = Self {
            files: set.files.len(),
            ..Self::default()
        };
        // A binary file has no lines, and is a file that changed all the same.
        for counts in set.files.iter().filter_map(|file| file.counts) {
            lines.added = lines.added.saturating_add(counts.added);
            lines.removed = lines.removed.saturating_add(counts.removed);
        }
        (lines.files > 0).then_some(lines)
    }
}

/// How often something happened that the figures may have changed with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Beats {
    /// Replies of the model, and ends of turns, which also cover a review or a compaction.
    pub(crate) spent: u64,
    /// Commands that ended, and ends of turns.
    pub(crate) worked: u64,
}
