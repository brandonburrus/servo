//! One question to a model of the owner's own choice, on no session's account.
//!
//! What it uses is kept for the reports without a session, as a probe's is. No other model
//! stands in for the one that was named, since the owner was told who gets the text.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use async_trait::async_trait;
use servo_agent_plugin_sdk::{
    Error, ModelRef, OwnModel, OwnReply, OwnRequest, Pricing, Result, cost_of_reply,
    estimate_tokens,
};

use crate::metering::{Meter, Used};
use crate::plugins::RedactionBoundary;
use crate::retry::RetryPolicy;
use crate::side_request::{Account, Served, Wanted, ask, end_of};

/// Trillionths of a dollar in a millionth.
const UNITS_PER_MICRO: u128 = 1_000_000;
/// A token count is a guess before a request is sent, so what it may cost is taken this many
/// percent higher.
const MARGIN: u128 = 130;

/// What serves a model of the owner's, and what is known about it.
#[allow(missing_debug_implementations)]
pub struct OwnServed {
    pub(crate) served: Served,
    pub(crate) price: Option<Pricing>,
    /// Whether it is known to keep to a JSON Schema.
    pub(crate) structured: bool,
    /// The Servo home that what it uses is kept in.
    pub(crate) home: Option<PathBuf>,
}

/// An [`OwnServed`] that a session's plugin asks.
pub(crate) struct Own {
    pub(crate) served: OwnServed,
    pub(crate) retry: RetryPolicy,
    pub(crate) redaction: RedactionBoundary,
}

impl Own {
    fn units(&self, input: u64, output: u64) -> Option<u128> {
        let mut usage = servo_agent_plugin_sdk::Usage::default();
        (usage.input_tokens, usage.output_tokens) = (input, output);
        cost_of_reply(usage, None, self.served.price.as_ref())
    }
}

fn micros(units: u128) -> u64 {
    u64::try_from(units.div_ceil(UNITS_PER_MICRO)).unwrap_or(u64::MAX)
}

#[async_trait]
impl OwnModel for Own {
    fn model(&self) -> ModelRef {
        let choice = &self.served.served.1;
        ModelRef::new(&choice.provider, &choice.model)
    }

    fn context_window(&self) -> Option<u64> {
        self.served.served.2.context_window
    }

    fn most(&self, request: &OwnRequest) -> Option<u64> {
        let schema = request.schema.as_ref().map_or(0, |s| s.to_string().len());
        let input = estimate_tokens(request.instructions.len() + request.input.len() + schema);
        let units = self.units(input, request.max_output_tokens)?;
        Some(micros(units * MARGIN / 100))
    }

    async fn ask(&self, request: OwnRequest) -> Result<OwnReply> {
        if let (Some(limit), Some(most)) = (request.limit_micros, self.most(&request))
            && most > limit
        {
            return Err(Error::Invalid(format!(
                "the request can cost ${:.4}, and ${:.4} is left for it",
                most as f64 / 1e6,
                limit as f64 / 1e6
            )));
        }
        let used = Arc::new(Used::default());
        let started = Instant::now();
        let format = request.schema.filter(|_| self.served.structured);
        let wanted = Wanted {
            instructions: &request.instructions,
            input: &request.input,
            purpose: &request.purpose,
            format: format.map(|schema| {
                serde_json::json!({
                    "type": "json_schema",
                    "json_schema": { "name": "answer", "strict": true, "schema": schema },
                })
            }),
            most_output: Some(request.max_output_tokens),
        };
        let asked = {
            let meter = Meter::alone(used.clone());
            // Kept however this ends, also when nobody waits for the answer any more.
            let _keeps = Keeps(&used, &self.served.home);
            let asked = ask(
                &self.served.served,
                self.retry,
                &self.redaction,
                &meter,
                wanted,
            )
            .await;
            asked.inspect(|said| {
                let account = Account {
                    meter: &meter,
                    purpose: &request.purpose,
                    choice: &self.served.served.1,
                };
                account.answered(said, started);
            })
        };
        let said = asked?;
        let end = end_of(&said);
        let price = self.served.price.as_ref();
        let costs = used.requests().into_iter().map(|request| {
            cost_of_reply(request.usage.unwrap_or_default(), request.cache_ttl, price)
        });
        let cost: Option<u128> = costs.sum();
        Ok(OwnReply::new(said.text, end)
            .with_usage(said.usage)
            .with_cost_micros(cost.map(micros)))
    }
}

/// Writes down what was used once the request is over.
struct Keeps<'a>(&'a Used, &'a Option<PathBuf>);

impl Drop for Keeps<'_> {
    fn drop(&mut self) {
        // A report that misses a request is no reason to go without its answer.
        let _ = self.0.keep(self.1.as_deref());
    }
}

#[cfg(test)]
mod tests;
