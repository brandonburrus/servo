//! What a session has used so far, whether it has reached a limit, and how to say so.

use std::io;

use serde::Serialize;
use servo_agent_sdk::protocol::{Message, ModelRequest};
use servo_agent_sdk::{Pricing, estimate_tokens};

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
        let count = |used: u64, limit: Option<u64>, what: &str| {
            limit.filter(|limit| used >= *limit).map(|limit| {
                format!(
                    "budget reached: {} of {} {what}",
                    grouped(used),
                    grouped(limit)
                )
            })
        };
        let turns = if judge_turns {
            count(self.turns, limits.turns, "turns")
        } else {
            None
        };
        turns
            .or_else(|| count(self.requests, limits.requests, "requests"))
            .or_else(|| count(self.tokens(), limits.tokens, "tokens"))
            .or_else(|| {
                limits
                    .cost_units()
                    .filter(|limit| self.cost_units >= *limit)
                    .map(|limit| {
                        format!(
                            "budget reached: {} of {}",
                            dollars(self.cost_units),
                            dollars(limit)
                        )
                    })
            })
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
        let tokens = limits.tokens.and_then(|limit| {
            let after = self.tokens().saturating_add(next_input_tokens);
            (after > limit).then(|| {
                format!(
                    "budget reached: the next request would bring tokens to about {} of {}",
                    grouped(rounded_up(after)),
                    grouped(limit)
                )
            })
        });
        tokens.or_else(|| {
            let limit = limits.cost_units()?;
            let after = self
                .cost_units
                .saturating_add(cost::of_input(next_input_tokens, price?));
            (after > limit).then(|| {
                format!(
                    "budget reached: the next request would bring cost to about {} of {}",
                    dollars(after),
                    dollars(limit)
                )
            })
        })
    }
}

/// A figure that is already an estimate, rounded up to the thousand so it does not
/// claim a precision it lacks. Up, so it never reads as equal to the limit it is
/// over; below ten thousand it is left exact, where a thousand is a large error.
fn rounded_up(tokens: u64) -> u64 {
    if tokens < 10_000 {
        return tokens;
    }
    tokens.div_ceil(1_000).saturating_mul(1_000)
}

/// A count with a comma between each group of three digits.
pub(crate) fn grouped(count: u64) -> String {
    group_digits(&count.to_string())
}

pub(crate) fn group_digits(digits: &str) -> String {
    let mut grouped = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    grouped
}

/// Cost units as USD in the shared money format.
fn dollars(units: u128) -> String {
    usd(cost::to_usd(units))
}

/// A USD amount as every usage and budget surface shows it: four places under a
/// dollar, two from a dollar up, with thousands separators in the whole part.
///
/// A request costs fractions of a cent, which two places would show as `$0.00` and
/// so as free; from a dollar up the cents are the whole of what is worth reading.
pub(crate) fn usd(usd: f64) -> String {
    let places = if usd < 1.0 { 4 } else { 2 };
    let text = format!("{usd:.places$}");
    let (whole, fraction) = text.split_once('.').unwrap_or((&text, ""));
    format!("${}.{fraction}", group_digits(whole))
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
