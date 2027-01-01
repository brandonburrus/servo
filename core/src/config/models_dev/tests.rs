use tokio::io::{AsyncReadExt, AsyncWriteExt};

use serde_json::json;
use servo_agent_plugin_sdk::Pricing;

use super::*;

const CATALOG: &str = r#"{
        "openai": {"id": "openai", "models": {
            "gpt-5": {"id": "gpt-5", "limit": {"context": 400000, "output": 128000},
                "cost": {"input": 1.25, "output": 10, "cache_read": 0.125, "cache_write": 1.5}},
            "no-limit": {"id": "no-limit", "cost": {"input": 1, "output": 2}},
            "zero": {"limit": {"context": 0}}
        }},
        "azure": {"models": {
            "gpt-5": {"limit": {"context": 400000},
                "cost": {"input": 1.25, "output": 10, "cache_read": 0.125, "cache_write": 1.5}},
            "gpt-4o": {"limit": {"context": 128000}, "cost": {"input": 2.5, "output": 10}}
        }},
        "github": {"models": {"gpt-4o": {"limit": {"context": 64000}, "cost": {"input": 3, "output": 12}}}},
        "broken": "not a provider"
    }"#;

fn windows() -> ModelCatalog {
    ModelCatalog::from_catalog(CATALOG, 1_000).expect("a catalog")
}

#[test]
fn a_model_is_found_under_the_provider_the_config_names() {
    assert_eq!(windows().context_window("openai", "gpt-5"), Some(400_000));
    assert_eq!(windows().context_window("github", "gpt-4o"), Some(64_000));
}

#[test]
fn a_model_under_another_provider_name_answers_only_when_every_listing_agrees() {
    let windows = windows();
    assert_eq!(
        windows.context_window("work-gateway", "gpt-5"),
        Some(400_000),
        "openai and azure list the same window"
    );
    assert_eq!(
        windows.context_window("work-gateway", "gpt-4o"),
        None,
        "azure and github disagree, so nothing is guessed"
    );
}

#[test]
fn a_model_without_a_positive_window_or_not_listed_is_unknown() {
    let windows = windows();
    assert_eq!(windows.context_window("openai", "no-limit"), None);
    assert_eq!(windows.context_window("openai", "zero"), None);
    assert_eq!(windows.context_window("openai", "not-a-model"), None);
    assert_eq!(
        ModelCatalog::default().context_window("openai", "gpt-5"),
        None
    );
}

#[test]
fn a_body_that_is_not_a_catalog_is_refused() {
    assert!(ModelCatalog::from_catalog("not json", 1).is_err());
    assert!(ModelCatalog::from_catalog("[1, 2]", 1).is_err());
}

#[test]
fn the_cache_round_trips_and_a_missing_or_corrupt_one_is_empty() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = ModelCatalog::cache_path(dir.path());

    assert_eq!(ModelCatalog::load(&path), ModelCatalog::default());

    windows().save(&path).expect("saved");
    assert_eq!(ModelCatalog::load(&path), windows());

    std::fs::write(&path, "{ not json").expect("corrupted");
    assert_eq!(
        ModelCatalog::load(&path),
        ModelCatalog::default(),
        "an unreadable cache is no cache"
    );
}

#[test]
fn the_cache_is_stale_when_empty_old_or_from_the_future() {
    let now = UNIX_EPOCH + Duration::from_secs(10_000_000);
    let fresh = ModelCatalog::from_catalog(CATALOG, 10_000_000 - 60).unwrap();
    assert!(!fresh.is_stale(now, MAX_AGE));

    let old = ModelCatalog::from_catalog(CATALOG, 10_000_000 - 90_000).unwrap();
    assert!(old.is_stale(now, MAX_AGE));

    let future = ModelCatalog::from_catalog(CATALOG, 10_000_000 + 60).unwrap();
    assert!(future.is_stale(now, MAX_AGE), "a clock that moved back");

    assert!(ModelCatalog::default().is_stale(now, MAX_AGE));

    let windows_only = r#"{"p": {"models": {"m": {"limit": {"context": 1}}}}}"#;
    let prices_only = r#"{"p": {"models": {"m": {"cost": {"input": 1, "output": 2}}}}}"#;
    for (text, lacks) in [(windows_only, "prices"), (prices_only, "windows")] {
        let half = ModelCatalog::from_catalog(text, 10_000_000 - 60).unwrap();
        assert!(half.is_stale(now, MAX_AGE), "fresh, but it has no {lacks}");
    }
}

