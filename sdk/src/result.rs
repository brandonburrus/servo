//! What comes of a run.

use std::fmt;

use servo_agent_protocol::{SessionId, SpendingReport};

/// Trillionths of a US dollar in a millionth of one.
const UNITS_PER_MICRO: u64 = 1_000_000;

/// What a run came to.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct RunResult<T = String> {
    /// What the model answered: its text, or a `T` from `run_as`.
    pub output: T,
    /// What the run used, with the agents below.
    pub usage: Usage,
    /// The session it ran in, for [`resume`](super::Agent::resume) where sessions are
    /// [kept](super::Agent::home).
    pub session: SessionId,
}

impl<T: fmt::Display> fmt::Display for RunResult<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.output.fmt(f)
    }
}

/// What was used of the model.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Usage {
    /// How many requests were sent.
    pub requests: u64,
    /// The tokens that the model read, those from a cache included.
    pub input_tokens: u64,
    /// Those of them that came from the provider's cache.
    pub cached_tokens: u64,
    /// The tokens that it wrote, with what it thought.
    pub output_tokens: u64,
    /// The cost in millionths of a US dollar. None when the price of a model is not known.
    pub cost_micros: Option<u64>,
}

/// All that a session used so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Spent {
    requests: u64,
    input: u64,
    cached: u64,
    output: u64,
    /// In trillionths of a US dollar, of what has a price.
    cost: u64,
    /// The requests without one.
    unpriced: u64,
}

impl Spent {
    pub(super) fn of(report: &SpendingReport) -> Self {
        let mut spent = Self::default();
        for entry in &report.entries {
            spent.requests += entry.requests;
            spent.input += entry.usage.input_tokens;
            spent.cached += entry.usage.cached_tokens.unwrap_or(0);
            spent.output += entry.usage.output_tokens;
            match &entry.cost {
                Some(cost) => spent.cost = spent.cost.saturating_add(cost.total()),
                None => spent.unpriced += entry.requests,
            }
        }
        spent
    }

    /// What of this came after `before`.
    pub(super) fn since(self, before: Self) -> Usage {
        let cost = self.cost.saturating_sub(before.cost);
        let is_priced = self.unpriced <= before.unpriced;
        Usage {
            requests: self.requests.saturating_sub(before.requests),
            input_tokens: self.input.saturating_sub(before.input),
            cached_tokens: self.cached.saturating_sub(before.cached),
            output_tokens: self.output.saturating_sub(before.output),
            cost_micros: is_priced.then(|| cost.div_ceil(UNITS_PER_MICRO)),
        }
    }
}
