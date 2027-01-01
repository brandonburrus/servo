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

use servo_agent_plugin_sdk::protocol::{CacheTtl, Usage};
use servo_agent_plugin_sdk::{COST_UNITS_PER_USD, Pricing, cost_of_reply};

/// What a reply with `usage` cost, in units: what its provider says it charged, else
/// what it comes to at `price`, with cache writes that were to last for `ttl`. The host
/// counts the same way.
pub(crate) fn of_usage(
    usage: Usage,
    ttl: Option<CacheTtl>,
    price: Option<&Pricing>,
) -> Option<u128> {
    cost_of_reply(usage, ttl, price)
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
    (usd * COST_UNITS_PER_USD).round() as u128
}

/// Units as dollars, for printing.
pub(crate) fn to_usd(units: u128) -> f64 {
    units as f64 / COST_UNITS_PER_USD
}

#[cfg(test)]
mod tests;