/// A catalog of one provider, `p`, holding the one model `m` with this `cost`.
fn catalog_with_cost(cost: &str) -> String {
    format!(r#"{{"p": {{"models": {{"m": {{"limit": {{"context": 1000}}, "cost": {cost}}}}}}}}}"#)
}

fn price_of(catalog: &str) -> Option<Pricing> {
    ModelCatalog::from_catalog(catalog, 1)
        .expect("a catalog")
        .price_catalog()
        .get("p", "m")
}

#[test]
fn a_models_base_price_and_cache_rates_are_read_from_its_cost() {
    let prices = windows().price_catalog();

    let gpt5 = prices.get("openai", "gpt-5").expect("priced");
    let rates = gpt5.rates();
    assert_eq!(rates.input_per_mtok(), 1.25);
    assert_eq!(rates.output_per_mtok(), 10.0);
    assert_eq!(rates.cache_read_per_mtok(), Some(0.125));
    assert_eq!(rates.cache_write_per_mtok(), Some(1.5));
    assert!(gpt5.tiers().is_empty(), "no tiers were listed");

    let plain = prices
        .get("openai", "no-limit")
        .expect("priced without a window");
    assert_eq!(plain, Pricing::per_mtok(1.0, 2.0).unwrap());
    assert_eq!(
        plain.rates().cache_read_micros(),
        1_000_000,
        "the input rate"
    );
}

#[test]
fn a_free_model_is_priced_at_zero_not_left_unpriced() {
    let free = price_of(&catalog_with_cost(r#"{"input": 0, "output": 0}"#));
    assert_eq!(free, Some(Pricing::per_mtok(0.0, 0.0).unwrap()));
}

#[test]
fn context_tiers_are_read_ascending_and_fall_back_to_their_own_input_rate() {
    // Listed high to low, with the base's cache rates not repeated in a tier.
    let cost = r#"{"input": 1, "output": 4, "cache_read": 0.1, "cache_write": 1.25, "tiers": [
            {"input": 3, "output": 12, "cache_read": 0.3, "cache_write": 3.75,
             "tier": {"type": "context", "size": 200000}},
            {"input": 2, "output": 8, "tier": {"type": "context", "size": 32000}}
        ]}"#;
    let price = price_of(&catalog_with_cost(cost)).expect("priced");

    let thresholds: Vec<u64> = price
        .tiers()
        .iter()
        .map(|tier| tier.over_input_tokens)
        .collect();
    assert_eq!(thresholds, [32_000, 200_000]);
    assert_eq!(price.rates().cache_read_per_mtok(), Some(0.1));

    let middle = price.rates_for(32_001);
    assert_eq!(middle.input_per_mtok(), 2.0);
    assert_eq!(middle.output_per_mtok(), 8.0);
    assert_eq!(
        middle.cache_read_micros(),
        2_000_000,
        "a tier that lists no cache rate does not inherit the base's"
    );
    let top = price.rates_for(200_001);
    assert_eq!(top.cache_read_per_mtok(), Some(0.3));
    assert_eq!(top.cache_write_per_mtok(), Some(3.75));
    assert_eq!(price.rates_for(32_000), price.rates(), "equal is not over");
}

/// A tier left out would understate a spend cap, so a model with one the build
/// cannot read is unpriced rather than priced without it.
#[test]
fn a_tier_that_cannot_be_read_leaves_the_whole_model_unpriced() {
    let good = r#"{"input": 2, "output": 8, "tier": {"type": "context", "size": 32000}}"#;
    assert!(
        price_of(&catalog_with_cost(&format!(
            r#"{{"input": 1, "output": 4, "tiers": [{good}]}}"#
        )))
        .is_some(),
        "the control is priced"
    );
    for bad in [
        r#"{"input": 2, "tier": {"type": "context", "size": 32000}}"#,
        r#"{"input": 2, "output": -1, "tier": {"type": "context", "size": 32000}}"#,
        r#"{"input": 2, "output": 8, "tier": {"type": "context"}}"#,
        r#"{"input": 2, "output": 8, "tier": {"type": "context", "size": "big"}}"#,
        r#"{"input": 2, "output": 8, "tier": {"type": "context", "size": 0}}"#,
        r#"{"input": 2, "output": 8, "tier": {"type": "time", "size": 32000}}"#,
        r#"{"input": 2, "output": 8, "tier": {"size": 32000}}"#,
        r#"{"input": 2, "output": 8}"#,
        r#""not a tier""#,
    ] {
        let cost = format!(r#"{{"input": 1, "output": 4, "tiers": [{good}, {bad}]}}"#);
        assert_eq!(price_of(&catalog_with_cost(&cost)), None, "{bad}");
    }
    let not_a_list = r#"{"input": 1, "output": 4, "tiers": {"a": 1}}"#;
    assert_eq!(
        price_of(&catalog_with_cost(not_a_list)),
        None,
        "tiers is a list"
    );
}

#[test]
fn a_model_without_a_cost_or_without_both_rates_is_unpriced() {
    assert!(price_of(&catalog_with_cost(r#"{"input": 1, "output": 10}"#)).is_some());
    for cost in [
        r#"{"output": 10}"#,
        r#"{"input": 1}"#,
        r#"{}"#,
        r#""free""#,
        r#"[1, 2]"#,
        r#"null"#,
    ] {
        assert_eq!(price_of(&catalog_with_cost(cost)), None, "{cost}");
    }
    let no_cost = r#"{"p": {"models": {"m": {"limit": {"context": 1000}}}}}"#;
    assert_eq!(price_of(no_cost), None);
}

#[test]
fn a_rate_that_cannot_be_a_price_leaves_the_model_unpriced() {
    let control = r#"{"input": 1, "output": 10, "cache_read": 0.1, "cache_write": 0}"#;
    assert!(price_of(&catalog_with_cost(control)).is_some());
    for cost in [
        r#"{"input": -1, "output": 10}"#,
        r#"{"input": 1, "output": -0.5}"#,
        r#"{"input": 1, "output": 10, "cache_read": -0.1}"#,
        r#"{"input": 1, "output": 10, "cache_write": -2}"#,
        r#"{"input": "1.25", "output": 10}"#,
        r#"{"input": "NaN", "output": 10}"#,
        r#"{"input": 1, "output": 10, "cache_read": "cheap"}"#,
        r#"{"input": 1, "output": 10, "cache_read": null}"#,
        r#"{"input": 1.0e30, "output": 10}"#,
    ] {
        assert_eq!(price_of(&catalog_with_cost(cost)), None, "{cost}");
    }
}

#[test]
fn the_legacy_and_unusable_cost_keys_are_ignored() {
    let cost = r#"{"input": 1, "output": 4, "reasoning": 9, "input_audio": 7,
            "output_audio": 8, "context_over_200k": {"input": 5, "output": 6}}"#;
    assert_eq!(
        price_of(&catalog_with_cost(cost)),
        Some(Pricing::per_mtok(1.0, 4.0).unwrap())
    );
}

#[test]
fn a_price_is_found_under_the_provider_the_config_names_or_by_agreement() {
    let prices = windows().price_catalog();
    assert_eq!(
        prices.get("github", "gpt-4o"),
        Some(Pricing::per_mtok(3.0, 12.0).unwrap())
    );
    assert_eq!(
        prices.get("work-gateway", "gpt-5"),
        prices.get("openai", "gpt-5"),
        "openai and azure price it the same"
    );
    assert!(prices.get("work-gateway", "gpt-5").is_some());
    assert_eq!(
        prices.get("work-gateway", "gpt-4o"),
        None,
        "azure and github disagree, so nothing is guessed"
    );
    assert_eq!(prices.get("openai", "zero"), None, "listed but unpriced");
    assert_eq!(
        ModelCatalog::default()
            .price_catalog()
            .get("openai", "gpt-5"),
        None
    );
}

/// Providers `a` and `b` both list `m`: `b` with a flat price of 1 and 4, `a` as
/// the model entry `a_entry`.
fn catalog_where_a_lists(a_entry: &str) -> PriceCatalog {
    let text = format!(
        r#"{{"a": {{"models": {{"m": {a_entry}}}}},
                "b": {{"models": {{"m": {{"cost": {{"input": 1, "output": 4}}}}}}}}}}"#
    );
    ModelCatalog::from_catalog(&text, 1)
        .expect("a catalog")
        .price_catalog()
}

/// `a` lists `m` but cannot price it, so `m` is unpriced for `a` and, since a
/// price from `b` could undercount what `a` really charges, for any other name.
fn assert_unusable_listing_vetoes(a_entry: &str) {
    let prices = catalog_where_a_lists(a_entry);
    assert_eq!(prices.get("a", "m"), None, "{a_entry}: a's own listing");
    assert_eq!(
        prices.get("elsewhere", "m"),
        None,
        "{a_entry}: b's price does not stand in for a's"
    );
    assert_eq!(
        prices.get("b", "m"),
        Some(Pricing::per_mtok(1.0, 4.0).unwrap()),
        "{a_entry}: b is still priced"
    );
}

#[test]
fn a_listing_with_a_malformed_tier_is_unpriced_and_not_priced_at_another_providers_rates() {
    assert_unusable_listing_vetoes(
        r#"{"cost": {"input": 1, "output": 4, "tiers": [{"input": 2, "output": 8}]}}"#,
    );
}

#[test]
fn a_listing_with_no_cost_vetoes_agreement() {
    assert_unusable_listing_vetoes(r#"{"limit": {"context": 1000}}"#);
    assert_unusable_listing_vetoes(r#"{"cost": null}"#);
    assert_unusable_listing_vetoes(r#"5"#);
}

#[test]
fn a_listing_with_a_non_context_tier_vetoes_agreement() {
    assert_unusable_listing_vetoes(
        r#"{"cost": {"input": 1, "output": 4, "tiers": [
                {"input": 2, "output": 8, "tier": {"type": "time", "size": 32000}}]}}"#,
    );
}

#[test]
fn a_listing_with_a_rate_that_is_not_a_price_vetoes_agreement() {
    assert_unusable_listing_vetoes(r#"{"cost": {"input": -1, "output": 4}}"#);
    assert_unusable_listing_vetoes(r#"{"cost": {"input": 1, "output": "4"}}"#);
    assert_unusable_listing_vetoes(r#"{"cost": {"input": 1, "output": 4, "cache_read": null}}"#);
}

#[test]
fn a_listing_that_prices_fine_still_agrees_with_another_provider_that_does_too() {
    let both_priced = catalog_where_a_lists(r#"{"cost": {"input": 1, "output": 4}}"#);
    assert_eq!(
        both_priced.get("elsewhere", "m"),
        Some(Pricing::per_mtok(1.0, 4.0).unwrap()),
        "no unusable listing, so the agreement stands"
    );
}

#[test]
fn a_saved_tier_over_nothing_is_no_price() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = ModelCatalog::cache_path(dir.path());
    let priced = |over: u64| {
        let tier = serde_json::json!({"over": over, "input": 9, "output": 9});
        let model = serde_json::json!({"input": 1, "output": 2, "tiers": [tier]});
        let cache = serde_json::json!({"prices": {"p": {"m": model}}}).to_string();
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("made");
        std::fs::write(&path, cache).expect("written");
        ModelCatalog::load(&path)
            .price_catalog()
            .listings()
            .next()
            .expect("it is listed")
            .2
            .is_some()
    };
    assert!(priced(200_000));
    assert!(!priced(0));
}

#[test]
fn the_cache_round_trips_prices_with_their_cache_rates_and_tiers() {
    let tiered = r#"{"p": {"models": {"m": {"cost": {
            "input": 1.25, "output": 10, "cache_read": 0.125, "cache_write": 1.5,
            "tiers": [
                {"input": 2.5, "output": 15, "cache_read": 0.25,
                 "tier": {"type": "context", "size": 200000}},
                {"input": 5, "output": 20, "tier": {"type": "context", "size": 400000}}
            ]}}}}}"#;
    let dir = tempfile::tempdir().expect("temp dir");
    let path = ModelCatalog::cache_path(dir.path());
    let catalog = ModelCatalog::from_catalog(tiered, 1_000).expect("a catalog");
    let before = catalog.price_catalog().get("p", "m").expect("priced");
    assert_eq!(before.tiers().len(), 2);

    catalog.save(&path).expect("saved");
    let loaded = ModelCatalog::load(&path);

    assert_eq!(loaded, catalog);
    assert_eq!(loaded.price_catalog().get("p", "m"), Some(before));

    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(
        saved["prices"]["p"]["m"],
        json!({
            "input": 1.25, "output": 10.0, "cache_read": 0.125, "cache_write": 1.5,
            "tiers": [
                {"over": 200000, "input": 2.5, "output": 15.0, "cache_read": 0.25},
                {"over": 400000, "input": 5.0, "output": 20.0}
            ]
        }),
        "USD per million tokens, the unit the catalog and the config use"
    );
}

