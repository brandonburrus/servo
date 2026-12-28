use super::*;

fn price(input: f64, output: f64) -> Pricing {
    Pricing::per_mtok(input, output).unwrap()
}

fn rates(input: f64, output: f64, read: Option<f64>, write: Option<f64>) -> Rates {
    Rates::per_mtok(input, output, read, write).unwrap()
}

fn catalog(entries: &[(&str, &str, Pricing)]) -> PriceCatalog {
    let listings: Vec<_> = entries
        .iter()
        .map(|(provider, model, price)| (*provider, *model, Some(price.clone())))
        .collect();
    listed(&listings)
}

/// A catalog of listings, where `None` is a model a provider lists but cannot
/// price.
fn listed(entries: &[(&str, &str, Option<Pricing>)]) -> PriceCatalog {
    let mut providers: BTreeMap<String, BTreeMap<String, Option<Pricing>>> = BTreeMap::new();
    for (provider, model, listing) in entries {
        providers
            .entry((*provider).to_owned())
            .or_default()
            .insert((*model).to_owned(), listing.clone());
    }
    PriceCatalog::new(providers)
}

#[test]
fn a_price_is_stored_as_micro_usd_and_read_back_as_usd() {
    let pricing = price(1.25, 10.0);
    assert_eq!(pricing.rates().input_micros_per_mtok, 1_250_000);
    assert_eq!(pricing.rates().output_micros_per_mtok, 10_000_000);
    assert_eq!(pricing.input_per_mtok(), 1.25);
    assert_eq!(pricing.output_per_mtok(), 10.0);
}

#[test]
fn a_free_model_is_a_valid_price() {
    let pricing = price(0.0, 0.0);
    assert_eq!(pricing.rates().input_micros_per_mtok, 0);
    assert_eq!(pricing.rates().output_micros_per_mtok, 0);
    assert_eq!(pricing.cost_usd(5_000_000, 5_000_000), 0.0);
}

#[test]
fn a_rate_is_rounded_to_the_nearest_micro_usd() {
    let pricing = price(1.234_567_4, 1.234_567_6);
    assert_eq!(pricing.rates().input_micros_per_mtok, 1_234_567);
    assert_eq!(pricing.rates().output_micros_per_mtok, 1_234_568);
}

#[test]
fn a_negative_rate_is_refused_and_named() {
    assert_eq!(
        Pricing::per_mtok(-0.01, 1.0),
        Err(PricingError::Negative { rate: "input" })
    );
    assert_eq!(
        Pricing::per_mtok(1.0, -3.0),
        Err(PricingError::Negative { rate: "output" })
    );
    assert_eq!(
        Rates::per_mtok(1.0, 1.0, Some(-1.0), None),
        Err(PricingError::Negative { rate: "cache read" })
    );
    assert_eq!(
        Rates::per_mtok(1.0, 1.0, None, Some(-1.0)),
        Err(PricingError::Negative {
            rate: "cache write"
        })
    );
}

#[test]
fn a_rate_that_is_not_a_number_is_refused() {
    assert_eq!(
        Pricing::per_mtok(f64::NAN, 1.0),
        Err(PricingError::NotFinite { rate: "input" })
    );
    assert_eq!(
        Pricing::per_mtok(1.0, f64::INFINITY),
        Err(PricingError::NotFinite { rate: "output" })
    );
    assert_eq!(
        Pricing::per_mtok(f64::NEG_INFINITY, 1.0),
        Err(PricingError::NotFinite { rate: "input" })
    );
    assert_eq!(
        CacheRates::per_mtok(Some(f64::NAN), None),
        Err(PricingError::NotFinite { rate: "cache read" })
    );
}

/// Negative zero is zero, not a negative price.
#[test]
fn negative_zero_is_free() {
    let pricing = Pricing::per_mtok(-0.0, 0.0).unwrap();
    assert_eq!(pricing.rates().input_micros_per_mtok, 0);
}

