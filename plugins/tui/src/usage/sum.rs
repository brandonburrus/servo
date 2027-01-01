//! What the rows of the table come to.

use servo_agent_plugin_sdk::{Estimated, SpendingCost, SpendingEntry, UsageRow, counts_as_request};

use super::Place;
use crate::cost::money;

/// What was used of one model, on one day when that is known.
#[derive(Clone, Copy, Debug)]
pub(super) struct Fact<'a> {
    day: Option<&'a str>,
    pub(super) model: &'a str,
    requests: u64,
    input: u64,
    cached: u64,
    output: u64,
    pub(super) cost: Option<u64>,
    pub(super) estimated: Estimated,
}

impl<'a> From<&'a SpendingEntry> for Fact<'a> {
    fn from(entry: &'a SpendingEntry) -> Self {
        // What nobody asked of the model costs the same.
        let counts = counts_as_request(entry.purpose.as_deref());
        Self {
            day: None,
            model: &entry.model,
            requests: if counts { entry.requests } else { 0 },
            input: entry.usage.input_tokens,
            cached: entry.usage.cached_tokens.unwrap_or(0),
            output: entry.usage.output_tokens,
            cost: entry.cost.as_ref().map(SpendingCost::total),
            estimated: entry.estimated,
        }
    }
}

impl<'a> From<&'a UsageRow> for Fact<'a> {
    fn from(row: &'a UsageRow) -> Self {
        Self {
            day: Some(&row.day),
            model: &row.model,
            requests: row.requests,
            input: row.usage.input_tokens,
            cached: row.usage.cached_tokens.unwrap_or(0),
            output: row.usage.output_tokens,
            cost: row.cost,
            estimated: row.estimated,
        }
    }
}

impl Fact<'_> {
    pub(super) fn is_of(&self, place: &Place) -> bool {
        match place {
            Place::Total => true,
            Place::Model(model) => self.model == model,
            Place::Day(day) => self.day == Some(day),
        }
    }
}

/// What some of the facts come to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Sum {
    pub(super) requests: u64,
    pub(super) input: u64,
    cached: u64,
    pub(super) output: u64,
    /// The part of the cost that is known.
    pub(super) cost: u64,
    /// Whether that is not all of it.
    pub(super) unknown: bool,
}

impl Sum {
    pub(super) fn of(facts: &[Fact<'_>], place: &Place) -> Self {
        let mut sum = Self::default();
        for fact in facts.iter().filter(|fact| fact.is_of(place)) {
            sum.requests = sum.requests.saturating_add(fact.requests);
            sum.input = sum.input.saturating_add(fact.input);
            sum.cached = sum.cached.saturating_add(fact.cached);
            sum.output = sum.output.saturating_add(fact.output);
            sum.cost = sum.cost.saturating_add(fact.cost.unwrap_or(0));
            sum.unknown |= fact.cost.is_none();
        }
        sum
    }

    /// The share of the input that came from a cache, rounded down so that it is not all of
    /// it before it is.
    pub(super) fn cached_share(&self) -> String {
        match self.cached.min(self.input) {
            0 => "-".to_owned(),
            cached => {
                let share = u128::from(cached) * 100 / u128::from(self.input);
                format!("{share}%")
            }
        }
    }

    /// What it cost. With `partly`, the part that is known when that is not all.
    pub(super) fn money(&self, partly: bool) -> Money {
        match (self.unknown, partly && self.cost > 0) {
            (false, _) => Money::All(money(Some(self.cost))),
            (true, true) => Money::AtLeast(money(Some(self.cost))),
            (true, false) => Money::Unknown,
        }
    }
}

/// How an amount is said.
pub(super) enum Money {
    All(String),
    AtLeast(String),
    Unknown,
}

impl Money {
    /// In a row of the table.
    pub(super) fn short(self) -> String {
        match self {
            Self::All(money) => money,
            Self::AtLeast(money) => format!("{money}+"),
            Self::Unknown => money(None),
        }
    }

    /// Where there is room for words.
    pub(super) fn long(self) -> String {
        match self {
            Self::AtLeast(money) => format!("At least {money}"),
            other => other.short(),
        }
    }
}

/// The models that were asked, what cost the most first. One without a known price may have
/// cost more than any.
pub(super) fn models(facts: &[Fact<'_>]) -> Vec<String> {
    let mut models: Vec<String> = facts.iter().map(|fact| fact.model.to_owned()).collect();
    models.sort();
    models.dedup();
    models.sort_by_cached_key(|model| {
        let sum = Sum::of(facts, &Place::Model(model.clone()));
        std::cmp::Reverse((sum.unknown, sum.cost))
    });
    models
}

/// The days that something was asked on, the latest first.
pub(super) fn days(facts: &[Fact<'_>]) -> Vec<String> {
    let days = facts.iter().filter_map(|fact| fact.day);
    let mut days: Vec<String> = days.map(str::to_owned).collect();
    days.sort_by(|one, other| other.cmp(one));
    days.dedup();
    days
}