#[test]
fn a_cache_entry_that_cannot_be_read_leaves_that_model_unpriced_and_the_rest_alone() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = ModelCatalog::cache_path(dir.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let cache = json!({
        "fetched_at": 1_000, "attempted_at": 1_000,
        "windows": {"p": {"m": 1000}},
        "prices": {"p": {
            "good": {"input": 1.0, "output": 2.0},
            "negative": {"input": -1.0, "output": 2.0},
            "bad_tier": {"input": 1.0, "output": 2.0, "tiers": [{"input": 1.0, "output": 2.0}]},
            "text": "free"
        }, "q": "not a provider"}
    });
    std::fs::write(&path, cache.to_string()).unwrap();

    let loaded = ModelCatalog::load(&path);

    let prices = loaded.price_catalog();
    assert_eq!(
        prices.get("p", "good"),
        Some(Pricing::per_mtok(1.0, 2.0).unwrap())
    );
    for model in ["negative", "bad_tier", "text"] {
        assert_eq!(prices.get("p", model), None, "{model}");
    }
    assert_eq!(
        loaded.context_window("p", "m"),
        Some(1000),
        "windows are separate"
    );

    std::fs::write(
        &path,
        json!({"windows": {"p": {"m": 1000}}, "prices": [1]}).to_string(),
    )
    .unwrap();
    let corrupt = ModelCatalog::load(&path);
    assert!(corrupt.price_catalog().is_empty());
    assert_eq!(corrupt.context_window("p", "m"), Some(1000));
}