#[test]
fn a_rate_beyond_what_micro_usd_can_hold_is_refused() {
    assert_eq!(
        Pricing::per_mtok(1.0, 1.0e30),
        Err(PricingError::TooLarge { rate: "output" })
    );
    // The first value past `u64::MAX` micro-USD, which a saturating cast would
    // have silently accepted as the largest one.
    assert_eq!(
        Pricing::per_mtok(1.85e13, 1.0),
        Err(PricingError::TooLarge { rate: "input" })
    );
    assert!(Pricing::per_mtok(1.8e13, 1.0).is_ok());
}

#[test]
fn a_pricing_error_names_the_rate_it_refused() {
    for error in [
        Pricing::per_mtok(f64::NAN, 1.0),
        Pricing::per_mtok(-1.0, 1.0),
        Pricing::per_mtok(1.0e30, 1.0),
    ] {
        assert_eq!(error.unwrap_err().rate(), "input");
    }
    assert_eq!(Pricing::per_mtok(1.0, -1.0).unwrap_err().rate(), "output");
    assert_eq!(
        CacheRates::per_mtok(None, Some(-1.0)).unwrap_err().rate(),
        "cache write"
    );
}

#[test]
fn a_pricing_error_reads_as_a_sentence_without_a_period() {
    assert_eq!(
        PricingError::Negative { rate: "input" }.to_string(),
        "the input price is negative"
    );
    assert_eq!(
        PricingError::NotFinite { rate: "output" }.to_string(),
        "the output price is not a finite number"
    );
    assert_eq!(
        PricingError::TooLarge { rate: "cache read" }.to_string(),
        "the cache read price is too large to represent"
    );
}

#[test]
fn a_cost_is_the_tokens_times_each_rate() {
    let pricing = price(1.25, 10.0);
    let cost = pricing.cost_usd(2_000_000, 500_000);
    assert!((cost - 7.5).abs() < 1e-9, "2M in at 1.25 + 0.5M out at 10");
    assert_eq!(pricing.cost_usd(0, 0), 0.0);
}

#[test]
fn a_cost_of_the_most_tokens_at_the_highest_rate_is_finite_not_wrapped() {
    let pricing = Pricing::new(Rates {
        input_micros_per_mtok: u64::MAX,
        output_micros_per_mtok: u64::MAX,
        cache_read_micros_per_mtok: None,
        cache_write_micros_per_mtok: None,
        cache_write_stated: false,
    });
    let cost = pricing.cost_usd(u64::MAX, u64::MAX);
    assert!(cost.is_finite());
    // 2 * (2^64)^2 / 1e12 is about 6.8e26; a wrapped product would be tiny.
    assert!(cost > 6.0e26, "{cost}");
}

#[test]
fn a_cache_rate_left_out_is_the_input_rate() {
    let plain = rates(2.0, 8.0, None, None);
    assert_eq!(plain.cache_read_micros(), 2_000_000);
    assert_eq!(plain.cache_write_micros(None), 2_000_000);
    assert_eq!(plain.cache_read_per_mtok(), None);

    let stated = rates(2.0, 8.0, Some(0.2), Some(2.5));
    assert_eq!(stated.cache_read_micros(), 200_000);
    assert_eq!(stated.cache_write_micros(None), 2_500_000);
    assert_eq!(stated.cache_read_per_mtok(), Some(0.2));
    assert_eq!(stated.cache_write_per_mtok(), Some(2.5));
}

#[test]
fn a_free_cache_read_is_stated_not_left_out() {
    let free = rates(2.0, 8.0, Some(0.0), None);
    assert_eq!(free.cache_read_micros(), 0, "0 is a rate, not an absence");
    assert_eq!(free.cache_write_micros(None), 2_000_000);
}

