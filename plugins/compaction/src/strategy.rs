//! Which way a compaction goes: what it may replace, and when the gentler way
//! cannot free enough.

#[cfg(feature = "schema")]
use schemars::JsonSchema;
use serde::Deserialize;

use crate::view::View;

/// How much a compaction may take from the conversation.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[cfg_attr(feature = "schema", derive(JsonSchema))]
#[serde(rename_all = "snake_case")]
pub(crate) enum Strategy {
    /// Summarize the work the model did between messages, one summary for each
    /// stretch of it. What the person said and what the model answered stay.
    #[default]
    PerMessage,
    /// Summarize everything before the last turn into one summary.
    FullWindow,
}

/// The strategy asked for, and whether another may stand in for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    /// The configured one, for a context to be kept under `threshold_percent` of
    /// its window: `per_message` gives way when it cannot free enough.
    Configured {
        strategy: Strategy,
        threshold_percent: u8,
    },
    /// The one the person named, which nothing replaces.
    Named(Strategy),
}

/// How far below the threshold a compaction has to bring the context to be worth
/// its cost, as a fraction: any closer and the next turn or two would start
/// another, each one a prompt cache miss. A starting guess, not a measurement.
const ROOM: (u128, u128) = (7, 8);

/// The least share of the context, one part in this many, that the conversation
/// must take up for folding it in to be worth losing it. Below that the last turn
/// is what fills the window, and no strategy touches that.
const WORTH_FOLDING: u64 = 10;

impl Choice {
    /// The strategy to use on `view`, when `per_message` would replace
    /// `work_bytes` of it.
    ///
    /// Decided before anything is asked, so no summary is paid for only to be
    /// folded into another. It needs a window and a token count that describes the
    /// context as it is now: acting on a count from before the last edit would
    /// fold in a conversation that compaction has just made room for.
    pub(crate) fn settle(self, view: &View<'_>, work_bytes: usize) -> Strategy {
        let (strategy, threshold_percent) = match self {
            Self::Named(strategy) => return strategy,
            Self::Configured {
                strategy,
                threshold_percent,
            } => (strategy, threshold_percent),
        };
        let (Some(used), Some(window)) = (view.measured_tokens(), view.info.limit) else {
            return strategy;
        };
        let folded = view.older_bytes().saturating_sub(work_bytes);
        // Of the whole context, the system prompt included, not of its messages.
        let saved = used - view.without(used, folded);
        if strategy == Strategy::FullWindow || saved.saturating_mul(WORTH_FOLDING) < used {
            return strategy;
        }
        let left = view.without(used, work_bytes);
        let target = u128::from(window) * u128::from(threshold_percent) * ROOM.0 / (100 * ROOM.1);
        if u128::from(left) > target {
            Strategy::FullWindow
        } else {
            strategy
        }
    }
}

#[cfg(test)]
mod tests;