#[test]
fn the_cache_round_trips_unusable_listings_and_the_veto_they_cast() {
    let text = r#"{
            "a": {"models": {"m": {"cost": {"input": 1, "output": 4,
                "tiers": [{"input": 2, "output": 8}]}}}},
            "b": {"models": {"m": {"cost": {"input": 1, "output": 4}}}}
        }"#;
    let dir = tempfile::tempdir().expect("temp dir");
    let path = ModelCatalog::cache_path(dir.path());
    let catalog = ModelCatalog::from_catalog(text, 1_000).expect("a catalog");

    catalog.save(&path).expect("saved");
    let loaded = ModelCatalog::load(&path);

    assert_eq!(loaded, catalog, "the unusable listing is part of the cache");
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    assert_eq!(saved["prices"]["a"]["m"], Value::Null);
    assert_eq!(
        saved["prices"]["b"]["m"],
        json!({"input": 1.0, "output": 4.0})
    );
    let prices = loaded.price_catalog();
    assert_eq!(prices.get("a", "m"), None);
    assert_eq!(prices.get("elsewhere", "m"), None, "the veto survives");
    assert_eq!(
        prices.get("b", "m"),
        Some(Pricing::per_mtok(1.0, 4.0).unwrap())
    );
}

#[test]
fn a_cache_entry_that_cannot_be_read_is_an_unusable_listing_that_vetoes_agreement() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = ModelCatalog::cache_path(dir.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let flat = json!({"input": 1.0, "output": 2.0});
    let cache = json!({
        "fetched_at": 1_000, "attempted_at": 1_000,
        "prices": {
            "p": {
                "good": flat,
                "gone": null,
                "negative": {"input": -1.0, "output": 2.0},
                "bad_tier": {"input": 1.0, "output": 2.0, "tiers": [{"input": 1.0, "output": 2.0}]},
                "text": "free"
            },
            "q": {"gone": flat, "negative": flat, "bad_tier": flat, "text": flat}
        }
    });
    std::fs::write(&path, cache.to_string()).unwrap();

    let prices = ModelCatalog::load(&path).price_catalog();

    assert_eq!(
        prices.get("p", "good"),
        Some(Pricing::per_mtok(1.0, 2.0).unwrap())
    );
    for model in ["gone", "negative", "bad_tier", "text"] {
        assert_eq!(prices.get("p", model), None, "{model}: its own listing");
        assert_eq!(
            prices.get("elsewhere", model),
            None,
            "{model}: q's price does not stand in for p's"
        );
        assert!(prices.get("q", model).is_some(), "{model}: q is priced");
    }
}

#[test]
fn a_cache_that_lists_only_unusable_models_is_stale() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = ModelCatalog::cache_path(dir.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        json!({"fetched_at": 10_000_000 - 60, "attempted_at": 1,
                   "windows": {"p": {"m": 1000}}, "facts": {},
                   "prices": {"p": {"m": null}}})
        .to_string(),
    )
    .unwrap();
    let now = UNIX_EPOCH + Duration::from_secs(10_000_000);

    let cache = ModelCatalog::load(&path);

    assert_eq!(cache.context_window("p", "m"), Some(1000));
    assert!(cache.price_catalog().is_empty(), "nothing is priced");
    assert!(cache.is_stale(now, MAX_AGE), "so it asks for a refresh");
    assert_eq!(
        cache.price_catalog().get("p", "m"),
        None,
        "though the listing itself is kept"
    );
}

/// A cache written before prices were kept has windows and no `prices`: it
/// still answers for windows, and counts as stale so the next session refreshes
/// it once.
#[test]
fn an_old_cache_with_no_prices_serves_its_windows_and_is_stale() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = ModelCatalog::cache_path(dir.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        &path,
        json!({"fetched_at": 10_000_000 - 60, "attempted_at": 1,
                   "windows": {"openai": {"gpt-5": 400_000}}, "facts": {}})
        .to_string(),
    )
    .unwrap();
    let now = UNIX_EPOCH + Duration::from_secs(10_000_000);

    let old = ModelCatalog::load(&path);

    assert_eq!(old.context_window("openai", "gpt-5"), Some(400_000));
    assert!(old.price_catalog().is_empty());
    assert!(old.is_stale(now, MAX_AGE), "fresh, but it has no prices");
    assert!(old.refresh_due(now, MAX_AGE), "and nothing tried recently");
}

/// A catalog excerpt in the shape models.dev publishes, covering each way a model
/// can describe its reasoning field, tool calling, structured output, and inputs.
const FACTS_CATALOG: &str = r#"{
    "deepseek": {"models": {
        "r1": {"limit": {"context": 64000}, "tool_call": true, "structured_output": false,
               "interleaved": {"field": "reasoning_content"},
               "modalities": {"input": ["text"], "output": ["text"]},
               "cost": {"input": 1, "output": 2}},
        "voice": {"tool_call": false,
                  "modalities": {"input": ["text", "audio"], "output": ["text"]}},
        "blank": {"limit": {"context": 1000}}
    }},
    "openrouter": {"models": {
        "r1": {"limit": {"context": 64000}, "tool_call": true, "structured_output": false,
               "interleaved": {"field": "reasoning_content"},
               "modalities": {"input": ["text"], "output": ["text"]}},
        "claude": {"interleaved": {"field": "reasoning_details"}, "tool_call": true,
                   "structured_output": true},
        "plain-interleaved": {"interleaved": true},
        "odd-field": {"interleaved": {"field": "thinking"}},
        "no-input": {"modalities": {"output": ["text"]}},
        "empty-input": {"modalities": {"input": [], "output": ["text"]}},
        "split": {"tool_call": true, "interleaved": {"field": "reasoning_content"}}
    }},
    "azure": {"models": {
        "split": {"tool_call": false, "interleaved": {"field": "reasoning_content"}}
    }},
    "broken": "not a provider"
}"#;

fn facts_cache() -> ModelCatalog {
    ModelCatalog::from_catalog(FACTS_CATALOG, 1_000).expect("a catalog")
}