#[test]
fn a_request_pays_the_highest_tier_its_input_is_more_than() {
    let base = rates(1.0, 4.0, None, None);
    let mid = rates(2.0, 6.0, None, None);
    let top = rates(3.0, 9.0, None, None);
    let pricing = Pricing::new(base).with_tiers([
        Tier {
            over_input_tokens: 128_000,
            rates: top,
        },
        Tier {
            over_input_tokens: 32_000,
            rates: mid,
        },
    ]);

    assert_eq!(pricing.rates_for(0), base);
    assert_eq!(pricing.rates_for(32_000), base, "equal is not more than");
    assert_eq!(pricing.rates_for(32_001), mid);
    assert_eq!(pricing.rates_for(128_000), mid);
    assert_eq!(pricing.rates_for(128_001), top);
    assert_eq!(pricing.rates_for(u64::MAX), top);
    assert_eq!(pricing.rates(), base, "the base rates are still the base");
}

#[test]
fn tiers_are_held_in_order_and_a_repeated_threshold_keeps_the_later() {
    let first = rates(2.0, 2.0, None, None);
    let second = rates(5.0, 5.0, None, None);
    let low = rates(1.5, 1.5, None, None);
    let pricing = Pricing::new(rates(1.0, 1.0, None, None)).with_tiers([
        Tier {
            over_input_tokens: 200_000,
            rates: first,
        },
        Tier {
            over_input_tokens: 100_000,
            rates: low,
        },
        Tier {
            over_input_tokens: 200_000,
            rates: second,
        },
    ]);

    let thresholds: Vec<u64> = pricing
        .tiers()
        .iter()
        .map(|tier| tier.over_input_tokens)
        .collect();
    assert_eq!(thresholds, [100_000, 200_000]);
    assert_eq!(pricing.rates_for(250_000), second);
}

#[test]
fn a_flat_price_has_no_tiers_and_pays_its_base_at_any_size() {
    let pricing = price(1.0, 2.0);
    assert!(pricing.tiers().is_empty());
    assert_eq!(pricing.rates_for(u64::MAX), pricing.rates());
}

#[test]
fn a_cost_uses_the_rates_of_the_tier_the_request_falls_in() {
    let pricing = Pricing::per_mtok(1.0, 10.0).unwrap().with_tiers([Tier {
        over_input_tokens: 200_000,
        rates: rates(2.0, 15.0, None, None),
    }]);
    // 100k in at $1 plus 10k out at $10.
    let small = pricing.cost_usd(100_000, 10_000);
    assert!((small - 0.2).abs() < 1e-9, "{small}");
    // 300k in at $2 plus 10k out at $15.
    let large = pricing.cost_usd(300_000, 10_000);
    assert!((large - 0.75).abs() < 1e-9, "{large}");
}

#[test]
fn stated_cache_rates_replace_the_prices_own_in_the_base_and_every_tier() {
    let pricing = Pricing::new(rates(1.0, 4.0, Some(0.1), Some(1.25)))
        .with_tiers([Tier {
            over_input_tokens: 100_000,
            rates: rates(2.0, 8.0, Some(0.2), None),
        }])
        .with_cache_rates(CacheRates::per_mtok(Some(0.05), None).unwrap());

    assert_eq!(pricing.rates().cache_read_per_mtok(), Some(0.05));
    assert_eq!(
        pricing.rates().cache_write_per_mtok(),
        Some(1.25),
        "a rate not stated is kept"
    );
    let tier = pricing.tiers()[0].rates;
    assert_eq!(tier.cache_read_per_mtok(), Some(0.05), "flat, not scaled");
    assert_eq!(tier.cache_write_per_mtok(), None);
}

#[test]
fn stating_no_cache_rates_changes_nothing() {
    let pricing = Pricing::new(rates(1.0, 4.0, Some(0.1), None));
    assert_eq!(
        pricing.clone().with_cache_rates(CacheRates::default()),
        pricing
    );
    assert!(CacheRates::default().is_empty());
    assert!(!CacheRates::per_mtok(Some(0.0), None).unwrap().is_empty());
}

