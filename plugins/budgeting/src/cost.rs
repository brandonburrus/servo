//! Cost as the whole number a price is stated in, so that adding it up is exact.
//!
//! A price is micro-USD per million tokens, so tokens times price is micro-USD times
//! a million: a unit is a trillionth of a dollar. Summing each request's dollars as
//! floats drifts (ten requests of $0.10 make 0.9999999999999999), and a cap that is
//! compared against a drifting sum is missed by the last request. The enforcement and
//! the usage report both count in these units and become dollars once, to print.
//!
//! A reply is priced from its own usage: the tier its input falls in sets every rate
//! for the request, and the input is split into the part the provider read from its
//! cache, the part it wrote into it, and the rest, each at its own rate.

use servo_agent_sdk::Pricing;
use servo_agent_sdk::protocol::Usage;

/// Units in a dollar: a million for micro-USD and a million for tokens per million.
const UNITS_PER_USD: f64 = 1.0e12;

/// What `usage` costs at `price`, in units.
///
/// The request pays the rates of the tier its `input_tokens` falls in, output
/// included. `cached_tokens` and `cache_write_tokens` are parts of `input_tokens`,
/// not additions to it, so each is priced at its own rate and only the remainder at
/// the input rate; a cache rate the price does not state is the input rate.
///
/// Saturates rather than wrapping: two `u64` token counts at two `u64` rates fit a
/// `u128` apart, and only their sum could overflow it.
pub(crate) fn of_usage(usage: Usage, price: &Pricing) -> u128 {
    let rates = price.rates_for(usage.input_tokens);
    // The cache counts are parts of `input_tokens`, so a count past what is left of
    // it is a provider's bad number and is taken as all that is left.
    let cached = usage.cached_tokens.unwrap_or(0).min(usage.input_tokens);
    let written = usage
        .cache_write_tokens
        .unwrap_or(0)
        .min(usage.input_tokens - cached);
    let fresh = usage.input_tokens - cached - written;
    let at = |tokens: u64, rate: u64| u128::from(tokens) * u128::from(rate);
    at(fresh, rates.input_micros_per_mtok)
        .saturating_add(at(cached, rates.cache_read_micros()))
        .saturating_add(at(written, rates.cache_write_micros()))
        .saturating_add(at(usage.output_tokens, rates.output_micros_per_mtok))
}

/// What `tokens` of input cost at `price`, in units, for a request not yet sent.
///
/// All of it is priced at the input rate of the tier it falls in, because what the
/// provider will serve from its cache is not known until it replies. Ceiling: that
/// overstates a request the provider bills cache reads for less, so a cost cap can
/// refuse a request that would have fit. Upgrade path: scale the projection by the
/// cached share the session's last reply reported.
pub(crate) fn of_input(tokens: u64, price: &Pricing) -> u128 {
    u128::from(tokens) * u128::from(price.rates_for(tokens).input_micros_per_mtok)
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
mod tests;
