//! What a run that goes on by itself holds its session to.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use super::{ApprovalPolicy, SpendLimits};

/// What becomes of a question when nobody is there to answer it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum OnAsk {
    /// It waits for somebody to come and answer it.
    Wait,
    /// It is refused, and the model goes on without what it asked for.
    Refuse,
    /// It ends the run.
    Fail,
}

impl OnAsk {
    /// The choice spelled by a flag.
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "wait" => Some(Self::Wait),
            "refuse" => Some(Self::Refuse),
            "fail" => Some(Self::Fail),
            _ => None,
        }
    }
}

/// What a run holds its session to until it ends. After that the session has what its
/// config says again.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[non_exhaustive]
pub struct RunTerms {
    /// What the session and everything below it may spend.
    #[serde(default, skip_serializing_if = "SpendLimits::is_empty")]
    pub limits: SpendLimits,
    /// How long the run may take, counted from when it began.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_time_ms: Option<u64>,
    /// The JSON Schema the answer has to fit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<Map<String, Value>>,
    /// What becomes of a question. Absent when whoever started the run did not say.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on_ask: Option<OnAsk>,
    /// How requests to go past the sandbox are answered, when whoever started the run
    /// said so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approve: Option<ApprovalPolicy>,
    /// What started the run, in the words of whoever did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
}

impl RunTerms {
    with_fields!(
        with_limits => limits: SpendLimits,
        with_max_time_ms => max_time_ms: Option<u64>,
        with_output_schema => output_schema: Option<Map<String, Value>>,
        with_on_ask => on_ask: Option<OnAsk>,
        with_approve => approve: Option<ApprovalPolicy>,
        with_from => from: Option<String>,
    );
}

#[cfg(test)]
mod tests;