#[test]
fn cache_rates_fall_back_field_by_field() {
    let model = CacheRates::per_mtok(Some(0.1), None).unwrap();
    let provider = CacheRates::per_mtok(Some(0.5), Some(2.0)).unwrap();
    let merged = model.or(provider);
    assert_eq!(merged.read_micros_per_mtok, Some(100_000));
    assert_eq!(merged.write_micros_per_mtok, Some(2_000_000));
}

#[test]
fn a_models_own_price_wins_over_its_providers() {
    let provider = price(3.0, 15.0);
    let model = price(1.0, 5.0);
    let table = PriceTable::new()
        .with_provider("anthropic", provider.clone())
        .with_model("anthropic", "haiku", model.clone());
    assert_eq!(table.get("anthropic", "haiku"), Some(model));
    assert_eq!(table.get("anthropic", "sonnet"), Some(provider));
}

#[test]
fn a_model_with_no_price_anywhere_is_unpriced() {
    let stated = price(1.0, 5.0);
    let table = PriceTable::new()
        .with_provider("anthropic", stated.clone())
        .with_model("openai", "mini", stated.clone());
    assert_eq!(table.get("openai", "other"), None, "no provider price");
    assert_eq!(table.get("local", "mini"), None, "another provider's model");
    assert_eq!(
        table.get("anthropic", "mini"),
        Some(stated),
        "falls to the provider, not to openai's model"
    );
}

#[test]
fn an_empty_table_says_so_and_a_priced_one_does_not() {
    let free = price(0.0, 0.0);
    assert!(PriceTable::new().is_empty());
    assert!(
        !PriceTable::new()
            .with_provider("local", free.clone())
            .is_empty()
    );
    assert!(
        !PriceTable::new()
            .with_model("local", "m", free.clone())
            .is_empty()
    );
    assert!(
        !PriceTable::new()
            .with_catalog(catalog(&[("a", "m", free)]))
            .is_empty()
    );
    assert!(
        PriceTable::new()
            .with_catalog(PriceCatalog::default())
            .is_empty()
    );
}

#[test]
fn a_later_entry_for_the_same_key_replaces_the_earlier() {
    let first = price(1.0, 1.0);
    let second = price(2.0, 2.0);
    let table = PriceTable::new()
        .with_model("a", "m", first)
        .with_model("a", "m", second.clone());
    assert_eq!(table.get("a", "m"), Some(second));
}

#[test]
fn the_catalog_prices_a_model_nothing_else_prices() {
    let cataloged = price(1.25, 10.0);
    let table = PriceTable::new().with_catalog(catalog(&[("openai", "gpt-5", cataloged.clone())]));
    assert_eq!(table.get("openai", "gpt-5"), Some(cataloged));
    assert_eq!(table.get("openai", "other"), None);
}

#[test]
fn a_stated_price_replaces_the_catalogs_entirely_even_when_it_is_zero() {
    let cataloged = Pricing::new(rates(1.25, 10.0, Some(0.125), Some(1.5))).with_tiers([Tier {
        over_input_tokens: 200_000,
        rates: rates(2.5, 15.0, Some(0.25), None),
    }]);
    let table = PriceTable::new()
        .with_catalog(catalog(&[("openai", "gpt-5", cataloged.clone())]))
        .with_model("openai", "gpt-5", price(0.0, 0.0));

    let got = table.get("openai", "gpt-5").unwrap();
    assert_eq!(got, price(0.0, 0.0), "no cache rate or tier survives");
    assert_eq!(got.rates().cache_read_micros(), 0);

    let by_provider = PriceTable::new()
        .with_catalog(catalog(&[("openai", "gpt-5", cataloged)]))
        .with_provider("openai", price(4.0, 4.0));
    assert_eq!(by_provider.get("openai", "gpt-5"), Some(price(4.0, 4.0)));
}