#[test]
fn a_models_facts_are_read_from_the_catalog_under_the_providers_own_name() {
    let cache = facts_cache();

    let r1 = cache.facts("deepseek", "r1");
    assert_eq!(r1.reasoning_field, Some(ReasoningEcho::ReasoningContent));
    assert_eq!(r1.tool_call, Some(true));
    assert_eq!(r1.structured_output, Some(false));
    assert_eq!(r1.audio_input, Some(false), "inputs listed without audio");

    let claude = cache.facts("openrouter", "claude");
    assert_eq!(
        claude.reasoning_field,
        Some(ReasoningEcho::ReasoningDetails)
    );
    assert_eq!(claude.structured_output, Some(true));
    assert_eq!(claude.audio_input, None, "no modalities, nothing is said");

    let voice = cache.facts("deepseek", "voice");
    assert_eq!(voice.audio_input, Some(true));
    assert_eq!(voice.tool_call, Some(false));
}

#[test]
fn a_reasoning_field_other_than_the_two_the_catalog_names_is_unknown() {
    let cache = facts_cache();
    for model in ["plain-interleaved", "odd-field"] {
        assert_eq!(
            cache.facts("openrouter", model).reasoning_field,
            None,
            "{model}"
        );
    }
    assert_eq!(
        cache.facts("openrouter", "no-input").audio_input,
        None,
        "modalities without an input list say nothing about audio"
    );
    assert_eq!(
        cache.facts("openrouter", "empty-input").audio_input,
        None,
        "an empty input list lists nothing, so it says nothing about audio"
    );
    assert_eq!(cache.facts("deepseek", "blank"), ModelFacts::default());
}

#[test]
fn a_provider_name_the_catalog_does_not_use_answers_when_every_listing_agrees() {
    let cache = facts_cache();
    let gateway = cache.facts("work-gateway", "r1");
    assert_eq!(
        gateway.reasoning_field,
        Some(ReasoningEcho::ReasoningContent),
        "deepseek and openrouter list the same field"
    );
    assert_eq!(gateway.structured_output, Some(false));
    assert_eq!(
        cache.facts("work-gateway", "claude").reasoning_field,
        Some(ReasoningEcho::ReasoningDetails),
        "a single listing is an agreement"
    );
}

#[test]
fn listings_that_disagree_on_a_field_leave_that_field_unknown_and_only_that_field() {
    let split = facts_cache().facts("work-gateway", "split");
    assert_eq!(split.tool_call, None, "openrouter and azure disagree");
    assert_eq!(
        split.reasoning_field,
        Some(ReasoningEcho::ReasoningContent),
        "they agree on the reasoning field"
    );
    assert_eq!(
        facts_cache().facts("work-gateway", "not-listed"),
        ModelFacts::default()
    );
    assert_eq!(
        ModelCatalog::default().facts("openai", "gpt-5"),
        ModelFacts::default()
    );
}

#[test]
fn the_providers_own_listing_wins_over_other_providers_that_disagree() {
    let cache = facts_cache();
    assert_eq!(cache.facts("azure", "split").tool_call, Some(false));
    assert_eq!(cache.facts("openrouter", "split").tool_call, Some(true));
}

#[test]
fn facts_survive_a_save_and_load() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = ModelCatalog::cache_path(dir.path());

    facts_cache().save(&path).expect("saved");

    let loaded = ModelCatalog::load(&path);
    assert_eq!(loaded, facts_cache());
    assert_eq!(
        loaded.facts("openrouter", "claude").reasoning_field,
        Some(ReasoningEcho::ReasoningDetails)
    );
    assert_eq!(
        loaded.context_window("deepseek", "r1"),
        Some(64_000),
        "windows too"
    );
}

/// A cache written before facts existed: windows, prices, and no `facts` key.
fn write_old_cache(path: &Path, fetched_at: u64) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let old = serde_json::json!({
        "fetched_at": fetched_at,
        "attempted_at": 0,
        "windows": {"openai": {"gpt-5": 400_000}},
        "prices": {"openai": {"gpt-5": {"input": 1.0, "output": 2.0}}}
    });
    std::fs::write(path, old.to_string()).unwrap();
}

#[test]
fn a_cache_from_before_facts_loads_with_its_windows_and_asks_for_one_refresh() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = ModelCatalog::cache_path(dir.path());
    let now = UNIX_EPOCH + Duration::from_secs(10_000_000);
    write_old_cache(&path, 10_000_000 - 60);

    let old = ModelCatalog::load(&path);

    assert_eq!(old.context_window("openai", "gpt-5"), Some(400_000));
    assert_eq!(old.facts("openai", "gpt-5"), ModelFacts::default());
    assert!(
        old.is_stale(now, MAX_AGE),
        "a minute old, but without facts"
    );
    assert!(old.refresh_due(now, MAX_AGE), "nobody tried yet today");
}

/// A cache from the build before the effort levels has facts, and still asks for
/// the ones it lacks, until a refresh.
#[test]
fn a_cache_with_fewer_facts_keeps_them_and_asks_for_a_refresh() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = ModelCatalog::cache_path(dir.path());
    let now = UNIX_EPOCH + Duration::from_secs(2_000);
    facts_cache().save(&path).expect("saved");
    let mut cache: Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("read")).expect("json");
    cache
        .as_object_mut()
        .expect("an object")
        .remove("facts_version")
        .expect("this build writes one");
    std::fs::write(&path, cache.to_string()).expect("written");

    let older = ModelCatalog::load(&path);

    assert_eq!(older.facts("deepseek", "r1").tool_call, Some(true));
    assert!(older.is_stale(now, MAX_AGE));
    older.save(&path).expect("saved");
    assert!(
        ModelCatalog::load(&path).is_stale(now, MAX_AGE),
        "saving it again does not make it complete"
    );
}

#[test]
fn recording_an_attempt_does_not_pass_an_old_cache_off_as_having_facts() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = ModelCatalog::cache_path(dir.path());
    let now = UNIX_EPOCH + Duration::from_secs(10_000_000);
    write_old_cache(&path, 10_000_000 - 60);

    let mut held = ModelCatalog::load(&path);
    held.attempted_at = 10_000_000;
    held.save(&path).expect("saved");
    assert!(
        ModelCatalog::load(&path).refresh_due(now, MAX_AGE),
        "an older build's attempt could not bring the facts it does not read"
    );
    held.attempted_version = FACTS_VERSION;
    held.save(&path).expect("saved");

    let reloaded = ModelCatalog::load(&path);
    assert!(reloaded.is_stale(now, MAX_AGE), "still no facts");
    assert!(
        !reloaded.refresh_due(now + Duration::from_secs(60), MAX_AGE),
        "but it was tried, so not again for a day"
    );
}

