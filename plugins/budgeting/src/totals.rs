//! What a session has used so far, whether it has reached a limit, and how to say so.

use std::collections::HashSet;
use std::io;

use serde::Serialize;
use servo_agent_sdk::protocol::{ModelRequest, Usage};
use servo_agent_sdk::{PriceTable, Pricing};

use crate::cost;
use crate::ledger::Ledger;
use crate::settings::Limits;

/// How far the byte estimate is trusted to be wrong in either direction.
const RATIO_RANGE: (f64, f64) = (0.25, 4.0);

/// [`cost`] units in a cent.
const UNITS_PER_CENT: u128 = 10_000_000_000;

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
    /// What a session's log says it used, at the prices the config states today.
    ///
    /// A request on a model with no price adds its tokens and nothing to the cost.
    pub(crate) fn from_ledger(ledger: &Ledger, prices: &PriceTable) -> Self {
        let mut totals = Self::default();
        let mut turns = HashSet::new();
        for record in &ledger.requests {
            totals.requests += 1;
            turns.insert(&record.turn_id);
            if let Some(usage) = record.usage {
                totals.add_reply(usage, prices.get(&record.provider, &record.model));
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
    pub(crate) fn add_reply(&mut self, usage: Usage, price: Option<Pricing>) {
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

    /// The line the model reads: what is left of each configured limit.
    ///
    /// `cost_priced` is whether the model now in use has a price; without one the
    /// spend cannot be told, and a remainder worked out from partial totals would
    /// overstate it.
    pub(crate) fn remaining(&self, limits: &Limits, cost_priced: bool) -> String {
        let count = |used: u64, limit: u64, what: &str| {
            format!("{} {what}", grouped(limit.saturating_sub(used)))
        };
        let mut parts = Vec::new();
        if let Some(limit) = limits.turns {
            parts.push(count(self.turns, limit, "turns"));
        }
        if let Some(limit) = limits.requests {
            parts.push(count(self.requests, limit, "requests"));
        }
        if let Some(limit) = limits.tokens {
            parts.push(count(self.tokens, limit, "tokens"));
        }
        if let Some(limit) = limits.cost_units() {
            parts.push(if cost_priced {
                dollars_left(limit.saturating_sub(self.cost_units))
            } else {
                "cost unpriced".to_owned()
            });
        }
        format!("[budget left: {}]", parts.join(", "))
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
        price: Option<Pricing>,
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

/// What is left of a cost limit, to the cent and rounded down, never below `$0.00`.
///
/// Down, because this is what the model is told it may still spend: a figure that
/// rounds up is a promise the budget does not keep.
fn dollars_left(units: u128) -> String {
    let cents = units / UNITS_PER_CENT;
    format!(
        "${}.{:02}",
        group_digits(&(cents / 100).to_string()),
        cents % 100
    )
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
    (bytes / 4) as u64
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
mod tests {
    use servo_agent_sdk::protocol::{Message, ToolDefinition};

    use super::*;
    use crate::ledger::RequestRecord;
    use servo_agent_sdk::protocol::{ReqId, TurnId};

    fn usage(input_tokens: u64, output_tokens: u64) -> Usage {
        Usage {
            input_tokens,
            output_tokens,
            cached_tokens: None,
        }
    }

    fn record(turn: &str, req: &str, model: &str, used: Option<Usage>) -> RequestRecord {
        RequestRecord {
            turn_id: TurnId::from(turn),
            req_id: ReqId::from(req),
            provider: "openai".to_owned(),
            model: model.to_owned(),
            day: "2026-12-18".to_owned(),
            usage: used,
        }
    }

    /// $1 per million input tokens and $10 per million output tokens.
    fn priced() -> PriceTable {
        PriceTable::new().with_model("openai", "gpt-5", Pricing::per_mtok(1.0, 10.0).unwrap())
    }

    fn limits(
        turns: Option<u64>,
        requests: Option<u64>,
        tokens: Option<u64>,
        cost: Option<f64>,
    ) -> Limits {
        Limits {
            turns,
            requests,
            tokens,
            cost,
        }
    }

    #[test]
    fn a_ledger_is_totalled_by_turn_request_token_and_cost() {
        let ledger = Ledger {
            requests: vec![
                record("turn_1", "req_1", "gpt-5", Some(usage(1_000_000, 100_000))),
                record("turn_1", "req_2", "gpt-5", Some(usage(500_000, 0))),
                record("turn_2", "req_3", "gpt-5", Some(usage(0, 200_000))),
            ],
        };

        let totals = Totals::from_ledger(&ledger, &priced());

        assert_eq!(totals.turns, 2, "turns that sent a request");
        assert_eq!(totals.requests, 3);
        assert_eq!(totals.tokens, 1_800_000);
        // 1.5M in at $1 and 0.3M out at $10: $1.50 + $3.00.
        assert_eq!(totals.cost_units, cost::from_usd(4.5));
    }

    #[test]
    fn an_empty_ledger_has_used_nothing() {
        assert_eq!(
            Totals::from_ledger(&Ledger::default(), &priced()),
            Totals::default()
        );
    }

    #[test]
    fn a_request_on_an_unpriced_model_counts_its_tokens_and_adds_no_cost() {
        let ledger = Ledger {
            requests: vec![
                record(
                    "turn_1",
                    "req_1",
                    "mystery",
                    Some(usage(1_000_000, 1_000_000)),
                ),
                record("turn_1", "req_2", "gpt-5", Some(usage(1_000_000, 0))),
            ],
        };

        let totals = Totals::from_ledger(&ledger, &priced());

        assert_eq!(totals.tokens, 3_000_000);
        assert_eq!(
            totals.cost_units,
            cost::from_usd(1.0),
            "only gpt-5 is priced"
        );
    }

    #[test]
    fn a_free_model_is_priced_at_zero_and_a_request_with_no_reply_adds_only_itself() {
        let free = PriceTable::new().with_provider("openai", Pricing::per_mtok(0.0, 0.0).unwrap());
        let ledger = Ledger {
            requests: vec![
                record(
                    "turn_1",
                    "req_1",
                    "gpt-5",
                    Some(usage(9_000_000, 9_000_000)),
                ),
                record("turn_1", "req_2", "gpt-5", None),
            ],
        };

        let totals = Totals::from_ledger(&ledger, &free);

        assert_eq!(totals.cost_units, 0);
        assert_eq!(totals.tokens, 18_000_000);
        assert_eq!(
            totals.requests, 2,
            "a round that got no reply still went out"
        );
    }

    #[test]
    fn a_live_request_counts_its_turn_only_when_it_opens_one() {
        let mut totals = Totals::default();
        totals.add_request(true);
        totals.add_request(false);
        totals.add_request(false);
        totals.add_request(true);
        assert_eq!((totals.turns, totals.requests), (2, 4));
    }

    #[test]
    fn a_live_reply_adds_tokens_and_priced_cost() {
        let mut totals = Totals::default();
        totals.add_reply(usage(2_000_000, 100_000), Pricing::per_mtok(1.0, 10.0).ok());
        totals.add_reply(usage(10, 5), None);

        assert_eq!(totals.tokens, 2_100_015);
        assert_eq!(totals.cost_units, cost::from_usd(3.0));
    }

    #[test]
    fn each_limit_stops_exactly_at_its_cap_and_not_before() {
        let cases = [
            (
                limits(Some(10), None, None, None),
                Totals {
                    turns: 9,
                    ..Totals::default()
                },
                Totals {
                    turns: 10,
                    ..Totals::default()
                },
                "budget reached: 10 of 10 turns",
            ),
            (
                limits(None, Some(20), None, None),
                Totals {
                    requests: 19,
                    ..Totals::default()
                },
                Totals {
                    requests: 20,
                    ..Totals::default()
                },
                "budget reached: 20 of 20 requests",
            ),
            (
                limits(None, None, Some(2_000_000), None),
                Totals {
                    tokens: 1_999_999,
                    ..Totals::default()
                },
                Totals {
                    tokens: 2_004_213,
                    ..Totals::default()
                },
                "budget reached: 2,004,213 of 2,000,000 tokens",
            ),
            (
                limits(None, None, None, Some(2.0)),
                Totals {
                    cost_units: cost::from_usd(1.999),
                    ..Totals::default()
                },
                Totals {
                    cost_units: cost::from_usd(2.04),
                    ..Totals::default()
                },
                "budget reached: $2.04 of $2.00",
            ),
        ];
        for (limit, below, at, reason) in cases {
            assert_eq!(below.reached(&limit, true), None, "{reason}");
            assert_eq!(at.reached(&limit, true).as_deref(), Some(reason));
        }
    }

    /// Ten replies of exactly $0.10, as a session log holds them, are exactly the cap.
    #[test]
    fn a_resumed_log_that_cost_exactly_the_cap_has_reached_it() {
        let ledger = Ledger {
            requests: (0..10)
                .map(|index| {
                    record(
                        "turn_1",
                        &format!("req_{index}"),
                        "gpt-5",
                        Some(usage(100_000, 0)),
                    )
                })
                .collect(),
        };
        let one_dollar_per_mtok =
            PriceTable::new().with_model("openai", "gpt-5", Pricing::per_mtok(1.0, 1.0).unwrap());

        let totals = Totals::from_ledger(&ledger, &one_dollar_per_mtok);

        assert_eq!(
            totals
                .reached(&limits(None, None, None, Some(1.0)), true)
                .as_deref(),
            Some("budget reached: $1.00 of $1.00")
        );
    }

    #[test]
    fn a_total_exactly_on_the_cap_is_reached() {
        let at = Totals {
            tokens: 2_000_000,
            cost_units: cost::from_usd(2.0),
            ..Totals::default()
        };
        assert!(
            at.reached(&limits(None, None, Some(2_000_000), None), true)
                .is_some()
        );
        assert!(
            at.reached(&limits(None, None, None, Some(2.0)), true)
                .is_some()
        );
    }

    #[test]
    fn with_several_limits_hit_at_once_the_first_in_order_is_reported() {
        let all = limits(Some(1), Some(1), Some(1), Some(0.5));
        let spent = Totals {
            turns: 5,
            requests: 5,
            tokens: 5,
            cost_units: cost::from_usd(5.0),
        };

        assert_eq!(
            spent.reached(&all, true).as_deref(),
            Some("budget reached: 5 of 1 turns")
        );
        assert_eq!(
            spent.reached(&all, false).as_deref(),
            Some("budget reached: 5 of 1 requests"),
            "with turns not judged, requests come next"
        );
        let no_requests = limits(Some(1), None, Some(1), Some(0.5));
        assert_eq!(
            spent.reached(&no_requests, false).as_deref(),
            Some("budget reached: 5 of 1 tokens")
        );
        let only_cost = limits(Some(1), None, None, Some(0.5));
        assert_eq!(
            spent.reached(&only_cost, false).as_deref(),
            Some("budget reached: $5.00 of $0.50")
        );
    }

    #[test]
    fn a_limit_that_is_not_set_is_never_reached() {
        let spent = Totals {
            turns: 99,
            requests: 99,
            tokens: u64::MAX,
            cost_units: cost::from_usd(1e12),
        };
        assert_eq!(spent.reached(&Limits::default(), true), None);
    }

    #[test]
    fn counts_in_a_reason_carry_thousands_separators_and_costs_carry_cents() {
        let big = Totals {
            requests: 1_200,
            tokens: 1_234_567_890,
            cost_units: cost::from_usd(1234.5),
            ..Totals::default()
        };
        assert_eq!(
            big.reached(&limits(None, Some(1_000), None, None), true)
                .as_deref(),
            Some("budget reached: 1,200 of 1,000 requests")
        );
        assert_eq!(
            big.reached(&limits(None, None, Some(1_000_000_000), None), true)
                .as_deref(),
            Some("budget reached: 1,234,567,890 of 1,000,000,000 tokens")
        );
        assert_eq!(
            big.reached(&limits(None, None, None, Some(1000.0)), true)
                .as_deref(),
            Some("budget reached: $1,234.50 of $1,000.00")
        );
    }

    #[test]
    fn a_cost_below_a_cent_is_shown_to_the_tenth_of_a_cent_it_matters_at() {
        let spent = Totals {
            cost_units: cost::from_usd(0.0012),
            ..Totals::default()
        };
        assert_eq!(
            spent
                .reached(&limits(None, None, None, Some(0.001)), true)
                .as_deref(),
            Some("budget reached: $0.0012 of $0.0010")
        );
    }

    #[test]
    fn a_request_is_refused_when_its_input_alone_would_cross_the_token_limit() {
        let used = Totals {
            tokens: 1_990_000,
            ..Totals::default()
        };
        let capped = limits(None, None, Some(2_000_000), None);

        assert_eq!(
            used.would_exceed(&capped, 28_000, None).as_deref(),
            Some(
                "budget reached: the next request would bring tokens to about 2,018,000 of 2,000,000"
            )
        );
        assert_eq!(
            used.would_exceed(&capped, 10_000, None),
            None,
            "exactly on the cap fits"
        );
        assert_eq!(
            used.would_exceed(&capped, 10_001, None).as_deref(),
            Some(
                "budget reached: the next request would bring tokens to about 2,001,000 of 2,000,000"
            ),
            "one over is over, and the rounding never shows it as equal"
        );
    }

    #[test]
    fn a_small_projection_is_shown_exactly_rather_than_rounded() {
        let used = Totals {
            tokens: 400,
            ..Totals::default()
        };
        assert_eq!(
            used.would_exceed(&limits(None, None, Some(500), None), 234, None)
                .as_deref(),
            Some("budget reached: the next request would bring tokens to about 634 of 500")
        );
    }

    #[test]
    fn a_request_is_refused_when_its_input_alone_would_cross_the_cost_limit() {
        let used = Totals {
            cost_units: cost::from_usd(1.9),
            ..Totals::default()
        };
        let capped = limits(None, None, None, Some(2.0));
        let price = Pricing::per_mtok(10.0, 30.0).ok();

        // 130,000 input tokens at $10 per million is $1.30: $3.20 in all.
        assert_eq!(
            used.would_exceed(&capped, 130_000, price).as_deref(),
            Some("budget reached: the next request would bring cost to about $3.20 of $2.00")
        );
        assert_eq!(
            used.would_exceed(&capped, 10_000, price),
            None,
            "$2.00 exactly fits"
        );
    }

    /// One unit is a trillionth of a dollar: at a price of one micro-USD per million
    /// tokens, a token is one unit, so a million tokens is exactly $0.000001.
    #[test]
    fn a_cost_projection_exactly_on_the_cap_fits_and_one_unit_over_does_not() {
        let cheapest = Pricing::per_mtok(0.000_001, 0.0).ok();
        let capped = limits(None, None, None, Some(0.000_001));
        let used = Totals::default();

        assert_eq!(used.would_exceed(&capped, 1_000_000, cheapest), None);
        assert!(
            used.would_exceed(&capped, 1_000_001, cheapest).is_some(),
            "one token, one unit, over"
        );
    }

    #[test]
    fn a_cost_projection_after_nine_dimes_fits_a_tenth_and_not_a_hair_more() {
        let price = Pricing::per_mtok(1.0, 1.0).ok();
        let capped = limits(None, None, None, Some(1.0));
        let mut used = Totals::default();
        for _ in 0..9 {
            used.add_reply(usage(100_000, 0), price);
        }

        assert_eq!(used.would_exceed(&capped, 100_000, price), None);
        assert!(used.would_exceed(&capped, 100_001, price).is_some());
    }

    #[test]
    fn the_largest_counts_at_the_largest_price_saturate_the_cost_and_reach_any_limit() {
        let top = Pricing {
            input_micros_per_mtok: u64::MAX,
            output_micros_per_mtok: u64::MAX,
        };
        let mut used = Totals::default();
        used.add_reply(usage(u64::MAX, u64::MAX), Some(top));
        used.add_reply(usage(u64::MAX, u64::MAX), Some(top));
        let capped = limits(None, None, None, Some(1e20));

        assert_eq!(used.cost_units, u128::MAX, "saturated, not wrapped");
        assert!(used.reached(&capped, true).is_some());
        assert!(
            Totals::default()
                .would_exceed(&capped, u64::MAX, Some(top))
                .is_some()
        );
    }

    #[test]
    fn a_cost_projection_needs_a_price_and_an_unpriced_model_is_not_guessed() {
        let used = Totals {
            cost_units: cost::from_usd(1.9),
            ..Totals::default()
        };
        assert_eq!(
            used.would_exceed(&limits(None, None, None, Some(2.0)), 999_999_999, None),
            None
        );
    }

    #[test]
    fn tokens_are_judged_before_cost_and_an_unset_limit_predicts_nothing() {
        let used = Totals {
            tokens: 90,
            cost_units: cost::from_usd(1.9),
            ..Totals::default()
        };
        let price = Pricing::per_mtok(1_000_000.0, 0.0).ok();
        let both = limits(None, None, Some(100), Some(2.0));

        let reason = used
            .would_exceed(&both, 50, price)
            .expect("both would be crossed");
        assert!(reason.contains("tokens"), "{reason}");
        assert_eq!(used.would_exceed(&Limits::default(), u64::MAX, price), None);
    }

    #[test]
    fn a_projection_that_overflows_a_count_still_exceeds_rather_than_wrapping() {
        let used = Totals {
            tokens: u64::MAX - 1,
            ..Totals::default()
        };
        assert!(
            used.would_exceed(&limits(None, None, Some(5), None), 10, None)
                .is_some()
        );
    }

    #[test]
    fn the_estimate_is_a_quarter_of_the_prompt_messages_and_tool_bytes() {
        let request = ModelRequest {
            system_prompt: "s".repeat(400),
            messages: vec![
                Message::user("hello there"),
                Message::assistant("general kenobi"),
            ],
            tools: ToolDefinition::bash(),
            params: serde_json::Map::new(),
            reasoning_effort: None,
        };
        let bytes = 400
            + serde_json::to_string(&request.messages[0]).unwrap().len()
            + serde_json::to_string(&request.messages[1]).unwrap().len()
            + serde_json::to_string(&request.tools).unwrap().len();

        assert_eq!(estimate_input_tokens(&request), (bytes / 4) as u64);
    }

    #[test]
    fn a_request_with_nothing_in_it_is_a_tiny_estimate_and_more_text_is_a_bigger_one() {
        let mut request = ModelRequest {
            system_prompt: String::new(),
            messages: Vec::new(),
            tools: Vec::new(),
            params: serde_json::Map::new(),
            reasoning_effort: None,
        };
        let empty = estimate_input_tokens(&request);
        request.messages.push(Message::user("x".repeat(4_000)));
        let with_text = estimate_input_tokens(&request);

        assert!(empty <= 1, "{empty}");
        assert!(with_text >= 1_000, "{with_text}");
    }

    #[test]
    fn the_calibration_is_what_the_provider_counted_over_what_was_estimated() {
        assert_eq!(calibration(2_000, 1_000), Some(2.0));
        assert_eq!(calibration(500, 1_000), Some(0.5));
        assert_eq!(calibration(1_000, 1_000), Some(1.0));
    }

    #[test]
    fn the_calibration_is_clamped_so_one_odd_reply_cannot_run_away() {
        assert_eq!(calibration(1_000_000, 1_000), Some(4.0));
        assert_eq!(calibration(1, 1_000), Some(0.25));
    }

    #[test]
    fn nothing_is_learned_from_a_reply_that_reported_no_usage_or_a_request_with_no_estimate() {
        assert_eq!(calibration(0, 1_000), None);
        assert_eq!(calibration(1_000, 0), None);
    }

    #[test]
    fn scaling_rounds_up_and_a_ratio_of_one_changes_nothing() {
        assert_eq!(scaled(1_000, 1.0), 1_000);
        assert_eq!(scaled(1_000, 1.5), 1_500);
        assert_eq!(scaled(3, 0.5), 2, "1.5 rounds up");
        assert_eq!(scaled(0, 4.0), 0);
    }

    fn all_four() -> Limits {
        limits(Some(10), Some(40), Some(2_000_000), Some(2.0))
    }

    #[test]
    fn the_line_names_what_is_left_of_every_configured_limit_in_a_fixed_order() {
        let used = Totals {
            turns: 7,
            requests: 28,
            tokens: 1_660_000,
            cost_units: cost::from_usd(0.42),
        };

        assert_eq!(
            used.remaining(&all_four(), true),
            "[budget left: 3 turns, 12 requests, 340,000 tokens, $1.58]"
        );
    }

    #[test]
    fn only_the_configured_dimensions_appear() {
        let used = Totals {
            turns: 7,
            requests: 28,
            tokens: 9,
            cost_units: cost::from_usd(0.42),
        };

        assert_eq!(
            used.remaining(&limits(None, Some(40), None, None), true),
            "[budget left: 12 requests]"
        );
        assert_eq!(
            used.remaining(&limits(Some(10), None, None, Some(2.0)), true),
            "[budget left: 3 turns, $1.58]"
        );
    }

    #[test]
    fn what_is_left_never_goes_below_zero() {
        let over = Totals {
            turns: 11,
            requests: 40,
            tokens: 2_500_000,
            cost_units: cost::from_usd(2.75),
        };

        assert_eq!(
            over.remaining(&all_four(), true),
            "[budget left: 0 turns, 0 requests, 0 tokens, $0.00]"
        );
    }

    #[test]
    fn dollars_are_rounded_down_so_the_model_is_never_told_it_has_more() {
        let left = |spent: f64| {
            Totals {
                cost_units: cost::from_usd(spent),
                ..Totals::default()
            }
            .remaining(&limits(None, None, None, Some(2.0)), true)
        };

        assert_eq!(left(0.411), "[budget left: $1.58]", "$1.589 left");
        assert_eq!(left(1.995), "[budget left: $0.00]", "half a cent left");
        assert_eq!(left(0.0), "[budget left: $2.00]");
    }

    #[test]
    fn a_remainder_that_floating_point_leaves_a_hair_short_still_reads_as_the_cent() {
        let used = Totals {
            cost_units: cost::from_usd(0.1),
            ..Totals::default()
        };

        // 0.3 - 0.1 is 0.19999999999999998 in floating point.
        assert_eq!(
            used.remaining(&limits(None, None, None, Some(0.3)), true),
            "[budget left: $0.20]"
        );
    }

    #[test]
    fn large_counts_and_dollars_carry_thousands_separators() {
        let used = Totals {
            requests: 1,
            tokens: 1,
            cost_units: cost::from_usd(0.0),
            ..Totals::default()
        };

        assert_eq!(
            used.remaining(
                &limits(None, Some(1_001), Some(12_345_678), Some(1234.567)),
                true
            ),
            "[budget left: 1,000 requests, 12,345,677 tokens, $1,234.56]"
        );
    }

    #[test]
    fn a_cost_limit_on_an_unpriced_model_says_so_instead_of_a_figure() {
        let used = Totals {
            turns: 7,
            requests: 28,
            cost_units: cost::from_usd(0.42),
            ..Totals::default()
        };

        assert_eq!(
            used.remaining(&limits(Some(10), Some(40), None, Some(2.0)), false),
            "[budget left: 3 turns, 12 requests, cost unpriced]"
        );
        assert_eq!(
            used.remaining(&limits(None, Some(40), None, None), false),
            "[budget left: 12 requests]",
            "no cost limit, nothing to say about cost"
        );
    }
}