#[test]
fn stated_cache_rates_refine_the_catalogs_price_and_win_over_its_cache_rates() {
    let cataloged = Pricing::new(rates(1.0, 4.0, Some(0.1), Some(1.25)));
    let table = PriceTable::new()
        .with_catalog(catalog(&[("openai", "gpt-5", cataloged)]))
        .with_provider_cache(
            "openai",
            CacheRates::per_mtok(Some(0.5), Some(3.0)).unwrap(),
        )
        .with_model_cache(
            "openai",
            "gpt-5",
            CacheRates::per_mtok(Some(0.2), None).unwrap(),
        );

    let got = table.get("openai", "gpt-5").unwrap().rates();
    assert_eq!(got.input_per_mtok(), 1.0, "the catalog still prices input");
    assert_eq!(got.cache_read_per_mtok(), Some(0.2), "the model's wins");
    assert_eq!(got.cache_write_per_mtok(), Some(3.0), "else the provider's");
}

#[test]
fn stated_cache_rates_refine_a_stated_price_and_leave_the_rest_at_the_input_rate() {
    let table = PriceTable::new()
        .with_provider("local", price(2.0, 8.0))
        .with_provider_cache("local", CacheRates::per_mtok(Some(0.2), None).unwrap());

    let got = table.get("local", "any").unwrap().rates();
    assert_eq!(got.cache_read_micros(), 200_000);
    assert_eq!(got.cache_write_micros(None), 2_000_000, "the input rate");
}

#[test]
fn a_cache_rate_without_a_price_prices_nothing() {
    let table = PriceTable::new()
        .with_provider_cache("local", CacheRates::per_mtok(Some(0.2), None).unwrap());
    assert_eq!(table.get("local", "any"), None);
    assert!(
        !table.is_empty(),
        "something is stated, though it prices nothing"
    );
}

#[test]
fn a_catalog_answers_for_the_provider_the_config_names() {
    let openai = price(1.0, 2.0);
    let github = price(3.0, 4.0);
    let catalog = catalog(&[
        ("openai", "gpt-4o", openai.clone()),
        ("github", "gpt-4o", github.clone()),
    ]);
    assert_eq!(catalog.get("openai", "gpt-4o"), Some(openai));
    assert_eq!(catalog.get("github", "gpt-4o"), Some(github));
}

#[test]
fn a_catalog_answers_for_another_provider_name_only_when_every_listing_agrees() {
    let agreed = price(1.0, 2.0);
    let catalog = catalog(&[
        ("openai", "gpt-5", agreed.clone()),
        ("azure", "gpt-5", agreed.clone()),
        ("openai", "gpt-4o", price(1.0, 2.0)),
        ("azure", "gpt-4o", price(3.0, 4.0)),
        ("azure", "tiered", agreed.clone()),
        (
            "github",
            "tiered",
            Pricing::new(agreed.rates()).with_tiers([Tier {
                over_input_tokens: 1,
                rates: rates(9.0, 9.0, None, None),
            }]),
        ),
    ]);

    assert_eq!(catalog.get("work-gateway", "gpt-5"), Some(agreed));
    assert_eq!(
        catalog.get("work-gateway", "gpt-4o"),
        None,
        "two prices, so nothing is guessed"
    );
    assert_eq!(
        catalog.get("work-gateway", "tiered"),
        None,
        "the same base with different tiers is not agreement"
    );
    assert_eq!(catalog.get("work-gateway", "unlisted"), None);
}

#[test]
fn a_model_one_provider_lists_answers_under_any_name_and_a_late_disagreement_still_cancels() {
    let only = price(1.0, 2.0);
    let agreed = price(5.0, 6.0);
    let catalog = catalog(&[
        ("a", "solo", only.clone()),
        ("a", "trio", agreed.clone()),
        ("b", "trio", agreed.clone()),
        ("c", "trio", price(7.0, 8.0)),
    ]);

    assert_eq!(catalog.get("elsewhere", "solo"), Some(only));
    assert_eq!(
        catalog.get("elsewhere", "trio"),
        None,
        "the third listing disagrees with the first two"
    );
    assert_eq!(
        catalog.get("a", "trio"),
        Some(agreed),
        "a provider the catalog uses is still answered for exactly"
    );
}