#[tokio::test]
async fn one_refresh_repopulates_an_old_cache_with_facts() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = ModelCatalog::cache_path(dir.path());
    write_old_cache(&path, 1_000);
    let url = serve("200 OK", FACTS_CATALOG.to_owned()).await;
    let now = UNIX_EPOCH + Duration::from_secs(5_000);

    refresh(&url, &path, now).await.expect("fetched");

    let cached = ModelCatalog::load(&path);
    assert_eq!(cached.facts("deepseek", "voice").audio_input, Some(true));
    assert!(!cached.is_stale(now, MAX_AGE));
}

/// Serve one HTTP response on a local port, and say what the request line was.
async fn serve(status: &'static str, body: String) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port");
    let url = format!("http://{}/api.json", listener.local_addr().unwrap());
    tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut request = [0_u8; 1024];
            let _ = stream.read(&mut request).await;
            let response = format!(
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\ncontent-type: application/json\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes()).await;
        }
    });
    url
}

#[tokio::test]
async fn a_refresh_replaces_the_cache_with_the_catalogs_windows_and_prices() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = ModelCatalog::cache_path(dir.path());
    let url = serve("200 OK", CATALOG.to_owned()).await;
    let now = UNIX_EPOCH + Duration::from_secs(5_000);

    refresh(&url, &path, now).await.expect("fetched");

    let cached = ModelCatalog::load(&path);
    assert_eq!(cached.context_window("openai", "gpt-5"), Some(400_000));
    assert_eq!(
        cached
            .price_catalog()
            .get("openai", "gpt-5")
            .map(|price| price.input_per_mtok()),
        Some(1.25)
    );
    assert!(!cached.is_stale(now, MAX_AGE));
}

/// A catalog is worth keeping for either half: prices with no windows is a
/// catalog, and only one that lists neither is refused.
#[tokio::test]
async fn a_catalog_of_prices_alone_is_accepted_and_one_of_neither_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = ModelCatalog::cache_path(dir.path());
    let now = UNIX_EPOCH + Duration::from_secs(5_000);

    let neither = r#"{"p": {"models": {"m": {"id": "m"}}}}"#;
    let refused = refresh(&serve("200 OK", neither.to_owned()).await, &path, now)
        .await
        .unwrap_err();
    assert!(
        refused.contains("no context windows or prices"),
        "{refused}"
    );
    assert!(ModelCatalog::load(&path).price_catalog().is_empty());

    let prices = r#"{"p": {"models": {"m": {"cost": {"input": 1, "output": 2}}}}}"#;
    refresh(&serve("200 OK", prices.to_owned()).await, &path, now)
        .await
        .expect("prices alone are a catalog");

    let kept = ModelCatalog::load(&path);
    assert_eq!(kept.context_window("p", "m"), None);
    assert!(kept.price_catalog().get("p", "m").is_some());
}

#[tokio::test]
async fn a_failed_refresh_leaves_the_last_good_catalog_alone() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = ModelCatalog::cache_path(dir.path());
    windows().save(&path).expect("an earlier cache");
    let earlier = std::fs::read(&path).expect("the cache");
    let now = UNIX_EPOCH + Duration::from_secs(5_000);

    let refused = refresh(
        &serve("503 Service Unavailable", String::new()).await,
        &path,
        now,
    )
    .await
    .unwrap_err();
    assert!(refused.contains("503"), "{refused}");

    let garbage = refresh(&serve("200 OK", "<html>".to_owned()).await, &path, now)
        .await
        .unwrap_err();
    assert!(garbage.contains("not JSON"), "{garbage}");

    let empty = refresh(&serve("200 OK", "{}".to_owned()).await, &path, now)
        .await
        .unwrap_err();
    assert!(empty.contains("no context windows"), "{empty}");

    let offline = refresh(&closed_port().await, &path, now).await.unwrap_err();
    assert!(offline.contains("could not reach"), "{offline}");

    assert_eq!(
        std::fs::read(&path).expect("the cache"),
        earlier,
        "a try never writes the cache"
    );
    let kept = ModelCatalog::load(&path);
    assert!(!kept.refresh_due(now + Duration::from_secs(60), MAX_AGE));
    assert_eq!(
        kept.windows,
        windows().windows,
        "the windows are as they were"
    );
    assert_eq!(kept.fetched_at, 1_000, "and so is when they were fetched");
}

/// A port nothing listens on: offline.
async fn closed_port() -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    format!("http://{}/api.json", listener.local_addr().unwrap())
}

/// An unreachable catalog is tried once a day, not by every session: the failed
/// attempt is recorded, with or without an earlier catalog, and only a day later
/// is a session due to try again.
#[tokio::test]
async fn a_failed_attempt_is_recorded_so_the_catalog_is_not_retried_by_every_session() {
    let day = MAX_AGE;
    let start = UNIX_EPOCH + Duration::from_secs(10_000_000);
    for earlier in [true, false] {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = ModelCatalog::cache_path(dir.path());
        if earlier {
            ModelCatalog::from_catalog(CATALOG, 1_000)
                .unwrap()
                .save(&path)
                .expect("an old cache");
        }
        assert!(
            ModelCatalog::load(&path).refresh_due(start, day),
            "due before"
        );

        refresh(&closed_port().await, &path, start)
            .await
            .unwrap_err();

        let after = ModelCatalog::load(&path);
        assert!(
            !after.refresh_due(start + Duration::from_secs(60), day),
            "a minute later nobody asks again (earlier cache: {earlier})"
        );
        assert!(
            after.refresh_due(start + day + Duration::from_secs(60), day),
            "a day later it is tried again"
        );
        assert_eq!(after.context_window("openai", "gpt-5").is_some(), earlier);
    }
}

