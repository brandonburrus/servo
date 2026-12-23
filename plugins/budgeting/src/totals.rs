//! What a session has used so far, whether it has reached a limit, and how to say so.

use std::io;

use serde::Serialize;
use servo_agent_sdk::protocol::{Message, ModelRequest};
use servo_agent_sdk::{LimitReached, Pricing, Spend, SpendLimit, estimate_tokens};
pub(crate) use servo_agent_sdk::{format_count as grouped, format_usd as usd};

use crate::cost;
use crate::settings::Limits;
use crate::usage::Tally;

/// How far the byte estimate is trusted to be wrong in either direction.
const RATIO_RANGE: (f64, f64) = (0.25, 4.0);

impl Tally {
    /// The first configured limit already used up, as the reason to stop.
    ///
    /// The order is turns, requests, tokens, cost. `judge_turns` is off once a
    /// turn is under way: its first request has counted it, so a used-up turn
    /// limit then means this is the last turn allowed, not that it is over.
    pub(crate) fn reached(&self, limits: &Limits, judge_turns: bool) -> Option<String> {
        limits
            .turns
            .filter(|limit| judge_turns && self.turns >= *limit)
            .map(|limit| {
                format!(
                    "budget reached: {} of {} turns",
                    grouped(self.turns),
                    grouped(limit)
                )
            })
            .or_else(|| own(limits).reached(self.spend()).as_ref().map(reason))
    }

    /// The first of tokens and cost that a request with `next_input_tokens` of
    /// input would take past its limit, as the reason to stop.
    ///
    /// Output tokens are unknowable before the reply, so this can only ever be a
    /// floor: the reply can still overshoot, and the next check then stops.
    pub(crate) fn would_exceed(
        &self,
        limits: &Limits,
        next_input_tokens: u64,
        price: Option<&Pricing>,
    ) -> Option<String> {
        own(limits)
            .exceeded(self.spend(), next_request(next_input_tokens, price))
            .as_ref()
            .map(reason)
    }

    fn spend(&self) -> Spend {
        Spend::new(self.requests, self.tokens(), self.cost_units)
    }
}

/// `limits` as the ones on the session itself.
pub(crate) fn own(limits: &Limits) -> SpendLimit {
    SpendLimit::new(None, false, limits.cap())
}

/// A limit that leaves no room for a request, as the reason to stop.
pub(crate) fn reason(reached: &LimitReached) -> String {
    format!("budget reached: {reached}")
}

/// A request not yet sent, by its estimated input. One on a model with no price adds
/// nothing to the cost.
pub(crate) fn next_request(input_tokens: u64, price: Option<&Pricing>) -> Spend {
    let cost = price.map_or(0, |price| cost::of_input(input_tokens, price));
    Spend::new(1, input_tokens, cost)
}

/// Input tokens for `request`, estimated as a quarter of the bytes it will carry.
///
/// A quarter of a byte count is the usual rule of thumb for English text; it is
/// wrong for code and for other scripts, which is what [`calibration`] corrects once
/// the provider has counted a request of this session.
pub(crate) fn estimate_input_tokens(request: &ModelRequest) -> u64 {
    let bytes = request.system_prompt.len()
        + request.messages.iter().map(message_len).sum::<usize>()
        + json_len(&request.tools);
    estimate_tokens(bytes)
}

/// The bytes a message carries. A tool result's annotations stay in the session,
/// so they are none of them.
fn message_len(message: &Message) -> usize {
    match message {
        Message::Tool { annotations, .. } if !annotations.is_empty() => {
            json_len(message) - json_len(annotations) - r#","annotations":"#.len()
        }
        _ => json_len(message),
    }
}

/// The bytes `value` takes as JSON, without building the string.
fn json_len<T: Serialize + ?Sized>(value: &T) -> usize {
    struct Counter(usize);
    impl io::Write for Counter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.0 += buf.len();
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut counter = Counter(0);
    // These types hold strings and numbers only, which always serialize; a failure
    // would only shorten the count.
    let _ = serde_json::to_writer(&mut counter, value);
    counter.0
}

/// How the estimate compares with what the provider counted for the same request,
/// when both are known. A provider that reports no usage says zero, which is not a
/// measurement.
pub(crate) fn calibration(actual_input_tokens: u64, estimate: u64) -> Option<f64> {
    if actual_input_tokens == 0 || estimate == 0 {
        return None;
    }
    let ratio = actual_input_tokens as f64 / estimate as f64;
    Some(ratio.clamp(RATIO_RANGE.0, RATIO_RANGE.1))
}

/// `estimate` scaled by `ratio`, rounded up so the estimate never errs low by a
/// rounding.
pub(crate) fn scaled(estimate: u64, ratio: f64) -> u64 {
    (estimate as f64 * ratio).ceil() as u64
}

#[cfg(test)]
mod tests;
