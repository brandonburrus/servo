use servo_agent_plugin_sdk::{Rates, Tier};

use super::*;

fn usage(input_tokens: u64, output_tokens: u64) -> Usage {
    Usage::new(input_tokens, output_tokens, None, None)
}

/// What `usage` comes to at `price` when the provider does not say what it charged.
fn of_usage(usage: Usage, price: &Pricing) -> u128 {
    super::of_usage(usage, None, Some(price)).expect("a priced reply")
}

#[test]
fn a_stated_charge_is_the_cost_whatever_the_tokens_come_to() {
    let charged = usage(1_000_000, 0).with_charged_nano_usd(Some(5));
    let price = Pricing::per_mtok(1.0, 1.0).unwrap();
    assert_eq!(super::of_usage(charged, None, Some(&price)), Some(5_000));
    assert_eq!(super::of_usage(charged, None, None), Some(5_000));
    assert_eq!(super::of_usage(usage(1, 1), None, None), None);
}

#[test]
fn a_usage_costs_its_tokens_times_the_price_in_each_direction() {
    let price = Pricing::per_mtok(1.25, 10.0).unwrap();

    // 2M in at $1.25 and 0.5M out at $10: $2.50 + $5.00.
    assert_eq!(
        of_usage(usage(2_000_000, 500_000), &price),
        7_500_000_000_000
    );
    assert_eq!(of_input(2_000_000, &price), 2_500_000_000_000);
    assert_eq!(of_usage(usage(0, 0), &price), 0);
}

/// A price with its own cache rates, in USD per million tokens.
fn priced(input: f64, output: f64, read: Option<f64>, write: Option<f64>) -> Pricing {
    Pricing::new(Rates::per_mtok(input, output, read, write).unwrap())
}

/// A reply that read `cached` and wrote `written` of its `input` tokens.
fn cache_usage(input: u64, output: u64, cached: Option<u64>, written: Option<u64>) -> Usage {
    Usage::new(input, output, cached, written)
}

/// `input_tokens` is the whole prompt and `cached_tokens` is part of it, so the
/// cached part is priced at the cache read rate and only the rest at the input
/// rate; adding the cached tokens on top would charge them twice.
#[test]
fn cached_tokens_are_priced_at_the_cache_read_rate_and_the_rest_at_the_input_rate() {
    let price = priced(1.25, 10.0, Some(0.125), None);

    let units = of_usage(
        cache_usage(2_000_000, 500_000, Some(1_500_000), None),
        &price,
    );

    // 0.5M fresh at $1.25, 1.5M cached at $0.125, 0.5M out at $10:
    // $0.625 + $0.1875 + $5.00.
    assert_eq!(units, 5_812_500_000_000);
}

/// A cache write is part of the prompt too, billed above the input rate by
/// providers that charge for writing the cache.
#[test]
fn cache_written_tokens_are_priced_at_the_cache_write_rate() {
    let price = priced(1.25, 10.0, Some(0.125), Some(1.5));

    let units = of_usage(
        cache_usage(2_000_000, 100_000, Some(1_000_000), Some(500_000)),
        &price,
    );

    // 0.5M fresh at $1.25, 1M cached at $0.125, 0.5M written at $1.50, 0.1M out
    // at $10: $0.625 + $0.125 + $0.75 + $1.00.
    assert_eq!(units, 2_500_000_000_000);
}

/// A provider that reports more cached tokens than the prompt held has a bad
/// count; the cost cannot go below what the whole prompt would cost cached, and
/// the subtraction cannot wrap.
#[test]
fn more_cached_tokens_than_input_are_clamped_to_the_input() {
    let price = priced(1.25, 10.0, Some(0.125), Some(1.5));

    let units = of_usage(cache_usage(1_000_000, 0, Some(5_000_000), None), &price);

    // All 1M input at the cache read rate $0.125, nothing fresh.
    assert_eq!(units, 125_000_000_000);
}

/// Reads come first and a write is clamped to what the reads left of the prompt,
/// so no input token is priced twice.
#[test]
fn cache_writes_are_clamped_to_the_input_the_cached_tokens_left() {
    let price = priced(1.25, 10.0, Some(0.125), Some(1.5));

    let units = of_usage(
        cache_usage(1_000_000, 0, Some(600_000), Some(900_000)),
        &price,
    );

    // 0.6M cached at $0.125 and the remaining 0.4M written at $1.50.
    assert_eq!(units, 675_000_000_000);
}

/// $1 in and $10 out, then $2 in and $15 out for a request whose input is more
/// than 200,000 tokens.
fn tiered() -> Pricing {
    Pricing::new(Rates::per_mtok(1.0, 10.0, None, None).unwrap()).with_tiers([Tier::new(
        200_000,
        Rates::per_mtok(2.0, 15.0, None, None).unwrap(),
    )])
}