/// The body is cut off while it is read: a catalog with no length that never
/// stops is refused at the limit, not buffered until the timeout.
#[tokio::test]
async fn an_endless_unsized_body_is_refused_at_the_limit_while_it_streams() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port");
    let url = format!("http://{}/api.json", listener.local_addr().unwrap());
    tokio::spawn(async move {
        if let Ok((mut stream, _)) = listener.accept().await {
            let mut request = [0_u8; 1024];
            let _ = stream.read(&mut request).await;
            let head = "HTTP/1.1 200 OK\r\ntransfer-encoding: chunked\r\ncontent-type: application/json\r\n\r\n";
            if stream.write_all(head.as_bytes()).await.is_err() {
                return;
            }
            let chunk = format!("400\r\n{}\r\n", "x".repeat(0x400));
            while stream.write_all(chunk.as_bytes()).await.is_ok() {}
        }
    });
    let dir = tempfile::tempdir().expect("temp dir");
    let path = ModelCatalog::cache_path(dir.path());

    let outcome = tokio::time::timeout(
        Duration::from_secs(3),
        refresh_bounded(&url, &path, UNIX_EPOCH, 8 * 1024),
    )
    .await
    .expect("the limit stops the read long before the fetch timeout");

    let error = outcome.unwrap_err();
    assert!(error.contains("larger than the limit"), "{error}");
    assert!(ModelCatalog::load(&path).windows.is_empty());
}

/// Sessions share the cache file, so each save writes a file of its own and
/// renames it into place: a leftover temp file of another save does not stand in
/// the way, and none is left behind.
#[test]
fn saves_do_not_share_a_temp_file_and_leave_none_behind() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = ModelCatalog::cache_path(dir.path());
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::create_dir(path.with_extension("json.tmp")).expect("a squatter on the old name");

    windows().save(&path).expect("saved");
    assert_eq!(ModelCatalog::load(&path), windows());

    let strays: Vec<_> = std::fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name != "models-dev.json" && name != "models-dev.json.tmp")
        .collect();
    assert!(strays.is_empty(), "{strays:?}");
}

#[test]
fn many_sessions_saving_at_once_all_succeed_and_leave_a_whole_cache() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = std::sync::Arc::new(ModelCatalog::cache_path(dir.path()));
    let threads: Vec<_> = (0..8)
        .map(|_| {
            let path = std::sync::Arc::clone(&path);
            std::thread::spawn(move || {
                for _ in 0..25 {
                    windows().save(&path).expect("a concurrent save");
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().expect("no panic");
    }
    assert_eq!(ModelCatalog::load(&path), windows());
}

/// Every config and provider table holds the catalogue, so a clone shares it
/// rather than copying the table of models.
#[test]
fn a_cloned_catalog_shares_its_windows() {
    let catalog = ModelCatalog::from_catalog(CATALOG, 1).expect("a catalog");
    let clone = catalog.clone();
    assert!(std::ptr::eq(
        catalog.windows.get("openai").expect("openai"),
        clone.windows.get("openai").expect("openai"),
    ));
}

/// Every JSON kind a hostile or drifting upstream could put where an object, a
/// list, a number, or a string is expected.
const ANY_KIND: [&str; 9] = [
    "true",
    "-3",
    "3",
    "1.5",
    "\"text\"",
    "null",
    "[1, {\"a\": 2}]",
    "{\"x\": 1}",
    "18446744073709551615",
];

/// A catalog whose `good` provider is sound and whose `odd` provider holds
/// `odd_value` at the position `template` marks with `@`.
fn catalog_with_odd(template: &str, odd_value: &str) -> ModelCatalog {
    let text = format!(
        r#"{{"good": {{"models": {{"m": {{"limit": {{"context": 1000}},
            "cost": {{"input": 1, "output": 2}}}}}}}},
            "odd": {}}}"#,
        template.replace('@', odd_value)
    );
    ModelCatalog::from_catalog(&text, 1).unwrap_or_else(|error| panic!("{error}: {text}"))
}

fn assert_good_listing_survives(catalog: &ModelCatalog, context: &str) {
    assert_eq!(catalog.context_window("good", "m"), Some(1000), "{context}");
    assert!(
        catalog.price_catalog().get("good", "m").is_some(),
        "{context}"
    );
}

#[test]
fn a_value_of_the_wrong_kind_anywhere_costs_only_the_listing_that_holds_it() {
    let positions = [
        "@",
        r#"{"models": @}"#,
        r#"{"models": {"m": @}}"#,
        r#"{"models": {"m": {"limit": @}}}"#,
        r#"{"models": {"m": {"limit": {"context": @}}}}"#,
        r#"{"models": {"m": {"cost": @}}}"#,
        r#"{"models": {"m": {"cost": {"input": @, "output": 2}}}}"#,
        r#"{"models": {"m": {"cost": {"input": 1, "output": @}}}}"#,
        r#"{"models": {"m": {"cost": {"input": 1, "output": 2, "cache_read": @}}}}"#,
        r#"{"models": {"m": {"cost": {"input": 1, "output": 2, "tiers": @}}}}"#,
        r#"{"models": {"m": {"cost": {"input": 1, "output": 2, "tiers": [@]}}}}"#,
        r#"{"models": {"m": {"cost": {"input": 1, "output": 2,
            "tiers": [{"input": 1, "output": 2, "tier": @}]}}}}"#,
        r#"{"models": {"m": {"cost": {"input": 1, "output": 2,
            "tiers": [{"input": 1, "output": 2, "tier": {"type": @, "size": 5}}]}}}}"#,
        r#"{"models": {"m": {"cost": {"input": 1, "output": 2,
            "tiers": [{"input": 1, "output": 2, "tier": {"type": "context", "size": @}}]}}}}"#,
        r#"{"models": {"m": {"cost": {"input": 1, "output": 2,
            "tiers": [{"input": @, "output": 2, "tier": {"type": "context", "size": 5}}]}}}}"#,
        r#"{"models": {"m": {"interleaved": @, "modalities": {"input": @},
            "tool_call": @, "structured_output": @}}}"#,
    ];
    for position in positions {
        for value in ANY_KIND {
            let context = format!("{value} at {position}");
            let catalog = catalog_with_odd(position, value);
            assert_good_listing_survives(&catalog, &context);
        }
    }
}

#[test]
fn a_rate_or_window_of_the_wrong_kind_is_never_read_as_a_number() {
    for value in ["true", "\"5\"", "null", "[1]", "{\"x\": 1}"] {
        let catalog = catalog_with_odd(
            r#"{"models": {"n": {"limit": {"context": @},
                "cost": {"input": @, "output": 2}}}}"#,
            value,
        );
        assert_eq!(catalog.context_window("odd", "n"), None, "{value}");
        assert!(catalog.price_catalog().get("odd", "n").is_none(), "{value}");
    }
    // A negative or fractional window is not a token count either.
    for value in ["-3", "1.5"] {
        let catalog = catalog_with_odd(r#"{"models": {"n": {"limit": {"context": @}}}}"#, value);
        assert_eq!(catalog.context_window("odd", "n"), None, "{value}");
    }
}

