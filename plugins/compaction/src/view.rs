//! What a compaction sees of a session's context: the part it may replace, and how
//! big what the model is shown is.

use std::collections::BTreeSet;

use servo_agent_plugin_sdk::{
    ContextEntry, ContextInfo, MsgId, Summary, estimate_tokens, pinned_ids, removed_ids, summaries,
};

/// Where the last turn begins: the last message the model was told that opened one.
///
/// A message steered into a turn sits inside it, so it is not where the turn began:
/// stopping at it would summarize the request and the work that came before it, from
/// the turn a compaction keeps verbatim. A developer wake opens a turn too.
pub(crate) fn last_turn(info: &ContextInfo) -> Option<usize> {
    info.entries
        .iter()
        .rposition(|entry| opens_or_steers(entry) && !entry.steered)
}

/// Whether `entry` was said to the model, rather than by it.
pub(crate) fn opens_or_steers(entry: &ContextEntry) -> bool {
    matches!(&*entry.role, "user" | "outside" | "developer")
}

/// A summary the model is still shown over older messages, and which of them it
/// stands for. A pinned message is never one of them: nothing takes it over.
#[derive(Debug)]
pub(crate) struct Prior {
    pub(crate) ids: BTreeSet<MsgId>,
    pub(crate) summary: Summary,
}

/// A session's context, split at its last turn.
#[derive(Debug)]
pub(crate) struct View<'a> {
    pub(crate) info: &'a ContextInfo,
    /// Everything before the last turn, whatever edits have done to it.
    pub(crate) older: &'a [ContextEntry],
    pinned: BTreeSet<MsgId>,
    removed: BTreeSet<MsgId>,
    /// The summaries in force over `older`, in the order they were committed.
    pub(crate) priors: Vec<Prior>,
}

impl<'a> View<'a> {
    /// `None` for a context with no turn in it.
    pub(crate) fn of(info: &'a ContextInfo) -> Option<Self> {
        let older = &info.entries[..last_turn(info)?];
        let pinned = pinned_ids(&info.edits);
        let held: BTreeSet<&MsgId> = older
            .iter()
            .map(|entry| &entry.id)
            .filter(|id| !pinned.contains(id))
            .collect();
        let priors = summaries(&info.edits)
            .into_iter()
            .filter_map(|summary| {
                let ids: BTreeSet<MsgId> = summary
                    .ids
                    .iter()
                    .filter(|id| held.contains(id))
                    .cloned()
                    .collect();
                (!ids.is_empty()).then_some(Prior { ids, summary })
            })
            .collect();
        Some(Self {
            info,
            older,
            pinned,
            removed: removed_ids(&info.edits),
            priors,
        })
    }

    /// Whether the model is shown `entry` as it was said.
    pub(crate) fn shows(&self, entry: &ContextEntry) -> bool {
        !self.removed.contains(&entry.id)
    }

    /// Whether a compaction may replace `entry`: nobody has summarized, dropped, or
    /// pinned it.
    pub(crate) fn is_fresh(&self, entry: &ContextEntry) -> bool {
        self.shows(entry) && !self.pinned.contains(&entry.id)
    }

    /// Whether something stands where `entry` was that a compaction of the work
    /// around it leaves there: the entry itself, pinned, or a summary over it.
    pub(crate) fn holds_place(&self, entry: &ContextEntry) -> bool {
        (self.shows(entry) && self.pinned.contains(&entry.id))
            || self
                .priors
                .iter()
                .any(|prior| prior.ids.contains(&entry.id))
    }

    /// The input tokens of the last request, when no edit has changed the context
    /// since. A later edit makes the count one of a context that is gone.
    pub(crate) fn measured_tokens(&self) -> Option<u64> {
        self.info
            .last_input_tokens
            .filter(|_| self.info.edits.len() <= self.info.measured_edits)
    }

    /// The text the model is shown now, in bytes.
    pub(crate) fn shown_bytes(&self) -> usize {
        let said: usize = self
            .info
            .entries
            .iter()
            .filter(|entry| self.shows(entry))
            .map(|entry| entry.bytes)
            .sum();
        let summarized: usize = summaries(&self.info.edits)
            .iter()
            .map(|summary| summary.text.len())
            .sum();
        said + summarized
    }

    /// What `full_window` could replace, in bytes.
    pub(crate) fn older_bytes(&self) -> usize {
        let fresh: usize = self
            .older
            .iter()
            .filter(|entry| self.is_fresh(entry))
            .map(|entry| entry.bytes)
            .sum();
        fresh + self.prior_bytes()
    }

    fn prior_bytes(&self) -> usize {
        self.priors
            .iter()
            .map(|prior| prior.summary.text.len())
            .sum()
    }

    /// `tokens`, the size of what is shown now, once `bytes` of it are gone.
    ///
    /// The count takes in the system prompt and the tool, which no compaction
    /// shrinks, so it is not scaled down as a whole: only the text that goes is
    /// taken off, and never more than its own share of the count.
    pub(crate) fn without(&self, tokens: u64, bytes: usize) -> u64 {
        let shown = self.shown_bytes().max(1);
        let share = (u128::from(tokens) * bytes.min(shown) as u128).div_ceil(shown as u128);
        let gone = u128::from(estimate_tokens(bytes)).min(share);
        tokens.saturating_sub(u64::try_from(gone).unwrap_or(u64::MAX))
    }

    /// How big the context is now, and whether that was measured or estimated.
    pub(crate) fn tokens(&self) -> (u64, bool) {
        match self.measured_tokens() {
            Some(tokens) => (tokens, true),
            None => (estimate_tokens(self.shown_bytes()), false),
        }
    }
}

#[cfg(test)]
mod tests;