#[test]
fn a_listing_that_cannot_be_priced_is_final_for_its_own_provider() {
    let flat = price(1.0, 2.0);
    let catalog = listed(&[("a", "m", None), ("b", "m", Some(flat.clone()))]);

    assert_eq!(
        catalog.get("a", "m"),
        None,
        "b's price must not stand in for a's own, which the catalog could not read"
    );
    assert_eq!(catalog.get("b", "m"), Some(flat), "b is still priced");
}

#[test]
fn an_exact_priced_listing_is_final_even_when_another_provider_cannot_price_it() {
    let flat = price(1.0, 2.0);
    let catalog = listed(&[("a", "m", Some(flat.clone())), ("b", "m", None)]);

    assert_eq!(catalog.get("a", "m"), Some(flat));
    assert_eq!(catalog.get("b", "m"), None);
}

#[test]
fn an_unusable_listing_vetoes_agreement_for_a_name_the_catalog_does_not_use() {
    let flat = price(1.0, 2.0);
    // The unusable provider sorts first, in the middle, and last in turn: the
    // veto does not depend on which listing the index meets first.
    for unusable in ["0-first", "m-middle", "z-last"] {
        let catalog = listed(&[
            (unusable, "m", None),
            ("c", "m", Some(flat.clone())),
            ("n", "m", Some(flat.clone())),
        ]);
        assert_eq!(
            catalog.get("elsewhere", "m"),
            None,
            "{unusable}: priced listings that agree do not rescue an unusable one"
        );
        assert_eq!(catalog.get("c", "m"), Some(flat.clone()), "{unusable}");
    }
}

#[test]
fn an_unusable_listing_does_not_touch_the_agreement_on_other_models() {
    let flat = price(1.0, 2.0);
    let catalog = listed(&[
        ("a", "broken", None),
        ("a", "fine", Some(flat.clone())),
        ("b", "fine", Some(flat.clone())),
    ]);

    assert_eq!(catalog.get("elsewhere", "fine"), Some(flat));
    assert_eq!(catalog.get("elsewhere", "broken"), None);
}

#[test]
fn a_catalog_of_only_unusable_listings_prices_nothing_but_still_lists_them() {
    let catalog = listed(&[("a", "m", None), ("b", "m", None)]);

    assert!(catalog.is_empty(), "no model is priced");
    assert_eq!(catalog.get("a", "m"), None);
    assert_eq!(catalog.get("elsewhere", "m"), None);
    assert_eq!(catalog.iter().count(), 0);
    assert_eq!(catalog.listings().count(), 2);
}

#[test]
fn listings_yields_priced_and_unusable_ones_while_iter_yields_only_priced() {
    let flat = price(1.0, 2.0);
    let catalog = listed(&[
        ("b", "m2", None),
        ("a", "m1", Some(flat.clone())),
        ("a", "m0", None),
    ]);

    let listings: Vec<_> = catalog.listings().collect();
    assert_eq!(
        listings,
        [
            ("a", "m0", None),
            ("a", "m1", Some(&flat)),
            ("b", "m2", None)
        ]
    );
    let priced: Vec<_> = catalog.iter().collect();
    assert_eq!(priced, [("a", "m1", &flat)]);
    assert!(!catalog.is_empty());
}

#[test]
fn catalogs_that_differ_only_in_an_unusable_listing_are_not_equal() {
    let flat = price(1.0, 2.0);
    let without = catalog(&[("a", "m", flat.clone())]);
    let with = listed(&[("a", "m", Some(flat.clone())), ("b", "m", None)]);

    assert_ne!(without, with, "the veto is part of what a catalog says");
    assert_eq!(with, with.clone());
    assert_eq!(
        format!("{with:?}"),
        "PriceCatalog { models: 1 }",
        "the count is of priced models, however many listings there are"
    );
}

