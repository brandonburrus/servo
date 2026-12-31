//! What a session and everything below it spent, for a screen that shows it.
//!
//! A plugin that keeps count contributes a [`SpendingSource`], and a surface reads it
//! through the session ([`SessionDriver::spending_report`](crate::SessionDriver::spending_report)).
//! The source gives the facts, and each surface groups them its own way.

use std::collections::BTreeMap;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::Result;
use crate::protocol::{MsgId, SessionId, Usage};
use crate::session::SessionOps;

/// What requests cost, by what it went on.
///
/// Every amount is in trillionths of a US dollar ([`COST_UNITS_PER_USD`]), which add up
/// exactly.
///
/// [`COST_UNITS_PER_USD`]: crate::COST_UNITS_PER_USD
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SpendingCost {
    /// The input that no cache had part in.
    pub input: u64,
    /// The input that the provider read from its cache.
    pub cache_reads: u64,
    /// The input that the provider wrote into its cache.
    pub cache_writes: u64,
    pub output: u64,
    /// What a provider that names its own charge took, without saying what it went on.
    #[serde(default)]
    pub charged: u64,
    /// What the cached input would have cost at the plain input price, less what it did.
    /// Below zero where writing to the cache cost more than reading it saved.
    pub saved: i64,
}

impl SpendingCost {
    /// Amounts in the order of the fields.
    #[must_use]
    pub fn new(input: u64, cache_reads: u64, cache_writes: u64, output: u64, saved: i64) -> Self {
        Self {
            input,
            cache_reads,
            cache_writes,
            output,
            charged: 0,
            saved,
        }
    }

    /// An amount that a provider charged without saying what it went on.
    #[must_use]
    pub fn charged(units: u64) -> Self {
        Self {
            charged: units,
            ..Self::default()
        }
    }

    /// All of it together, without what was saved.
    #[must_use]
    pub fn total(&self) -> u64 {
        self.input
            .saturating_add(self.cache_reads)
            .saturating_add(self.cache_writes)
            .saturating_add(self.output)
            .saturating_add(self.charged)
    }

    /// Add `other` to it.
    pub fn add(&mut self, other: &Self) {
        self.input = self.input.saturating_add(other.input);
        self.cache_reads = self.cache_reads.saturating_add(other.cache_reads);
        self.cache_writes = self.cache_writes.saturating_add(other.cache_writes);
        self.output = self.output.saturating_add(other.output);
        self.charged = self.charged.saturating_add(other.charged);
        self.saved = self.saved.saturating_add(other.saved);
    }
}

/// The part of what was used that no provider counted, because a request was cut off.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct Estimated {
    /// How many times a request was cut off. One that was tried again can be several.
    pub requests: u64,
    /// What that cost, in trillionths of a US dollar. Absent when some of it has no known
    /// price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<u64>,
}

impl Default for Estimated {
    fn default() -> Self {
        Self::new(0, Some(0))
    }
}

impl Estimated {
    #[must_use]
    pub const fn new(requests: u64, cost: Option<u64>) -> Self {
        Self { requests, cost }
    }

    #[must_use]
    pub fn is_none(&self) -> bool {
        self.requests == 0
    }

    /// Add `other` to it.
    pub fn add(&mut self, other: &Self) {
        self.requests = self.requests.saturating_add(other.requests);
        self.cost = self
            .cost
            .zip(other.cost)
            .map(|(one, other)| one.saturating_add(other));
    }

    /// What to say under figures that it is part of, or nothing when there is none.
    /// Without a known price that is only how many requests there were.
    #[must_use]
    pub fn note(&self) -> Option<String> {
        let (requests, their) = match self.requests {
            0 => return None,
            1 => ("1 request was cut off.".to_owned(), "Its"),
            many => (
                format!("{} requests were cut off.", crate::format_count(many)),
                "Their",
            ),
        };
        Some(match self.cost {
            Some(cost) => {
                let cost = crate::format_usd(cost as f64 / crate::COST_UNITS_PER_USD);
                format!("{requests} {their} {cost} is an estimate.")
            }
            None => requests,
        })
    }
}

/// What one session used of one model, for one message and one purpose.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SpendingEntry {
    /// The session that asked.
    pub session: SessionId,
    /// The message of the person that the work was for, in the session the report is
    /// about. For an agent it is the one that the agent was working for. Absent for a
    /// request made before the first one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<MsgId>,
    /// As `provider/model`.
    pub model: String,
    /// What a request beside the conversation was for, such as `review` or `compaction`.
    /// Absent for the conversation itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub purpose: Option<String>,
    /// How many were sent. The retries of one are not counted.
    pub requests: u64,
    /// What they used together.
    pub usage: Usage,
    /// Absent when the model has no known price. A price of zero is a known one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<SpendingCost>,
    /// What of all this is an estimate.
    #[serde(default, skip_serializing_if = "Estimated::is_none")]
    pub estimated: Estimated,
}

impl SpendingEntry {
    /// An entry for the conversation itself, with nothing counted yet.
    #[must_use]
    pub fn new(session: SessionId, model: impl Into<String>) -> Self {
        Self {
            session,
            message: None,
            model: model.into(),
            purpose: None,
            requests: 0,
            usage: Usage::default(),
            cost: None,
            estimated: Estimated::default(),
        }
    }

