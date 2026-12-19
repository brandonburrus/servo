//! Cost as the whole number a price is stated in, so that adding it up is exact.
//!
//! A price is micro-USD per million tokens, so tokens times price is micro-USD times
//! a million: a unit is a trillionth of a dollar. Summing each request's dollars as
//! floats drifts (ten requests of $0.10 make 0.9999999999999999), and a cap that is
//! compared against a drifting sum is missed by the last request. The enforcement and
//! the usage report both count in these units and become dollars once, to print.

use servo_agent_sdk::Pricing;
use servo_agent_sdk::protocol::Usage;

/// Units in a dollar: a million for micro-USD and a million for tokens per million.
const UNITS_PER_USD: f64 = 1.0e12;

/// What `usage` costs at `price`, in units.
///
/// Saturates rather than wrapping: two `u64` token counts at two `u64` rates fit a
/// `u128` apart, and only their sum could overflow it.
pub(crate) fn of_usage(usage: Usage, price: Pricing) -> u128 {
    of_input(usage.input_tokens, price)
        .saturating_add(u128::from(usage.output_tokens) * u128::from(price.output_micros_per_mtok))
}

/// What `tokens` of input cost at `price`, in units.
pub(crate) fn of_input(tokens: u64, price: Pricing) -> u128 {
    u128::from(tokens) * u128::from(price.input_micros_per_mtok)
}

/// A dollar amount as units, rounded to the nearest, so that a limit written as
/// `0.1` is the same number the sum of ten dimes reaches.
///
/// Saturates at the top and reads a negative or non-finite amount as nothing,
/// which `as` does for a float.
pub(crate) fn from_usd(usd: f64) -> u128 {
    (usd * UNITS_PER_USD).round() as u128
}

/// Units as dollars, for printing.
pub(crate) fn to_usd(units: u128) -> f64 {
    units as f64 / UNITS_PER_USD
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(input_tokens: u64, output_tokens: u64) -> Usage {
        Usage {
            input_tokens,
            output_tokens,
            cached_tokens: None,
            cache_write_tokens: None,
        }
    }

    #[test]
    fn a_usage_costs_its_tokens_times_the_price_in_each_direction() {
        let price = Pricing::per_mtok(1.25, 10.0).unwrap();

        // 2M in at $1.25 and 0.5M out at $10: $2.50 + $5.00.
        assert_eq!(
            of_usage(usage(2_000_000, 500_000), price),
            7_500_000_000_000
        );
        assert_eq!(of_input(2_000_000, price), 2_500_000_000_000);
        assert_eq!(of_usage(usage(0, 0), price), 0);
    }

    /// `input_tokens` is the whole prompt and the cache counts are parts of it, so
    /// pricing the cached part again, or at another rate, would be a different
    /// ceiling than the one ADR-0028 records: every input token at the input rate.
    #[test]
    fn cached_tokens_are_priced_as_the_input_they_are_part_of() {
        let price = Pricing::per_mtok(1.25, 10.0).unwrap();
        let plain = usage(2_000_000, 500_000);
        let cached = Usage {
            cached_tokens: Some(1_500_000),
            cache_write_tokens: Some(100_000),
            ..plain
        };
        let all_cached = Usage {
            cached_tokens: Some(2_000_000),
            ..plain
        };

        assert_eq!(of_usage(cached, price), of_usage(plain, price));
        assert_eq!(of_usage(all_cached, price), of_usage(plain, price));
    }

    #[test]
    fn a_dollar_is_a_trillion_units_and_prints_back_as_itself() {
        assert_eq!(from_usd(1.0), 1_000_000_000_000);
        assert_eq!(to_usd(2_040_000_000_000), 2.04);
        assert_eq!(to_usd(from_usd(1234.5)), 1234.5);
    }

    #[test]
    fn a_limit_is_rounded_to_the_nearest_unit_not_truncated() {
        // 0.1 and 0.7 are a hair under or over their decimal in binary; the units
        // are what the decimal says.
        assert_eq!(from_usd(0.1), 100_000_000_000);
        assert_eq!(from_usd(0.7), 700_000_000_000);
        assert_eq!(from_usd(0.000_000_000_000_6), 1, "0.6 of a unit rounds up");
    }

    #[test]
    fn counts_and_rates_at_the_top_of_their_range_saturate_instead_of_wrapping() {
        let top = Pricing {
            input_micros_per_mtok: u64::MAX,
            output_micros_per_mtok: u64::MAX,
        };

        assert_eq!(
            of_input(u64::MAX, top),
            u128::from(u64::MAX) * u128::from(u64::MAX)
        );
        assert_eq!(of_usage(usage(u64::MAX, u64::MAX), top), u128::MAX);
        assert_eq!(from_usd(f64::MAX), u128::MAX);
    }

    #[test]
    fn an_amount_that_is_not_a_positive_number_is_nothing() {
        assert_eq!(from_usd(-1.0), 0);
        assert_eq!(from_usd(f64::NAN), 0);
        assert_eq!(from_usd(0.0), 0);
    }
}
