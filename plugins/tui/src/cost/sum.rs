//! What the entries of a report come to, for each row of the screen.

use servo_agent_plugin_sdk::{
    COST_UNITS_PER_USD, Estimated, REVIEW_PURPOSE, SessionId, SpendingCost, SpendingEntry,
    SpendingLimit, SpendingLimitKind, SpendingReport, SpendingSession, counts_as_request,
    format_usd,
};

use super::Place;

/// What some of the entries come to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Sum {
    pub(super) requests: u64,
    pub(super) reviews: u64,
    pub(super) input: u64,
    pub(super) cached: u64,
    pub(super) output: u64,
    cost: SpendingCost,
    /// What of all this is an estimate.
    pub(super) estimated: Estimated,
    /// Whether some of it is not known: a model has no known price, or a log could not be
    /// read.
    unknown: bool,
}

impl Sum {
    pub(super) fn of<'a>(entries: impl IntoIterator<Item = &'a SpendingEntry>) -> Self {
        let mut sum = Self::default();
        for entry in entries {
            match entry.purpose.as_deref() {
                Some(REVIEW_PURPOSE) => sum.reviews += entry.requests,
                purpose if counts_as_request(purpose) => sum.requests += entry.requests,
                _ => {}
            }
            sum.estimated.add(&entry.estimated);
            sum.input = sum.input.saturating_add(entry.usage.input_tokens);
            sum.output = sum.output.saturating_add(entry.usage.output_tokens);
            let cached = entry.usage.cached_tokens.unwrap_or(0);
            sum.cached = sum.cached.saturating_add(cached);
            match &entry.cost {
                Some(cost) => sum.cost.add(cost),
                None => sum.unknown = true,
            }
        }
        sum
    }

    /// What it cost, unless some of that is not known. A part of it would look like all.
    pub(super) fn cost(&self) -> Option<&SpendingCost> {
        (!self.unknown).then_some(&self.cost)
    }

    pub(super) fn money(&self) -> String {
        money(self.cost().map(SpendingCost::total))
    }
}

/// `units` as the budget and `servo usage` write an amount.
pub(crate) fn money(units: Option<u64>) -> String {
    units.map_or_else(
        || "Unknown".to_owned(),
        |units| format_usd(units as f64 / COST_UNITS_PER_USD),
    )
}

/// The entries that `place` is about.
pub(super) fn entries<'a>(
    report: &'a SpendingReport,
    place: &'a Place,
) -> impl Iterator<Item = &'a SpendingEntry> {
    report.entries.iter().filter(move |entry| match place {
        Place::Everything => true,
        Place::Session(id) => entry.session == *id,
        Place::Message(id) => entry.message == *id,
        Place::Model(model) => entry.model == *model,
    })
}

/// What `place` comes to.
pub(super) fn sum(report: &SpendingReport, place: &Place) -> Sum {
    let mut sum = Sum::of(entries(report, place));
    sum.unknown |= match place {
        Place::Session(id) => report.unreadable.contains(id),
        // What was in a log that cannot be read may have been for any of them.
        _ => !report.unreadable.is_empty(),
    };
    sum
}

/// The models that were asked, what cost the most first. One without a known price may have
/// cost more than any.
pub(super) fn models(report: &SpendingReport) -> Vec<String> {
    let mut models: Vec<String> = Vec::new();
    for entry in &report.entries {
        if !models.contains(&entry.model) {
            models.push(entry.model.clone());
        }
    }
    models.sort_by_cached_key(|model| {
        let sum = Sum::of(entries(report, &Place::Model(model.clone())));
        let cost = sum.cost().map_or(u64::MAX, SpendingCost::total);
        std::cmp::Reverse(cost)
    });
    models
}

pub(super) fn session<'a>(
    report: &'a SpendingReport,
    id: &SessionId,
) -> Option<&'a SpendingSession> {
    report.sessions.iter().find(|session| session.id == *id)
}

/// The sessions above `id` that are not the top one, the highest first.
pub(super) fn above<'a>(report: &'a SpendingReport, id: &SessionId) -> Vec<&'a SpendingSession> {
    let parent = |of: &&'a SpendingSession| session(report, of.above.as_ref()?);
    let mut above: Vec<_> = std::iter::successors(session(report, id), parent)
        .skip(1)
        .filter(|session| session.above.is_some())
        // A report that goes round in a circle is no reason to.
        .take(report.sessions.len())
        .collect();
    above.reverse();
    above
}

/// Every session below `id`. Each one is in the report after the one above it.
pub(super) fn below<'a>(report: &'a SpendingReport, id: &SessionId) -> Vec<&'a SessionId> {
    let mut below: Vec<&SessionId> = Vec::new();
    for session in &report.sessions {
        if let Some(above) = &session.above
            && (above == id || below.contains(&above))
        {
            below.push(&session.id);
        }
    }
    below
}

/// The limits on the session `id`.
pub(super) fn limits<'a>(report: &'a SpendingReport, id: &SessionId) -> Vec<&'a SpendingLimit> {
    let limits = report.limits.iter();
    limits.filter(|limit| limit.session == *id).collect()
}

/// Whether enough of `limit` is used to say so in the warning tone.
pub(super) fn near(limit: &SpendingLimit) -> bool {
    limit
        .used
        .is_some_and(|used| u128::from(used) * 5 >= u128::from(limit.limit) * 4)
}

/// The cost limit of the session the report is about.
pub(super) fn cost_limit(report: &SpendingReport) -> Option<&SpendingLimit> {
    limits(report, &report.sessions.first()?.id)
        .into_iter()
        .find(|limit| limit.kind == SpendingLimitKind::Cost)
}