    with_fields!(
        with_message => message: Option<MsgId>,
        with_purpose => purpose: Option<String>,
        with_requests => requests: u64,
        with_usage => usage: Usage,
        with_cost => cost: Option<SpendingCost>,
        with_estimated => estimated: Estimated,
    );
}

/// What a limit counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SpendingLimitKind {
    /// Trillionths of a US dollar.
    Cost,
    Requests,
    /// Input and output tokens together.
    Tokens,
    /// The turns of the session alone. Every other kind counts what is below it too.
    Turns,
}

/// One limit, and how much of it is used.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SpendingLimit {
    /// The session it is on.
    pub session: SessionId,
    pub kind: SpendingLimitKind,
    /// In the unit of `kind`, as `limit` is. Absent when it is not known, as the cost is
    /// with a model that has no known price.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<u64>,
    pub limit: u64,
}

impl SpendingLimit {
    #[must_use]
    pub fn new(session: SessionId, kind: SpendingLimitKind, used: Option<u64>, limit: u64) -> Self {
        Self {
            session,
            kind,
            used,
            limit,
        }
    }
}

/// A session that the report counts.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SpendingSession {
    pub id: SessionId,
    /// The session that started it. Absent for the one the report is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub above: Option<SessionId>,
    /// What listings call it. Empty for one that a plugin started without a name, and for
    /// the one the report is about.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    /// What it was first told to do. Empty for the one the report is about.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub task: String,
}

impl SpendingSession {
    #[must_use]
    pub fn new(id: SessionId) -> Self {
        Self {
            id,
            above: None,
            label: String::new(),
            task: String::new(),
        }
    }

    with_fields!(
        with_above => above: Option<SessionId>,
        with_label => label: String,
        with_task => task: String,
    );
}

/// A message of the person's that the session worked for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SpendingMessage {
    pub id: MsgId,
    /// What they typed, or the beginning of it when it is long.
    pub text: String,
}

impl SpendingMessage {
    #[must_use]
    pub fn new(id: MsgId, text: impl Into<String>) -> Self {
        Self {
            id,
            text: text.into(),
        }
    }
}

/// What a session and everything below it spent so far.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SpendingReport {
    pub entries: Vec<SpendingEntry>,
    pub limits: Vec<SpendingLimit>,
    /// The session the report is about, then each one below it after the one that started
    /// it.
    pub sessions: Vec<SpendingSession>,
    /// The messages that the entries name, in the order they were sent.
    pub messages: Vec<SpendingMessage>,
    /// The models without a known price, as `provider/model`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unpriced_models: Vec<String>,
    /// The sessions whose logs could not be read, so what they used is not in here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unreadable: Vec<SessionId>,
}

impl SpendingReport {
    /// The sums that a surface shows all the time.
    #[must_use]
    pub fn totals(&self) -> SpendingTotals {
        let top = self.sessions.first().map(|session| &session.id);
        let cost_limit = self
            .limits
            .iter()
            .find(|limit| Some(&limit.session) == top && limit.kind == SpendingLimitKind::Cost)
            .map(|limit| limit.limit);
        let mut totals = SpendingTotals {
            cost_limit,
            ..SpendingTotals::default()
        };
        if self.entries.is_empty() || !self.unreadable.is_empty() {
            return totals;
        }
        let mut whole = Some(0u64);
        let mut messages: BTreeMap<&MsgId, Option<u64>> = BTreeMap::new();
        for entry in &self.entries {
            let more = entry.cost.as_ref().map(SpendingCost::total);
            let add = |sum: Option<u64>| sum.zip(more).map(|(sum, more)| sum.saturating_add(more));
            whole = add(whole);
            if let Some(message) = &entry.message {
                let cost = messages.entry(message).or_insert(Some(0));
                *cost = add(*cost);
            }
        }
        totals.cost = whole;
        totals.messages = messages
            .into_iter()
            .filter_map(|(message, cost)| Some((message.clone(), cost?)))
            .collect();
        totals
    }
}

/// The sums of a [`SpendingReport`], which stay small in a long session. Amounts are in
/// trillionths of a US dollar.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct SpendingTotals {
    /// What the session and everything below it cost. Absent before the first request, with
    /// a model that has no known price, and when a log could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost: Option<u64>,
    /// The cost limit of the session itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_limit: Option<u64>,
    /// What each message of the person's cost, with everything the agents did for it. One
    /// whose cost is not known is left out, as all are when a log could not be read.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub messages: BTreeMap<MsgId, u64>,
}

/// Something that keeps count of what sessions spend.
#[async_trait]
pub trait SpendingSource: Send + Sync {
    /// The source's name inside its plugin, such as `logs`.
    fn id(&self) -> &str;

    /// What `session` and everything below it spent so far.
    ///
    /// # Errors
    ///
    /// What the session itself spent cannot be read. The error says why, for the person to
    /// read.
    async fn report(&self, session: &dyn SessionOps) -> Result<SpendingReport>;
}

crate::service::services!(dyn SpendingSource => "a source of what was spent");

#[cfg(test)]
mod tests;