/// "More than" is the provider's wording, so a prompt of exactly the threshold
/// is still the base price and one token past it is the tier's.
#[test]
fn a_request_exactly_at_a_tier_threshold_pays_the_base_and_one_token_more_pays_the_tier() {
    let price = tiered();

    // 200,000 in at $1 and 10,000 out at $10.
    assert_eq!(of_usage(usage(200_000, 10_000), &price), 300_000_000_000);
    // 200,001 in at $2 and 10,000 out at $15.
    assert_eq!(of_usage(usage(200_001, 10_000), &price), 550_002_000_000);
}

/// A long prompt raises the rate of every token in the request, not only of the
/// ones past the threshold, and of the reply and the cache counts with them.
#[test]
fn a_tier_prices_the_whole_request_including_its_output_and_cache_counts() {
    let tier = Rates::per_mtok(2.0, 15.0, Some(0.5), Some(3.0)).unwrap();
    let price = Pricing::new(Rates::per_mtok(1.0, 10.0, Some(0.1), Some(1.25)).unwrap())
        .with_tiers([Tier::new(200_000, tier)]);

    let units = of_usage(
        cache_usage(1_000_000, 100_000, Some(400_000), Some(100_000)),
        &price,
    );

    // 0.5M fresh at $2, 0.4M cached at $0.50, 0.1M written at $3, 0.1M out at
    // $15: $1.00 + $0.20 + $0.30 + $1.50.
    assert_eq!(units, 3_000_000_000_000);
}

/// The projection before a request cannot know what the provider will serve from
/// its cache, so it prices all the input at the input rate of the tier the input
/// falls in: a ceiling, never below the cost the reply will report.
#[test]
fn a_projection_prices_all_the_input_at_its_tiers_input_rate_ignoring_cache_rates() {
    let price = Pricing::new(Rates::per_mtok(1.0, 10.0, Some(0.1), Some(1.25)).unwrap())
        .with_tiers([Tier::new(
            200_000,
            Rates::per_mtok(2.0, 15.0, Some(0.2), None).unwrap(),
        )]);

    assert_eq!(of_input(200_000, &price), 200_000_000_000, "the base rate");
    assert_eq!(
        of_input(200_001, &price),
        400_002_000_000,
        "the tier's rate"
    );
    assert_eq!(of_input(0, &price), 0);
}

/// A price that states no cache rate charges the cached and written parts as
/// input, which is what the cost was before cache rates existed.
#[test]
fn cache_counts_are_priced_at_the_input_rate_when_the_price_states_no_cache_rates() {
    let price = priced(1.25, 10.0, None, None);
    let plain = usage(2_000_000, 500_000);

    let cached = cache_usage(2_000_000, 500_000, Some(1_500_000), Some(100_000));

    assert_eq!(of_usage(cached, &price), of_usage(plain, &price));
}

/// `0` is a stated rate, not an absent one: a provider that serves cache reads
/// for nothing must not be charged the input rate for them.
#[test]
fn a_cache_read_rate_of_zero_is_free_and_not_the_input_rate() {
    let price = priced(1.25, 10.0, Some(0.0), None);

    let units = of_usage(cache_usage(2_000_000, 0, Some(2_000_000), None), &price);

    assert_eq!(units, 0);
}

#[test]
fn a_reply_with_no_input_costs_only_its_output_whatever_the_cache_counts_say() {
    let price = priced(1.25, 10.0, Some(0.125), Some(1.5));

    let units = of_usage(cache_usage(0, 100_000, Some(5), Some(5)), &price);

    assert_eq!(units, 1_000_000_000_000, "0.1M out at $10");
}

#[test]
fn the_cache_counts_at_the_top_of_their_range_saturate_instead_of_wrapping() {
    let top = Pricing::new(
        Rates::new(u64::MAX, u64::MAX)
            .with_cache_read_micros_per_mtok(Some(u64::MAX))
            .with_cache_write_micros_per_mtok(Some(u64::MAX)),
    );
    let max = u128::from(u64::MAX);

    // The three parts of the input are one `u64`'s worth of tokens together.
    let input_only = cache_usage(u64::MAX, 0, Some(u64::MAX / 2), Some(u64::MAX / 4));
    assert_eq!(of_usage(input_only, &top), max * max);
    let with_output = cache_usage(u64::MAX, u64::MAX, Some(u64::MAX / 2), Some(u64::MAX / 4));
    assert_eq!(of_usage(with_output, &top), u128::MAX);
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
    let top = Pricing::new(Rates::new(u64::MAX, u64::MAX));

    assert_eq!(
        of_input(u64::MAX, &top),
        u128::from(u64::MAX) * u128::from(u64::MAX)
    );
    assert_eq!(of_usage(usage(u64::MAX, u64::MAX), &top), u128::MAX);
    assert_eq!(from_usd(f64::MAX), u128::MAX);
}

#[test]
fn an_amount_that_is_not_a_positive_number_is_nothing() {
    assert_eq!(from_usd(-1.0), 0);
    assert_eq!(from_usd(f64::NAN), 0);
    assert_eq!(from_usd(0.0), 0);
}