#[test]
fn an_empty_catalog_prices_nothing_and_says_so() {
    let empty = PriceCatalog::default();
    assert!(empty.is_empty());
    assert_eq!(empty.get("openai", "gpt-5"), None);
    assert!(PriceCatalog::new(BTreeMap::from([("p".to_owned(), BTreeMap::new())])).is_empty());
    assert!(!catalog(&[("p", "m", price(1.0, 1.0))]).is_empty());
}

#[test]
fn a_catalog_lists_every_price_and_prints_as_a_count() {
    let catalog = catalog(&[
        ("b", "m2", price(2.0, 2.0)),
        ("a", "m1", price(1.0, 1.0)),
        ("a", "m0", price(0.5, 0.5)),
    ]);
    let listed: Vec<(&str, &str)> = catalog
        .iter()
        .map(|(provider, model, _)| (provider, model))
        .collect();
    assert_eq!(listed, [("a", "m0"), ("a", "m1"), ("b", "m2")]);
    assert_eq!(format!("{catalog:?}"), "PriceCatalog { models: 3 }");
}

#[test]
fn cloning_a_catalog_shares_it_and_cloned_catalogs_compare_equal() {
    let one = catalog(&[("a", "m", price(1.0, 1.0))]);
    let two = one.clone();
    assert!(Arc::ptr_eq(&one.providers, &two.providers));
    assert_eq!(one, two);
}

/// The rates are the ones `cost_usd` uses, with the cache's share of the input at its
/// own.
#[test]
fn a_usage_costs_each_part_of_it_at_its_own_rate_in_exact_units() {
    let price = Pricing::new(rates(1.0, 10.0, Some(0.1), Some(2.0)));
    // 0.5M fresh at $1, 0.4M cached at $0.10, 0.1M written at $2, and 0.1M out at $10.
    let usage = Usage::new(1_000_000, 100_000, Some(400_000), Some(100_000));
    assert_eq!(price.cost_of(usage, None), 1_740_000_000_000);
    assert_eq!(price.cost_of(Usage::default(), None), 0);
    // More cached than was sent is all of it cached.
    let bad = Usage::new(1_000_000, 0, Some(9_000_000), Some(9_000_000));
    assert_eq!(price.cost_of(bad, None), 100_000_000_000);
}

#[test]
fn a_write_that_lasts_an_hour_costs_twice_the_input_unless_a_rate_is_stated() {
    let write = |price: &Pricing, ttl| {
        let usage = Usage::new(1_000_000, 0, None, Some(1_000_000));
        price.cost_of(usage, ttl) / 1_000_000
    };
    let hour = Some(CacheTtl::OneHour);
    let five = Some(CacheTtl::FiveMinutes);

    let listed = Pricing::new(rates(2.0, 8.0, Some(0.2), Some(2.5)));
    let both = (write(&listed, five), write(&listed, hour));
    assert_eq!(both, (2_500_000, 4_000_000));
    let without_cache_rates = price(2.0, 8.0);
    let both = (
        write(&without_cache_rates, five),
        write(&without_cache_rates, hour),
    );
    assert_eq!(both, (2_000_000, 4_000_000));

    let stated = PriceTable::new()
        .with_provider("local", listed)
        .with_provider_cache("local", CacheRates::per_mtok(None, Some(3.0)).unwrap());
    let stated = stated.get("local", "any").unwrap();
    let both = (write(&stated, five), write(&stated, hour));
    assert_eq!(both, (3_000_000, 3_000_000));
}

#[test]
fn an_hour_costs_twice_the_input_of_the_tier_the_request_is_in() {
    let tier = Tier::new(1_000, rates(6.0, 9.0, None, Some(7.5)));
    let price = Pricing::new(rates(3.0, 9.0, None, Some(3.75))).with_tiers([tier]);
    let usage = Usage::new(2_000, 0, None, Some(2_000));
    let cost = price.cost_of(usage, Some(CacheTtl::OneHour));
    assert_eq!(cost, 2_000 * 12_000_000);
}
