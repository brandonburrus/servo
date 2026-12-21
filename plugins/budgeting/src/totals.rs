//! What a session has used so far, whether it has reached a limit, and how to say so.

use std::collections::HashSet;
use std::io;

use serde::Serialize;
use servo_agent_sdk::protocol::{ModelRequest, Usage};
use servo_agent_sdk::{PriceTable, Pricing, estimate_tokens};

use crate::cost;
use crate::ledger::Ledger;
use crate::settings::Limits;

/// How far the byte estimate is trusted to be wrong in either direction.
const RATIO_RANGE: (f64, f64) = (0.25, 4.0);

/// A session's use of each dimension a limit can cap.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Totals {
    /// Turns that sent at least one model request.
    pub turns: u64,
    /// Model rounds, however many attempts each took.
    pub requests: u64,
    /// Input plus output tokens the providers reported.
    pub tokens: u64,
    /// What the requests whose model has a price cost, in [`cost`] units.
    pub cost_units: u128,
}

impl Totals {
    /// What a session's log says it used, at the prices in force today.
    ///
    /// A request on a model with no price adds its tokens and nothing to the cost.
    pub(crate) fn from_ledger(ledger: &Ledger, prices: &PriceTable) -> Self {
        let mut totals = Self::default();
        let mut turns = HashSet::new();
        for record in &ledger.requests {
            totals.requests += 1;
            turns.insert(&record.turn_id);
            if let Some(usage) = record.usage {
                totals.add_reply(usage, prices.get(&record.provider, &record.model).as_ref());
            }
        }
        totals.turns = turns.len() as u64;
        totals
    }

    /// One more request is going out, the first of its turn when `opens_turn`.
    pub(crate) fn add_request(&mut self, opens_turn: bool) {
        self.requests += 1;
        self.turns += u64::from(opens_turn);
    }

    /// A reply came back with `usage`, from a model priced at `price` or not at all.
    ///
    /// `tokens` counts input plus output once: the cached and written tokens are
    /// parts of the input, so only the cost tells them apart.
    pub(crate) fn add_reply(&mut self, usage: Usage, price: Option<&Pricing>) {
        self.tokens = self
            .tokens
            .saturating_add(usage.input_tokens)
            .saturating_add(usage.output_tokens);
        if let Some(price) = price {
            self.cost_units = self.cost_units.saturating_add(cost::of_usage(usage, price));
        }
    }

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
            .or_else(|| count(self.tokens, limits.tokens, "tokens"))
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
            let after = self.tokens.saturating_add(next_input_tokens);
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

/// Cost units as USD to the cent, or to the hundredth of a cent below a cent, where
/// a limit small enough to reach is otherwise shown as `$0.00 of $0.00`.
fn dollars(units: u128) -> String {
    let usd = cost::to_usd(units);
    let places = if usd > 0.0 && usd < 0.01 { 4 } else { 2 };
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
        + request.messages.iter().map(json_len).sum::<usize>()
        + json_len(&request.tools);
    estimate_tokens(bytes)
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