#[test]
fn a_cache_value_of_the_wrong_kind_anywhere_leaves_the_sound_entries_readable() {
    let positions = [
        r#"{"fetched_at": @, "attempted_at": @, "windows": {"good": {"m": 1000}},
            "prices": {"good": {"m": {"input": 1, "output": 2}}}}"#,
        r#"{"windows": {"good": {"m": 1000}}, "prices": {"good": {"m": {"input": 1, "output": 2}},
            "odd": @}}"#,
        r#"{"windows": {"good": {"m": 1000}}, "prices": {"good": {"m": {"input": 1, "output": 2}},
            "odd": {"m": @}}}"#,
        r#"{"windows": {"good": {"m": 1000}}, "prices": {"good": {"m": {"input": 1, "output": 2}},
            "odd": {"m": {"input": 1, "output": 2, "cache_write": @}}}}"#,
        r#"{"windows": {"good": {"m": 1000}}, "prices": {"good": {"m": {"input": 1, "output": 2}},
            "odd": {"m": {"input": 1, "output": 2, "tiers": @}}}}"#,
        r#"{"windows": {"good": {"m": 1000}}, "prices": {"good": {"m": {"input": 1, "output": 2}},
            "odd": {"m": {"input": 1, "output": 2, "tiers": [@]}}}}"#,
        r#"{"windows": {"good": {"m": 1000}}, "prices": {"good": {"m": {"input": 1, "output": 2}},
            "odd": {"m": {"input": 1, "output": 2,
                "tiers": [{"over": @, "input": @, "output": 2, "cache_read": @}]}}}}"#,
    ];
    let dir = tempfile::tempdir().expect("temp dir");
    let path = ModelCatalog::cache_path(dir.path());
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("cache dir");
    for position in positions {
        for value in ANY_KIND {
            let context = format!("{value} at {position}");
            std::fs::write(&path, position.replace('@', value)).expect("write");
            let catalog = ModelCatalog::load(&path);
            assert_good_listing_survives(&catalog, &context);
        }
    }
}

#[test]
fn prices_of_the_wrong_kind_in_the_cache_load_as_no_prices_and_keep_the_windows() {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("cache.json");
    for value in ["true", "-3", "3", "1.5", "\"text\"", "null", "[1]"] {
        std::fs::write(
            &path,
            format!(r#"{{"windows": {{"good": {{"m": 1000}}}}, "prices": {value}}}"#),
        )
        .expect("write");
        let catalog = ModelCatalog::load(&path);
        assert_eq!(catalog.context_window("good", "m"), Some(1000), "{value}");
        assert!(
            catalog.price_catalog().get("good", "m").is_none(),
            "{value}"
        );
    }
}

#[test]
fn a_save_that_cannot_replace_the_target_reports_it_and_leaves_no_temp_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    let target = dir.path().join("models-dev.json");
    std::fs::create_dir_all(target.join("occupied")).expect("a directory in the way");

    let result = windows().save(&target);

    assert!(result.is_err());
    let left: Vec<String> = std::fs::read_dir(dir.path())
        .expect("read dir")
        .map(|entry| {
            entry
                .expect("entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    assert_eq!(left, ["models-dev.json"]);
}

#[test]
fn an_output_limit_is_a_fact_that_survives_the_cache_and_needs_agreement() {
    let text = r#"{
        "anthropic": {"models": {"claude": {"limit": {"context": 1000000, "output": 128000}},
                                 "bare": {"limit": {"context": 1000000}}}},
        "gateway": {"models": {"claude": {"limit": {"output": 64000}},
                               "solo": {"limit": {"output": 32000}}}}
    }"#;
    let catalog = ModelCatalog::from_catalog(text, 1).unwrap();
    let limit = |provider: &str, model: &str| catalog.facts(provider, model).max_output_tokens;
    assert_eq!(limit("anthropic", "claude"), Some(128_000));
    assert_eq!(limit("anthropic", "bare"), None);
    // Another name for the provider gets only what every listing agrees on.
    assert_eq!(limit("mine", "claude"), None);
    assert_eq!(limit("mine", "solo"), Some(32_000));

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("cache.json");
    catalog.save(&path).unwrap();
    assert_eq!(ModelCatalog::load(&path), catalog);
}

/// What it takes to set a provider up survives the cache, and one without a package that
/// says what it speaks is not offered.
#[test]
fn a_provider_is_known_by_its_title_its_address_and_its_api() {
    let body = r#"{
        "plain": {"name": "Plain AI", "npm": "@ai-sdk/openai-compatible", "env": ["PLAIN_KEY"],
            "api": "https://plain.test/v1", "models": {"m": {"limit": {"context": 5}}}},
        "claude-like": {"npm": "@ai-sdk/anthropic", "env": ["A", 5, ""], "models": {}},
        "odd": {"name": 5, "models": {}},
        "sly": {"name": "Sly\u001b[2J", "npm": "x", "api": "https://a\u0007.test"}
    }"#;
    let catalog = ModelCatalog::from_catalog(body, 1).expect("a catalog");
    let dir = tempfile::tempdir().expect("temp dir");
    let path = ModelCatalog::cache_path(dir.path());
    catalog.save(&path).expect("it is kept");
    let home = dir.path().display().to_string();
    let env = BTreeMap::from([("SERVO_HOME".to_owned(), home)]);
    for catalog in [catalog, ModelCatalog::kept(&env)] {
        let known: Vec<_> = catalog.providers().collect();
        let ids: Vec<&str> = known.iter().map(|(id, _)| *id).collect();
        assert_eq!(ids, ["claude-like", "plain", "sly"]);
        let plain = known[1].1;
        assert_eq!(plain.title, "Plain AI");
        assert_eq!(plain.base_url.as_deref(), Some("https://plain.test/v1"));
        assert_eq!(
            (plain.api.as_str(), &plain.env[..]),
            ("chat_completions", &["PLAIN_KEY".to_owned()][..])
        );
        assert_eq!(known[0].1.api, "messages");
        assert_eq!(known[0].1.env, ["A"]);
        assert_eq!(
            (known[2].1.title.as_str(), &known[2].1.base_url),
            ("sly", &None)
        );
    }
    assert_eq!(
        ModelCatalog::kept(&BTreeMap::new()),
        ModelCatalog::default()
    );
}
