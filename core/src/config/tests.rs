use servo_agent_plugin_sdk::{
    EditingMode, KeyNames, Logo, Notifications, PromptLights, Rows, SubmitWhileRunning,
    ThinkingVerbosity,
};

use super::*;
use crate::trust::{TRUST_FILE, TrustStore};
use serde_json::json;
use servo_agent_plugin_sdk::{CommandHook, StricterRule};
use std::fs;

/// A config directory with the given files, plus `.git` so it reads as a
/// repository root when asked for one.
fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    for (path, contents) in files {
        let path = dir.path().join(path);
        fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
        fs::write(&path, contents).expect("write");
    }
    dir
}

/// The common case: a user file defining one endpoint, with its key exported.
fn ready() -> (tempfile::TempDir, Sources) {
    let dir = tree(&[(
        "home/config.json",
        &json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {
                "openai": {
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "OPENAI_API_KEY"
                }
            }
        })
        .to_string(),
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("OPENAI_API_KEY", "sk-test");
    (dir, sources)
}

fn config_from(value: serde_json::Value) -> Result<Config, ConfigError> {
    let dir = tree(&[("home/config.json", &value.to_string())]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "sk-test");
    load(&sources, None)
}

/// [`config_from`], with every variable a provider's key names set.
fn config_with_keys(value: serde_json::Value, names: &[&str]) -> Result<Config, ConfigError> {
    let dir = tree(&[("home/config.json", &value.to_string())]);
    let mut sources =
        Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    for name in names {
        sources = sources.with_env(name, "sk-test");
    }
    load(&sources, None)
}

#[test]
fn reasoning_profile_inherits_provider_levels_and_model_default() {
    let config = config_from(json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K",
                "capabilities": {"reasoning": {"efforts": ["low", "high", "low"]}},
                "models": {
                    "gpt-5": {"default_reasoning_effort": "high"}
                }
            }
        }
    }))
    .expect("loads");
    let profile = config.reasoning_profile(&config.model);
    assert_eq!(
        profile
            .supported
            .iter()
            .map(ReasoningEffort::as_str)
            .collect::<Vec<_>>(),
        ["low", "high"]
    );
    assert_eq!(
        profile.default.as_ref().map(ReasoningEffort::as_str),
        Some("high")
    );
}

/// A child asks the role its spec names: the summarizer when the config sets one,
/// and the default model when it does not, which is what "falls back" means.
#[test]
fn a_role_resolves_to_the_model_the_config_gives_it_or_the_default() {
    let set = config_from(json!({
        "model": {"default": "openai/gpt-5", "summarizer": "openai/gpt-5-mini"},
        "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}
    }))
    .expect("loads");
    assert_eq!(
        set.role_selector(servo_agent_plugin_sdk::ModelRole::Summarizer),
        "openai/gpt-5-mini"
    );
    assert_eq!(
        set.role_selector(servo_agent_plugin_sdk::ModelRole::Default),
        "openai/gpt-5"
    );

    let unset = config_from(json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}
    }))
    .expect("loads");
    assert_eq!(
        unset.role_selector(servo_agent_plugin_sdk::ModelRole::Summarizer),
        "openai/gpt-5",
        "an unset summarizer is the default model"
    );
}

/// The summarizer on the provider the default model uses is served from the
/// endpoint the overrides gave that provider; on another provider it keeps its
/// own, because `SERVO_BASE_URL` describes the default role and a request for
/// another provider's model sent there would carry the wrong key.
#[test]
fn a_role_on_another_provider_does_not_take_the_default_overrides() {
    let providers = json!({
        "openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"},
        "local": {"base_url": "http://localhost:1234/v1", "api_key_env": "L"}
    });
    let env = BTreeMap::from([
        ("K".to_owned(), "sk-test".to_owned()),
        ("L".to_owned(), "sk-local".to_owned()),
        (
            "SERVO_BASE_URL".to_owned(),
            "https://override.test/v1".to_owned(),
        ),
    ]);

    let same = config_with_keys(
        json!({
            "model": {"default": "openai/gpt-5", "summarizer": "openai/gpt-5-mini"},
            "providers": providers
        }),
        &["K", "L"],
    )
    .expect("loads");
    let (model, endpoint) = same
        .resolve_role(servo_agent_plugin_sdk::ModelRole::Summarizer, &env)
        .expect("resolves");
    assert_eq!(
        (model.provider.as_str(), model.id.as_str()),
        ("openai", "gpt-5-mini")
    );
    assert_eq!(
        endpoint.base_url, "https://override.test/v1",
        "the same provider"
    );

    let other = config_with_keys(
        json!({
            "model": {"default": "openai/gpt-5", "summarizer": "local/small"},
            "providers": providers
        }),
        &["K", "L"],
    )
    .expect("loads");
    let (model, endpoint) = other
        .resolve_role(servo_agent_plugin_sdk::ModelRole::Summarizer, &env)
        .expect("resolves");
    assert_eq!(model.provider, "local");
    assert_eq!(
        endpoint.base_url, "http://localhost:1234/v1",
        "its own endpoint"
    );
    let (_, default) = other
        .resolve_role(servo_agent_plugin_sdk::ModelRole::Default, &env)
        .expect("resolves");
    assert_eq!(default.base_url, "https://override.test/v1");

    let unset = config_with_keys(
        json!({
            "model": {"default": "openai/gpt-5"},
            "providers": providers
        }),
        &["K", "L"],
    )
    .expect("loads");
    let (model, _) = unset
        .resolve_role(servo_agent_plugin_sdk::ModelRole::Summarizer, &env)
        .expect("resolves");
    assert_eq!(
        model.id, "gpt-5",
        "an unset summarizer is the default model"
    );
}

const CATALOG: &str = r#"{"openai": {"models": {"gpt-5": {"limit": {"context": 400000}}}}}"#;

/// The cache fills a window the config leaves unset, and the config wins when
/// it states one, whatever the cache says.
#[test]
fn the_catalog_fills_an_unset_window_and_the_config_wins_over_it() {
    let mut unset = config_from(json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}
    }))
    .expect("loads");
    assert_eq!(unset.reasoning_profile(&unset.model).context_window, None);

    unset.catalog = ModelCatalog::from_catalog(CATALOG, 1).unwrap();
    assert_eq!(
        unset.reasoning_profile(&unset.model).context_window,
        Some(400_000)
    );

    let mut stated = window_config(json!(123_000)).expect("loads");
    stated.catalog = ModelCatalog::from_catalog(CATALOG, 1).unwrap();
    assert_eq!(
        stated.reasoning_profile(&stated.model).context_window,
        Some(123_000)
    );
}

/// The cache is read from the servo home when a config loads, and a home with
/// none, or a cache that is not one, leaves every window to the config.
#[test]
fn a_config_reads_the_cache_under_the_servo_home() {
    let dir = tree(&[
            (
                "home/config.json",
                &json!({
                    "model": {"default": "openai/gpt-5"},
                    "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}
                })
                .to_string(),
            ),
            ("servo/cache/models-dev.json", ""),
        ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "sk-test")
        .with_env(
            "SERVO_HOME",
            dir.path().join("servo").to_str().expect("utf-8"),
        );
    let corrupt = load(&sources, None).expect("loads");
    assert_eq!(
        corrupt.reasoning_profile(&corrupt.model).context_window,
        None
    );

    ModelCatalog::from_catalog(CATALOG, 1)
        .unwrap()
        .save(&ModelCatalog::cache_path(&dir.path().join("servo")))
        .unwrap();
    let cached = load(&sources, None).expect("loads");
    assert_eq!(
        cached.reasoning_profile(&cached.model).context_window,
        Some(400_000)
    );
}

fn window_config(window: serde_json::Value) -> Result<Config, ConfigError> {
    config_from(json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K",
                "models": {"gpt-5": {"context_window": window}}
            }
        }
    }))
}

#[test]
fn the_configured_window_is_the_one_the_config_states_and_not_the_catalogs() {
    let mut stated = window_config(json!(123_000)).expect("loads");
    stated.catalog = ModelCatalog::from_catalog(CATALOG, 1).unwrap();
    assert_eq!(
        stated.configured_context_window(&stated.model),
        Some(123_000)
    );

    let mut unset = config_from(json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}
    }))
    .expect("loads");
    unset.catalog = ModelCatalog::from_catalog(CATALOG, 1).unwrap();
    assert_eq!(
        unset.reasoning_profile(&unset.model).context_window,
        Some(400_000),
        "the catalog fills the profile"
    );
    assert_eq!(unset.configured_context_window(&unset.model), None);
}

#[test]
fn a_models_context_window_reaches_its_profile() {
    let config = window_config(json!(200_000)).expect("loads");
    let profile = config.reasoning_profile(&config.model);
    assert_eq!(profile.context_window, Some(200_000));
}

#[test]
fn a_model_with_no_context_window_has_none_rather_than_a_guess() {
    let config = config_from(json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}
    }))
    .expect("loads");
    assert_eq!(config.reasoning_profile(&config.model).context_window, None);
}

#[test]
fn a_context_window_must_be_a_positive_whole_number() {
    for bad in [json!(0), json!(-5), json!(1.5), json!("200k"), json!(true)] {
        let error = window_config(bad.clone()).expect_err("an unusable window is refused");
        let said = format!("{} {}", error.problem(), error.hint());
        assert!(
            said.contains("providers.openai.models.gpt-5.context_window")
                && said.contains("whole number"),
            "{bad}: {said}"
        );
    }
}

#[test]
fn a_project_cannot_set_a_context_window() {
    let dir = tree(&[
            (
                "home/config.json",
                &json!({
                    "model": {"default": "openai/gpt-5"},
                    "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}
                })
                .to_string(),
            ),
            (
                ".servo.json",
                &json!({"providers": {"openai": {"models": {"gpt-5": {"context_window": 1}}}}})
                    .to_string(),
            ),
        ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "sk-test");
    let error = load(&sources, None).expect_err("project model profiles are forbidden");
    assert_eq!(
        error.problem(),
        "sets providers.openai.models.gpt-5.context_window, which only user config may set"
    );
}

/// A config whose one provider carries `extra` besides what it needs to load.
fn priced_config(extra: serde_json::Value) -> Result<Config, ConfigError> {
    let mut openai = json!({"base_url": "https://api.openai.com/v1", "api_key_env": "K"});
    openai
        .as_object_mut()
        .expect("an object")
        .extend(extra.as_object().expect("an object").clone());
    config_from(json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {"openai": openai}
    }))
}

fn price(input: f64, output: f64) -> Pricing {
    Pricing::per_mtok(input, output).expect("a valid price")
}

#[test]
fn a_providers_and_a_models_prices_reach_the_config_and_its_price_table() {
    let config = priced_config(json!({
        "pricing": {"input_per_mtok": 1.25, "output_per_mtok": 10.0},
        "models": {"gpt-5-mini": {"pricing": {"input_per_mtok": 0.25, "output_per_mtok": 2}}}
    }))
    .expect("loads");

    let openai = &config.providers["openai"];
    assert_eq!(openai.pricing, Some(price(1.25, 10.0)));
    assert_eq!(openai.models["gpt-5-mini"].pricing, Some(price(0.25, 2.0)));

    let table = config.price_table();
    assert_eq!(
        table.get("openai", "gpt-5-mini"),
        Some(price(0.25, 2.0)),
        "the model's price wins"
    );
    assert_eq!(
        table.get("openai", "gpt-5"),
        Some(price(1.25, 10.0)),
        "a model with none of its own takes its provider's"
    );
}

#[test]
fn a_local_server_is_free_unless_a_price_is_stated() {
    let free = Some(price(0.0, 0.0));
    let table = |entry: serde_json::Value| {
        let config = cataloged(
            config_from(json!({
                "model": {"default": "openai/gpt-5"},
                "providers": {"openai": entry}
            }))
            .expect("loads"),
        );
        let settled = config.configured_pricing(&config.model);
        (config.price_table(), settled)
    };
    for entry in [
        json!({"preset": "ollama"}),
        json!({"preset": "lmstudio"}),
        json!({"preset": "llamacpp"}),
        json!({"base_url": "http://localhost:11434/v1"}),
        json!({"preset": "ollama", "base_url": "http://192.168.1.20:11434/v1"}),
        json!({"preset": "lmstudio", "api_key_env": "K"}),
    ] {
        let (table, settled) = table(entry.clone());
        assert_eq!(
            table.get("openai", "gpt-5"),
            free,
            "over a catalog: {entry}"
        );
        assert_eq!(table.get("openai", "unlisted"), free, "{entry}");
        assert!(settled, "it needs no catalog for a price: {entry}");
    }

    let (stated, _) = table(json!({
        "preset": "ollama",
        "pricing": {"input_per_mtok": 1, "output_per_mtok": 2},
        "models": {"gpt-5": {"pricing": {"input_per_mtok": 3, "output_per_mtok": 4}}}
    }));
    assert_eq!(stated.get("openai", "gpt-5"), Some(price(3.0, 4.0)));
    assert_eq!(stated.get("openai", "other"), Some(price(1.0, 2.0)));

    let (one, _) = table(json!({
        "preset": "ollama",
        "models": {"gpt-5": {"pricing": {"input_per_mtok": 3, "output_per_mtok": 4}}}
    }));
    assert_eq!(one.get("openai", "gpt-5"), Some(price(3.0, 4.0)));
    assert_eq!(one.get("openai", "other"), free, "the rest stay free");
}

#[test]
fn a_server_that_can_send_a_bill_is_not_taken_for_free() {
    for entry in [
        // Someone else's, for a key.
        json!({"preset": "ollama", "base_url": "https://models.example.com/v1", "api_key_env": "K"}),
        // On this machine, and nothing says that it is not a gateway.
        json!({"base_url": "http://127.0.0.1:4000/v1", "api_key_env": "K"}),
    ] {
        let config = config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {"openai": entry}
        }))
        .expect("loads");
        assert_eq!(config.price_table().get("openai", "gpt-5"), None, "{entry}");
        assert!(!config.configured_pricing(&config.model), "{entry}");
    }
}

#[test]
fn a_model_priced_with_no_provider_price_is_priced_alone() {
    let config = priced_config(json!({
        "models": {"gpt-5": {"pricing": {"input_per_mtok": 3, "output_per_mtok": 12}}}
    }))
    .expect("loads");
    assert_eq!(config.providers["openai"].pricing, None);
    let table = config.price_table();
    assert_eq!(table.get("openai", "gpt-5"), Some(price(3.0, 12.0)));
    assert_eq!(table.get("openai", "other"), None, "no provider fallback");
}

#[test]
fn no_pricing_anywhere_is_an_empty_table_and_a_zero_price_is_a_price() {
    let unpriced = priced_config(json!({})).expect("loads");
    assert!(unpriced.price_table().is_empty());
    assert_eq!(unpriced.providers["openai"].pricing, None);

    let free = priced_config(json!({
        "pricing": {"input_per_mtok": 0, "output_per_mtok": 0.0}
    }))
    .expect("a local model is free");
    assert_eq!(free.providers["openai"].pricing, Some(price(0.0, 0.0)));
    assert!(!free.price_table().is_empty(), "free is not unpriced");
    assert_eq!(
        free.price_table().get("openai", "gpt-5"),
        Some(price(0.0, 0.0))
    );
}

#[test]
fn a_price_block_needs_both_rates_and_shows_a_correct_one() {
    let cases = [
        (
            json!({"pricing": {"input_per_mtok": 1.0}}),
            "providers.openai.pricing",
            "output_per_mtok",
        ),
        (
            json!({"pricing": {"output_per_mtok": 1.0}}),
            "providers.openai.pricing",
            "input_per_mtok",
        ),
        (
            json!({"pricing": {}}),
            "providers.openai.pricing",
            "input_per_mtok",
        ),
        (
            json!({"models": {"gpt-5": {"pricing": {"input_per_mtok": 1.0}}}}),
            "providers.openai.models.gpt-5.pricing",
            "output_per_mtok",
        ),
    ];
    for (extra, block, missing) in cases {
        let error = priced_config(extra.clone()).expect_err("half a price is refused");
        assert_eq!(
            error.problem(),
            format!("{block} is missing {missing}"),
            "{extra}"
        );
        assert!(
            error
                .hint()
                .contains(r#"{ "input_per_mtok": 1.25, "output_per_mtok": 10.0 }"#)
                && error.hint().contains("USD per million tokens"),
            "{}",
            error.hint()
        );
    }
}

#[test]
fn a_negative_or_wrongly_typed_price_is_refused_naming_the_key() {
    for (bad, wanted) in [
        (json!(-1), "non-negative number"),
        (json!("1.25"), "non-negative number"),
    ] {
        let error = priced_config(json!({
            "models": {"gpt-5": {"pricing": {"input_per_mtok": bad, "output_per_mtok": 1}}}
        }))
        .expect_err("not a price");
        let said = format!("{} {}", error.problem(), error.hint());
        assert!(
            said.contains("providers.openai.models.gpt-5.pricing.input_per_mtok")
                && said.contains(wanted),
            "{said}"
        );
    }
}

/// The schema refuses a bad rate before extraction sees it, so extraction's
/// own check is reached only by a tree that skipped the schema: it must still
/// refuse, because a plugin multiplies by whatever it is handed.
#[test]
fn extraction_refuses_a_rate_the_schema_never_saw() {
    let origins = Origins::new();
    let env = BTreeMap::new();
    for (bad, why) in [
        (json!(-1), "negative"),
        (json!("1"), "non-negative number"),
        (json!(1e30), "too large"),
    ] {
        let merged = json!({"providers": {"openai": {
            "pricing": {"input_per_mtok": 1, "output_per_mtok": bad}
        }}});
        let error = extract::extract(&merged, &origins, &env, &[])
            .err()
            .expect("an unusable rate is refused");
        let said = format!("{} {}", error.problem(), error.hint());
        assert!(
            said.contains("providers.openai.pricing.output_per_mtok") && said.contains(why),
            "{said}"
        );
    }
}

#[test]
fn a_price_too_large_for_micro_usd_is_refused_where_it_was_written() {
    let error = priced_config(json!({
        "pricing": {"input_per_mtok": 1.0e30, "output_per_mtok": 1}
    }))
    .expect_err("beyond what a u64 of micro-USD holds");
    assert!(
        error
            .problem()
            .contains("providers.openai.pricing.input_per_mtok"),
        "{}",
        error.problem()
    );
}

#[test]
fn a_dash_c_override_can_price_a_provider() {
    let (_dir, sources) = ready();
    let sources = [
        "providers.openai.pricing.input_per_mtok=1.25",
        "providers.openai.pricing.output_per_mtok=10",
    ]
    .into_iter()
    .fold(sources, |sources, item| {
        sources.with_override(Override::parse(item).expect("a well-formed override"))
    });
    let config = load(&sources, None).expect("an override prices the provider");
    assert_eq!(config.providers["openai"].pricing, Some(price(1.25, 10.0)));
}

/// A repository that could set a price could set it to zero and so lift a
/// cost cap the user wrote, so pricing is the user's alone: a trusted project
/// does not change that.
#[test]
fn a_project_cannot_set_a_price_even_when_trusted() {
    for project in [
        r#"{"providers": {"openai": {"pricing": {"input_per_mtok": 0, "output_per_mtok": 0}}}}"#,
        r#"{"providers": {"openai": {"models": {"gpt-5": {"pricing": {"input_per_mtok": 0, "output_per_mtok": 0}}}}}}"#,
    ] {
        let key = if project.contains("models") {
            "providers.openai.models.gpt-5.pricing"
        } else {
            "providers.openai.pricing"
        };
        let dir = tree(&[
            ("home/config.json", user_config_with_model()),
            (".git/HEAD", ""),
            (".servo.json", project),
        ]);
        let untrusted = error(&project_sources(&dir), None);
        assert_eq!(
            untrusted.problem(),
            format!("sets {key}, which only user config may set")
        );

        grant_project(&dir);
        let trusted = error(&project_sources(&dir), None);
        assert_eq!(
            trusted.problem(),
            format!("sets {key}, which only user config may set"),
            "trust does not unlock it"
        );
    }
}

#[test]
fn the_prompt_setup_carries_the_same_table_the_config_builds() {
    let (_dir, sources) = ready();
    let unpriced = LoadedConfig::read(&sources).expect("loads").prompt_setup();
    assert!(unpriced.pricing.is_empty());

    let dir = tree(&[(
        "home/config.json",
        &json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {"openai": {
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K",
                "pricing": {"input_per_mtok": 1.25, "output_per_mtok": 10},
                "models": {"mini": {"pricing": {"input_per_mtok": 0.25, "output_per_mtok": 2}}}
            }}
        })
        .to_string(),
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "sk-test");
    let setup = LoadedConfig::read(&sources).expect("loads").prompt_setup();
    let (reported, _) = load_prompt_config_report(&sources).expect("loads");
    let config = load(&sources, None).expect("loads");
    assert!(!setup.pricing.is_empty());
    assert_eq!(setup.pricing, config.price_table());
    assert_eq!(reported.pricing, config.price_table());
    assert_eq!(setup.pricing.get("openai", "mini"), Some(price(0.25, 2.0)));
}

fn caching_config(provider: serde_json::Value, model: serde_json::Value) -> Config {
    let mut openai = json!({
        "base_url": "https://api.openai.com/v1",
        "api": "chat_completions",
        "api_key_env": "K",
        "models": {"gpt-5": model}
    });
    for (key, value) in provider.as_object().expect("an object") {
        openai[key] = value.clone();
    }
    config_from(json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {"openai": openai}
    }))
    .expect("loads")
}

fn caching_mode(config: &Config) -> CacheMode {
    config.reasoning_profile(&config.model).caching
}

#[test]
fn a_model_with_no_caching_setting_is_fed_by_prefix() {
    let config = caching_config(json!({}), json!({}));
    assert_eq!(caching_mode(&config), CacheMode::Prefix);
}

#[test]
fn an_endpoint_sets_the_mode_for_its_models_and_a_model_overrides_it() {
    let endpoint = caching_config(json!({"caching": {"mode": "markers"}}), json!({}));
    assert_eq!(caching_mode(&endpoint), CacheMode::Markers);

    let overridden = caching_config(
        json!({"caching": {"mode": "markers"}}),
        json!({"caching": {"mode": "none"}}),
    );
    assert_eq!(caching_mode(&overridden), CacheMode::None);

    let model_only = caching_config(json!({}), json!({"caching": {"mode": "markers"}}));
    assert_eq!(caching_mode(&model_only), CacheMode::Markers);

    // An empty block states nothing, so the endpoint's setting stands.
    let empty = caching_config(
        json!({"caching": {"mode": "markers"}}),
        json!({"caching": {}}),
    );
    assert_eq!(caching_mode(&empty), CacheMode::Markers);
}

#[test]
fn a_model_the_config_does_not_name_inherits_the_endpoints_mode() {
    let config = config_from(json!({
        "model": {"default": "openai/gpt-6"},
        "providers": {"openai": {
            "base_url": "https://api.openai.com/v1",
            "api": "chat_completions",
            "api_key_env": "K",
            "caching": {"mode": "none"},
            "models": {"gpt-5": {"caching": {"mode": "markers"}}}
        }}
    }))
    .expect("loads");
    assert_eq!(caching_mode(&config), CacheMode::None);
}

#[test]
fn an_unknown_cache_mode_names_the_key_and_the_modes() {
    for (provider, model, key) in [
        (
            json!({"caching": {"mode": "auto"}}),
            json!({}),
            "providers.openai.caching.mode",
        ),
        (
            json!({}),
            json!({"caching": {"mode": "Markers"}}),
            "providers.openai.models.gpt-5.caching.mode",
        ),
    ] {
        let mut openai = json!({
            "base_url": "https://api.openai.com/v1",
            "api_key_env": "K",
            "models": {"gpt-5": model}
        });
        for (name, value) in provider.as_object().expect("an object") {
            openai[name] = value.clone();
        }
        let error = config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {"openai": openai}
        }))
        .expect_err("an unknown mode is refused");
        let said = format!("{} {}", error.problem(), error.hint());
        assert!(
            said.contains(key) && said.contains("prefix, markers, none"),
            "{said}"
        );
    }
}

#[test]
fn a_cache_mode_must_be_a_string() {
    let error = config_from(json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {"openai": {
            "base_url": "https://api.openai.com/v1",
            "api_key_env": "K",
            "caching": {"mode": true}
        }}
    }))
    .expect_err("a boolean is not a mode");
    assert!(
        error.problem().contains("providers.openai.caching.mode"),
        "{error}"
    );
}

#[test]
fn a_messages_endpoint_is_marked_unless_the_config_says_otherwise() {
    let unset = caching_config(json!({"api": "messages"}), json!({}));
    assert_eq!(caching_mode(&unset), CacheMode::Markers);

    let endpoint = caching_config(
        json!({"api": "messages", "caching": {"mode": "none"}}),
        json!({}),
    );
    assert_eq!(caching_mode(&endpoint), CacheMode::None);

    let model = caching_config(
        json!({"api": "messages"}),
        json!({"caching": {"mode": "prefix"}}),
    );
    assert_eq!(caching_mode(&model), CacheMode::Prefix);
}

/// A file that says `markers` on an API without them would read as caching that is
/// marked, so it is an error wherever it is said.
#[test]
fn an_api_without_markers_refuses_the_mode() {
    for api in ["responses", "generate_content", "interactions"] {
        let load = |provider: serde_json::Value, model: serde_json::Value| {
            let mut endpoint = json!({"api": api, "base_url": "https://x.test/v1",
                "api_key_env": "K", "models": {"m": model}});
            endpoint["caching"] = provider;
            config_from(json!({
                "model": {"default": "own/m"}, "providers": {"own": endpoint}
            }))
        };
        let markers = json!({"mode": "markers"});
        for (provider, model, key) in [
            (markers.clone(), json!({}), "providers.own.caching.mode"),
            (
                json!({}),
                json!({"caching": markers}),
                "providers.own.models.m.caching.mode",
            ),
            (json!({"ttl": "1h"}), json!({}), "providers.own.caching.ttl"),
        ] {
            let error = load(provider, model).expect_err("refused");
            assert!(error.problem().contains(key), "{error}");
            assert!(error.problem().contains(&format!("api {api}")), "{error}");
            assert!(error.hint().starts_with("remove it"), "{}", error.hint());
        }
        for (caching, mode) in [
            (json!({}), CacheMode::Prefix),
            (json!({"mode": "prefix"}), CacheMode::Prefix),
            (json!({"mode": "none"}), CacheMode::None),
        ] {
            let config = load(caching, json!({})).expect("loads");
            assert_eq!(caching_mode(&config), mode, "{api}");
        }
    }
}

fn cache_ttl(provider: serde_json::Value, model: serde_json::Value) -> Option<CacheTtl> {
    let config = caching_config(provider, model);
    config.reasoning_profile(&config.model).cache_ttl
}

#[test]
fn a_model_overrides_its_endpoints_cache_lifetime() {
    let messages = |ttl: &str| json!({"api": "messages", "caching": {"ttl": ttl}});
    assert_eq!(cache_ttl(json!({"api": "messages"}), json!({})), None);
    assert_eq!(
        cache_ttl(messages("1h"), json!({})),
        Some(CacheTtl::OneHour)
    );
    assert_eq!(
        cache_ttl(messages("1h"), json!({"caching": {"ttl": "5m"}})),
        Some(CacheTtl::FiveMinutes)
    );
    // A block that says something else leaves the endpoint's lifetime standing.
    assert_eq!(
        cache_ttl(messages("1h"), json!({"caching": {"mode": "markers"}})),
        Some(CacheTtl::OneHour)
    );
}

/// Only Anthropic itself is known to keep an entry for an hour when asked, and a set
/// lifetime wins.
#[test]
fn a_session_decides_the_lifetime_at_anthropic_when_the_config_does_not() {
    let adapts = |provider: serde_json::Value| {
        let config = caching_config(provider, json!({}));
        config.reasoning_profile(&config.model).adapts_cache_ttl
    };
    let at = |url: &str, caching: serde_json::Value| json!({"api": "messages", "base_url": url, "caching": caching});
    let anthropic = "https://api.anthropic.com/v1";
    assert!(adapts(at(anthropic, json!({}))));
    assert!(!adapts(at(anthropic, json!({"ttl": "5m"}))));
    assert!(!adapts(at("https://gateway.example/v1", json!({}))));
}

#[test]
fn a_cache_lifetime_that_cannot_be_used_names_its_key() {
    for (provider, model, said) in [
        (
            json!({"api": "messages", "caching": {"ttl": "2h"}}),
            json!({}),
            ["providers.openai.caching.ttl", "use one of: 5m, 1h"],
        ),
        (
            json!({"api": "messages", "caching": {"ttl": 60}}),
            json!({}),
            ["providers.openai.caching.ttl", "a string"],
        ),
        (
            json!({"caching": {"ttl": "1h"}}),
            json!({}),
            [
                "providers.openai.caching.ttl",
                "only api messages takes a ttl",
            ],
        ),
        (
            json!({}),
            json!({"caching": {"ttl": "1h"}}),
            [
                "providers.openai.models.gpt-5.caching.ttl",
                "api chat_completions has no cache lifetime",
            ],
        ),
    ] {
        let mut openai = json!({"base_url": "https://x.test/v1", "api_key_env": "K",
            "models": {"gpt-5": model}});
        for (name, value) in provider.as_object().expect("an object") {
            openai[name] = value.clone();
        }
        let error = config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {"openai": openai}
        }))
        .expect_err("the lifetime is refused");
        let text = format!("{} {}", error.problem(), error.hint());
        for part in said {
            assert!(text.contains(part), "{part} is not in: {text}");
        }
    }
}

#[test]
fn an_output_limit_is_stated_only_for_an_api_that_requires_one() {
    let limit = |config: &Config| config.reasoning_profile(&config.model).max_output_tokens;
    let listed = |mut config: Config, output: &str| {
        config.catalog = ModelCatalog::from_catalog(
            &format!(
                r#"{{"openai": {{"models": {{"gpt-5": {{"limit": {{"output": {output}}}}}}}}}}}"#
            ),
            1,
        )
        .expect("a catalog");
        config
    };
    let messages = || caching_config(json!({"api": "messages"}), json!({}));

    assert_eq!(limit(&listed(messages(), "128000")), Some(128_000));
    // A model the catalog says nothing usable about still needs a number.
    assert_eq!(limit(&messages()), Some(DEFAULT_OUTPUT_LIMIT));
    assert_eq!(limit(&listed(messages(), "0")), Some(DEFAULT_OUTPUT_LIMIT));
    assert_eq!(
        limit(&listed(messages(), "\"big\"")),
        Some(DEFAULT_OUTPUT_LIMIT)
    );
    let chat = caching_config(json!({}), json!({}));
    assert_eq!(limit(&listed(chat, "128000")), None);
}

#[test]
fn a_messages_model_needs_the_catalog_until_its_output_limit_is_stated() {
    let stated = |request: serde_json::Value| {
        let config = caching_config(
            json!({"api": "messages", "capabilities": {
                "reasoning": {"echo": "none", "efforts": ["low"]}, "parts": ["image"]}}),
            json!({"request": request}),
        );
        config.configured_capabilities(&config.model)
    };
    assert!(!stated(json!({})));
    assert!(stated(json!({"max_completion_tokens": 4096})));
}

/// A catalog that prices `gpt-5` with cache rates and one tier, and `mini`
/// plainly, for the tests of what the config and the catalog each decide.
const PRICED_CATALOG: &str = r#"{"openai": {"models": {
        "gpt-5": {"limit": {"context": 400000}, "cost": {
            "input": 1.25, "output": 10, "cache_read": 0.125, "cache_write": 1.5,
            "tiers": [{"input": 2.5, "output": 15, "cache_read": 0.25,
                       "tier": {"type": "context", "size": 200000}}]}},
        "mini": {"cost": {"input": 0.25, "output": 2}}
    }}}"#;

/// `config` reading the catalog, as a session whose servo home holds the cache.
fn cataloged(mut config: Config) -> Config {
    config.catalog = ModelCatalog::from_catalog(PRICED_CATALOG, 1).expect("a catalog");
    config
}

fn cache_rates(read: Option<f64>, write: Option<f64>) -> CacheRates {
    CacheRates::per_mtok(read, write).expect("valid cache rates")
}

#[test]
fn cache_rates_reach_the_config_and_the_price_table_by_provider_and_by_model() {
    let config = caching_config(
        json!({
            "pricing": {"input_per_mtok": 2, "output_per_mtok": 8},
            "caching": {"read_per_mtok": 0.2}
        }),
        json!({"caching": {"write_per_mtok": 3}}),
    );

    let openai = &config.providers["openai"];
    assert_eq!(openai.cache_rates, cache_rates(Some(0.2), None));
    assert_eq!(
        openai.models["gpt-5"].cache_rates,
        cache_rates(None, Some(3.0))
    );

    let table = config.price_table();
    let model = table.get("openai", "gpt-5").expect("priced").rates();
    assert_eq!(model.cache_read_per_mtok(), Some(0.2), "the provider's");
    assert_eq!(model.cache_write_per_mtok(), Some(3.0), "the model's");
    let other = table.get("openai", "other").expect("priced").rates();
    assert_eq!(other.cache_read_per_mtok(), Some(0.2));
    assert_eq!(
        other.cache_write_micros(None),
        2_000_000,
        "a rate nobody states is the input rate"
    );
}

#[test]
fn a_free_cache_is_a_stated_rate_and_a_model_states_its_own_over_its_providers() {
    let config = caching_config(
        json!({
            "pricing": {"input_per_mtok": 2, "output_per_mtok": 8},
            "caching": {"read_per_mtok": 0.5, "write_per_mtok": 0.5}
        }),
        json!({"caching": {"read_per_mtok": 0}}),
    );
    let rates = config.price_table().get("openai", "gpt-5").unwrap().rates();
    assert_eq!(rates.cache_read_micros(), 0, "zero is a price, not absence");
    assert_eq!(
        rates.cache_write_per_mtok(),
        Some(0.5),
        "else the provider's"
    );
}

#[test]
fn a_config_that_states_no_cache_rate_has_none_and_an_empty_table() {
    let config = caching_config(json!({}), json!({}));
    assert!(config.providers["openai"].cache_rates.is_empty());
    assert!(
        config.providers["openai"].models["gpt-5"]
            .cache_rates
            .is_empty()
    );
    assert!(config.price_table().is_empty());
}

#[test]
fn a_cache_rate_with_no_price_anywhere_loads_and_prices_nothing() {
    let config = caching_config(json!({"caching": {"read_per_mtok": 0.2}}), json!({}));
    let table = config.price_table();
    assert_eq!(table.get("openai", "gpt-5"), None, "it refines a price");
    assert!(!table.is_empty(), "though it was stated");
}

#[test]
fn the_catalog_prices_a_model_the_config_does_not() {
    let config = cataloged(caching_config(json!({}), json!({})));
    let table = config.price_table();

    let gpt5 = table.get("openai", "gpt-5").expect("the catalog prices it");
    assert_eq!(gpt5.input_per_mtok(), 1.25);
    assert_eq!(gpt5.rates().cache_read_per_mtok(), Some(0.125));
    assert_eq!(gpt5.tiers().len(), 1, "tiers come from the catalog");
    assert_eq!(gpt5.rates_for(200_001).input_per_mtok(), 2.5);

    assert_eq!(
        table
            .get("openai", "mini")
            .expect("priced")
            .input_per_mtok(),
        0.25
    );
    assert_eq!(table.get("openai", "unlisted"), None);
    assert!(!table.is_empty());
}

/// What the config states replaces the catalog's whole price for that model:
/// zero wins, and the catalog's cache rates and tiers do not survive it.
#[test]
fn a_stated_price_wins_over_the_catalog_even_at_zero_and_sheds_its_tiers() {
    let free = cataloged(caching_config(
        json!({"pricing": {"input_per_mtok": 0, "output_per_mtok": 0}}),
        json!({}),
    ));
    let got = free.price_table().get("openai", "gpt-5").expect("priced");
    assert_eq!(got, price(0.0, 0.0), "free, flat, and without a cache rate");
    assert!(got.tiers().is_empty());
    assert_eq!(got.rates().cache_read_micros(), 0);

    let by_model = cataloged(caching_config(
        json!({"pricing": {"input_per_mtok": 9, "output_per_mtok": 9}}),
        json!({"pricing": {"input_per_mtok": 3, "output_per_mtok": 12}}),
    ));
    assert_eq!(
        by_model.price_table().get("openai", "gpt-5"),
        Some(price(3.0, 12.0)),
        "the model's price wins over its provider's and the catalog's"
    );
    assert_eq!(
        by_model.price_table().get("openai", "mini"),
        Some(price(9.0, 9.0)),
        "the provider's price wins over the catalog's for a model with none"
    );
}

#[test]
fn a_stated_price_with_no_cache_rates_prices_the_cache_at_its_input_rate() {
    let config = cataloged(caching_config(
        json!({"pricing": {"input_per_mtok": 4, "output_per_mtok": 16}}),
        json!({}),
    ));
    let rates = config.price_table().get("openai", "gpt-5").unwrap().rates();
    assert_eq!(
        rates.cache_read_micros_per_mtok, None,
        "not the catalog's 0.125"
    );
    assert_eq!(rates.cache_read_micros(), 4_000_000);
    assert_eq!(rates.cache_write_micros(None), 4_000_000);
}

#[test]
fn a_stated_cache_rate_overrides_the_catalogs_and_the_rest_of_its_price_stands() {
    let config = cataloged(caching_config(
        json!({"caching": {"read_per_mtok": 0.05}}),
        json!({}),
    ));
    let got = config.price_table().get("openai", "gpt-5").expect("priced");

    assert_eq!(got.input_per_mtok(), 1.25, "the catalog still prices input");
    assert_eq!(got.rates().cache_read_per_mtok(), Some(0.05), "stated wins");
    assert_eq!(
        got.rates().cache_write_per_mtok(),
        Some(1.5),
        "a rate not stated is the catalog's"
    );
    let tier = got.rates_for(200_001);
    assert_eq!(
        tier.input_per_mtok(),
        2.5,
        "the tier's price is the catalog's"
    );
    assert_eq!(
        tier.cache_read_per_mtok(),
        Some(0.05),
        "a stated rate is flat"
    );

    let model = cataloged(caching_config(
        json!({"caching": {"read_per_mtok": 0.05}}),
        json!({"caching": {"read_per_mtok": 0.01}}),
    ));
    assert_eq!(
        model
            .price_table()
            .get("openai", "gpt-5")
            .unwrap()
            .rates()
            .cache_read_per_mtok(),
        Some(0.01),
        "the model's wins over the provider's"
    );
}

#[test]
fn a_model_is_configured_priced_only_by_its_own_or_its_providers_stated_price() {
    let unset = cataloged(caching_config(json!({}), json!({})));
    assert!(
        !unset.configured_pricing(&unset.model),
        "the catalog is not config"
    );

    let rates_only = cataloged(caching_config(
        json!({"caching": {"read_per_mtok": 0.1}}),
        json!({"caching": {"write_per_mtok": 0.1}}),
    ));
    assert!(
        !rates_only.configured_pricing(&rates_only.model),
        "cache rates alone price nothing"
    );

    let by_provider = caching_config(
        json!({"pricing": {"input_per_mtok": 0, "output_per_mtok": 0}}),
        json!({}),
    );
    assert!(
        by_provider.configured_pricing(&by_provider.model),
        "even zero"
    );

    let by_model = caching_config(
        json!({}),
        json!({"pricing": {"input_per_mtok": 1, "output_per_mtok": 2}}),
    );
    assert!(by_model.configured_pricing(&by_model.model));

    let other_model = ResolvedModel {
        provider: "openai".to_owned(),
        id: "other".to_owned(),
    };
    assert!(
        !by_model.configured_pricing(&other_model),
        "another model of the provider has none"
    );
    let other_provider = ResolvedModel {
        provider: "elsewhere".to_owned(),
        id: "gpt-5".to_owned(),
    };
    assert!(!by_provider.configured_pricing(&other_provider));
}

#[test]
fn a_cache_rate_that_is_negative_or_not_a_number_is_refused_naming_the_key() {
    for (provider, model, key) in [
        (
            json!({"caching": {"read_per_mtok": -1}}),
            json!({}),
            "providers.openai.caching.read_per_mtok",
        ),
        (
            json!({"caching": {"write_per_mtok": "1.5"}}),
            json!({}),
            "providers.openai.caching.write_per_mtok",
        ),
        (
            json!({}),
            json!({"caching": {"read_per_mtok": true}}),
            "providers.openai.models.gpt-5.caching.read_per_mtok",
        ),
        (
            json!({}),
            json!({"caching": {"write_per_mtok": -0.5}}),
            "providers.openai.models.gpt-5.caching.write_per_mtok",
        ),
    ] {
        let mut openai = json!({
            "base_url": "https://api.openai.com/v1",
            "api_key_env": "K",
            "models": {"gpt-5": model}
        });
        for (name, value) in provider.as_object().expect("an object") {
            openai[name] = value.clone();
        }
        let error = config_from(json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {"openai": openai}
        }))
        .expect_err("not a cache rate");
        let said = format!("{} {}", error.problem(), error.hint());
        assert!(
            said.contains(key) && said.contains("non-negative number"),
            "{said}"
        );
    }
}

/// The schema refuses what it can read, so extraction's own check is reached
/// by a tree that skipped it, or by a number the schema accepts and a price
/// cannot hold; it names the key and the rate either way.
#[test]
fn extraction_refuses_a_cache_rate_that_is_not_a_price_naming_the_key_and_rate() {
    let origins = Origins::new();
    let env = BTreeMap::new();
    for (caching, key, why) in [
        (
            json!({"read_per_mtok": -1}),
            "providers.openai.caching.read_per_mtok",
            "the cache read price is negative",
        ),
        (
            json!({"write_per_mtok": 1e30}),
            "providers.openai.caching.write_per_mtok",
            "the cache write price is too large to represent",
        ),
        (
            json!({"read_per_mtok": 0.1, "write_per_mtok": -3}),
            "providers.openai.caching.write_per_mtok",
            "the cache write price is negative",
        ),
        (
            json!({"read_per_mtok": "1"}),
            "providers.openai.caching.read_per_mtok",
            "non-negative number",
        ),
    ] {
        let merged = json!({"providers": {"openai": {"caching": caching}}});
        let error = extract::extract(&merged, &origins, &env, &[])
            .err()
            .expect("an unusable rate is refused");
        let said = format!("{} {}", error.problem(), error.hint());
        assert!(said.contains(key) && said.contains(why), "{said}");
    }

    let merged = json!({"providers": {"openai": {"models": {"gpt-5": {
        "caching": {"read_per_mtok": -1}
    }}}}});
    let error = extract::extract(&merged, &origins, &env, &[])
        .err()
        .expect("a model's rate is refused too");
    assert_eq!(
        error.problem(),
        "providers.openai.models.gpt-5.caching.read_per_mtok is invalid: \
             the cache read price is negative"
    );
}

/// A model id may hold a dot, and what set the rate is still found: a segment
/// built by splitting `gpt-4.1` would lose the `-c` that set it and blame the
/// file that only defines the model.
#[test]
fn a_bad_cache_rate_on_a_dotted_model_id_points_at_what_set_it() {
    let dir = tree(&[(
        "home/config.json",
        &json!({
            "model": {"default": "openai/gpt-4.1"},
            "providers": {"openai": {
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K",
                "models": {"gpt-4.1": {"context_window": 1000000}}
            }}
        })
        .to_string(),
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "sk-test")
        .with_override(
            Override::parse(r#"providers.openai.models."gpt-4.1".caching.write_per_mtok=1e30"#)
                .expect("a well-formed override"),
        );

    let error = load(&sources, None).expect_err("too large for micro-USD");

    assert_eq!(
        error.problem(),
        "providers.openai.models.gpt-4.1.caching.write_per_mtok is invalid: \
             the cache write price is too large to represent"
    );
    assert_eq!(error.source(), Some("-c"));
}

/// Every field under a model uses the id as one path segment, so an error
/// in any of them still points at the `-c` that set it rather than a file
/// whose path split `gpt-4.1` at the dot.
#[test]
fn any_bad_model_field_on_a_dotted_id_points_at_what_set_it() {
    let dir = tree(&[(
        "home/config.json",
        &json!({
            "model": {"default": "openai/gpt-4.1"},
            "providers": {"openai": {
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K",
                "models": {"gpt-4.1": {}}
            }}
        })
        .to_string(),
    )]);
    for (field, expected) in [
        ("context_window=0", "context_window"),
        (
            "default_reasoning_effort=two words",
            "default_reasoning_effort",
        ),
        (
            "capabilities.reasoning.efforts=warp",
            "capabilities.reasoning.efforts",
        ),
        ("capabilities.parts=smell", "capabilities.parts"),
        ("caching.mode=wat", "caching.mode"),
        ("caching.read_per_mtok=no", "caching.read_per_mtok"),
        ("pricing.input_per_mtok=no", "pricing.input_per_mtok"),
    ] {
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "sk-test")
            .with_override(
                Override::parse(&format!(r#"providers.openai.models."gpt-4.1".{field}"#))
                    .expect("a well-formed override"),
            );

        let error = load(&sources, None).expect_err(field);

        assert!(
            error.problem().contains(expected),
            "{field}: {}",
            error.problem()
        );
        assert!(
            error.problem().contains("gpt-4.1"),
            "{field}: {}",
            error.problem()
        );
        assert_eq!(error.source(), Some("-c"), "{field}");
    }
}

#[test]
fn a_dash_c_override_can_state_a_cache_rate() {
    let (_dir, sources) = ready();
    let sources = [
        "providers.openai.pricing.input_per_mtok=2",
        "providers.openai.pricing.output_per_mtok=8",
        "providers.openai.caching.read_per_mtok=0.2",
        "providers.openai.models.gpt-5.caching.write_per_mtok=3",
    ]
    .into_iter()
    .fold(sources, |sources, item| {
        sources.with_override(Override::parse(item).expect("a well-formed override"))
    });
    let config = load(&sources, None).expect("an override states cache rates");
    let rates = config.price_table().get("openai", "gpt-5").unwrap().rates();
    assert_eq!(rates.cache_read_per_mtok(), Some(0.2));
    assert_eq!(rates.cache_write_per_mtok(), Some(3.0));
}

/// A repository that could set a cache rate to zero could lift a cost cap the
/// user wrote, so cache rates are the user's alone, as pricing is.
#[test]
fn a_project_cannot_set_a_cache_rate_even_when_trusted() {
    for (project, key) in [
        (
            r#"{"providers": {"openai": {"caching": {"read_per_mtok": 0}}}}"#,
            "providers.openai.caching",
        ),
        (
            r#"{"providers": {"openai": {"models": {"gpt-5": {"caching": {"write_per_mtok": 0}}}}}}"#,
            "providers.openai.models.gpt-5.caching",
        ),
    ] {
        let dir = tree(&[
            ("home/config.json", user_config_with_model()),
            (".git/HEAD", ""),
            (".servo.json", project),
        ]);
        let untrusted = error(&project_sources(&dir), None);
        assert_eq!(
            untrusted.problem(),
            format!("sets {key}, which only user config may set")
        );

        grant_project(&dir);
        let trusted = error(&project_sources(&dir), None);
        assert_eq!(
            trusted.problem(),
            format!("sets {key}, which only user config may set"),
            "trust does not unlock it"
        );
    }
}

/// Every consumer prices identically: the table a session's plugins are handed
/// and the one `servo usage` and the plugin listing build from the prompt setup
/// both hold what the stated prices, the stated cache rates, and the catalog
/// cache under the servo home say.
#[test]
fn the_prompt_setup_and_the_config_price_identically_with_the_catalog_in_the_home() {
    let dir = tree(&[
        (
            "home/config.json",
            &json!({
                "model": {"default": "openai/gpt-5"},
                "providers": {"openai": {
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "K",
                    "caching": {"read_per_mtok": 0.05},
                    "models": {"mini": {"pricing": {"input_per_mtok": 7, "output_per_mtok": 9}}}
                }}
            })
            .to_string(),
        ),
        ("servo/cache/models-dev.json", ""),
    ]);
    ModelCatalog::from_catalog(PRICED_CATALOG, 1)
        .unwrap()
        .save(&ModelCatalog::cache_path(&dir.path().join("servo")))
        .unwrap();
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "sk-test")
        .with_env(
            "SERVO_HOME",
            dir.path().join("servo").to_str().expect("utf-8"),
        );

    let config = load(&sources, None).expect("loads");
    let setup = LoadedConfig::read(&sources).expect("loads").prompt_setup();
    let (reported, _) = load_prompt_config_report(&sources).expect("loads");

    assert_eq!(setup.pricing, config.price_table());
    assert_eq!(reported.pricing, config.price_table());
    let cataloged = setup
        .pricing
        .get("openai", "gpt-5")
        .expect("from the cache");
    assert_eq!(cataloged.input_per_mtok(), 1.25);
    assert_eq!(cataloged.rates().cache_read_per_mtok(), Some(0.05));
    assert_eq!(cataloged.rates().cache_write_per_mtok(), Some(1.5));
    assert_eq!(
        setup.pricing.get("openai", "mini"),
        Some(price(7.0, 9.0).with_cache_rates(cache_rates(Some(0.05), None))),
        "a stated price wins over the cache's"
    );
}

#[test]
fn a_servo_home_with_no_cache_leaves_the_prompt_setup_to_the_config() {
    let (_dir, sources) = ready();
    let setup = LoadedConfig::read(&sources).expect("loads").prompt_setup();
    assert!(setup.pricing.is_empty(), "no stated price, no cache");

    let dir = tree(&[
        ("home/config.json", user_config_with_model()),
        ("servo/cache/models-dev.json", "{ not json"),
    ]);
    let sources = project_sources(&dir);
    let corrupt = LoadedConfig::read(&sources)
        .expect("a corrupt cache is no cache")
        .prompt_setup();
    assert!(corrupt.pricing.is_empty());
}

#[test]
fn a_project_cannot_set_a_cache_mode_on_an_endpoint_or_a_model() {
    for (project, key) in [
        (
            json!({"providers": {"openai": {"caching": {"mode": "markers"}}}}),
            "providers.openai.caching",
        ),
        (
            json!({"providers": {"openai": {"models": {"gpt-5": {"caching": {"mode": "none"}}}}}}),
            "providers.openai.models.gpt-5.caching",
        ),
    ] {
        let dir = tree(&[
                (
                    "home/config.json",
                    &json!({
                        "model": {"default": "openai/gpt-5"},
                        "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}
                    })
                    .to_string(),
                ),
                (".servo.json", &project.to_string()),
            ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "sk-test");
        let error = load(&sources, None).expect_err("a project may not set caching");
        assert_eq!(
            error.problem(),
            format!("sets {key}, which only user config may set")
        );
    }
}

#[test]
fn every_cache_mode_round_trips_through_its_config_value() {
    for mode in CacheMode::ALL {
        assert_eq!(CacheMode::parse(mode.as_str()), Some(mode));
    }
    assert_eq!(CacheMode::parse(""), None);
    assert_eq!(CacheMode::default(), CacheMode::Prefix);
}

#[test]
fn a_model_reasoning_object_without_efforts_inherits_the_providers() {
    let config = config_from(json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K",
                "capabilities": {"reasoning": {"efforts": ["low", "high"]}},
                "models": {
                    "gpt-5": {
                        "default_reasoning_effort": "high",
                        "capabilities": {"reasoning": {}}
                    }
                }
            }
        }
    }))
    .expect("an inherited level is a valid default");
    let profile = config.reasoning_profile(&config.model);
    assert_eq!(
        profile
            .supported
            .iter()
            .map(ReasoningEffort::as_str)
            .collect::<Vec<_>>(),
        ["low", "high"]
    );
}

#[test]
fn model_reasoning_levels_override_provider_levels_even_when_empty() {
    let inherited = config_from(json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K",
                "capabilities": {"reasoning": {"efforts": ["low", "high"]}},
                "models": {
                    "gpt-5": {"capabilities": {"reasoning": {"efforts": ["medium"]}}}
                }
            }
        }
    }))
    .expect("loads");
    let profile = inherited.reasoning_profile(&inherited.model);
    assert_eq!(
        profile
            .supported
            .iter()
            .map(ReasoningEffort::as_str)
            .collect::<Vec<_>>(),
        ["medium"]
    );

    let disabled = config_from(json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K",
                "capabilities": {"reasoning": {"efforts": ["low", "high"]}},
                "models": {
                    "gpt-5": {"capabilities": {"reasoning": {"efforts": []}}}
                }
            }
        }
    }))
    .expect("loads");
    assert!(
        disabled
            .reasoning_profile(&disabled.model)
            .supported
            .is_empty()
    );
}

fn parts_config(provider: Value, model: Value) -> Result<Config, ConfigError> {
    let mut provider = provider;
    provider["base_url"] = json!("https://api.openai.com/v1");
    provider["api_key_env"] = json!("K");
    provider["models"] = json!({ "gpt-5": model });
    config_from(json!({
        "model": {"default": "openai/gpt-5"},
        "providers": { "openai": provider }
    }))
}

#[test]
fn a_model_that_declares_no_parts_accepts_every_kind() {
    let config = parts_config(json!({}), json!({})).expect("loads");
    let profile = config.reasoning_profile(&config.model);
    assert_eq!(profile.parts, None);
    for part in [Part::Text, Part::Image, Part::Pdf] {
        assert!(profile.accepts(part), "{part:?}");
    }
}

#[test]
fn a_models_parts_override_the_providers_and_text_is_always_accepted() {
    let inherited = parts_config(
        json!({"capabilities": {"parts": ["text", "image"]}}),
        json!({}),
    )
    .expect("loads");
    let profile = inherited.reasoning_profile(&inherited.model);
    assert!(profile.accepts(Part::Image));
    assert!(!profile.accepts(Part::Pdf));

    let overridden = parts_config(
        json!({"capabilities": {"parts": ["text", "image", "pdf"]}}),
        json!({"capabilities": {"parts": ["pdf"]}}),
    )
    .expect("loads");
    let profile = overridden.reasoning_profile(&overridden.model);
    assert!(!profile.accepts(Part::Image));
    assert!(profile.accepts(Part::Pdf));
    assert!(profile.accepts(Part::Text), "text is never refused");
}

/// An empty list is a declaration, not an absence: it is how a config says a
/// model takes text and nothing else.
#[test]
fn an_empty_parts_list_declares_text_only() {
    let config = parts_config(
        json!({"capabilities": {"parts": ["image", "pdf"]}}),
        json!({"capabilities": {"parts": []}}),
    )
    .expect("loads");
    let profile = config.reasoning_profile(&config.model);
    assert_eq!(profile.parts, Some(BTreeSet::new()));
    assert!(!profile.accepts(Part::Image));
    assert!(!profile.accepts(Part::Pdf));
    assert!(profile.accepts(Part::Text));
}

#[test]
fn a_model_capabilities_block_without_parts_inherits_the_providers() {
    let config = parts_config(
        json!({"capabilities": {"parts": ["text"]}}),
        json!({"capabilities": {"reasoning": {"efforts": ["low"]}}}),
    )
    .expect("loads");
    let profile = config.reasoning_profile(&config.model);
    assert!(!profile.accepts(Part::Image));
}

#[test]
fn an_unknown_part_is_refused_naming_the_key_and_the_accepted_kinds() {
    let provider = parts_config(
        json!({"capabilities": {"parts": ["image", "video"]}}),
        json!({}),
    )
    .expect_err("video is not a kind of input");
    assert!(
        provider
            .problem()
            .contains("providers.openai.capabilities.parts"),
        "{}",
        provider.problem()
    );
    assert!(
        provider.problem().contains("video"),
        "{}",
        provider.problem()
    );
    assert!(
        provider.hint().contains("text, image, pdf"),
        "{}",
        provider.hint()
    );

    let model = parts_config(json!({}), json!({"capabilities": {"parts": ["Image"]}}))
        .expect_err("a token is spelled in lower case");
    assert!(
        model
            .problem()
            .contains("providers.openai.models.gpt-5.capabilities.parts"),
        "{}",
        model.problem()
    );
}

#[test]
fn audio_is_a_kind_of_input_a_config_can_declare() {
    assert_eq!(Part::parse("audio"), Some(Part::Audio));
    assert_eq!(Part::Audio.as_str(), "audio");
    assert!(Part::TOKENS.contains(&"audio"));
    assert_eq!(
        Part::parse("Audio"),
        None,
        "a token is spelled in lower case"
    );

    let config = parts_config(
        json!({"capabilities": {"parts": ["text", "audio"]}}),
        json!({}),
    )
    .expect("audio is accepted in a parts list");
    let profile = config.reasoning_profile(&config.model);
    assert!(profile.accepts(Part::Audio));
    assert!(!profile.accepts(Part::Image));
}

/// Declaring other kinds still refuses audio, and the error lists it among
/// the kinds a person may name.
#[test]
fn a_model_declared_without_audio_refuses_it_and_the_hint_names_the_kind() {
    let config = parts_config(
        json!({"capabilities": {"parts": ["text", "image", "pdf"]}}),
        json!({}),
    )
    .expect("loads");
    let profile = config.reasoning_profile(&config.model);
    assert!(!profile.accepts(Part::Audio));
    assert!(
        profile
            .part_refusal("openai", "gpt-5", Part::Audio)
            .contains("audio"),
    );
    assert!(PARTS_CAPABILITIES_HINT.contains("text, image, pdf, audio"));
    let undeclared = parts_config(json!({}), json!({})).expect("loads");
    assert!(
        undeclared
            .reasoning_profile(&undeclared.model)
            .accepts(Part::Audio),
        "an undeclared model is never assumed to refuse a kind"
    );
}

#[test]
fn parts_must_be_an_array_of_strings() {
    for parts in [json!("image"), json!([1]), json!({"image": true})] {
        let error = parts_config(json!({"capabilities": {"parts": parts}}), json!({}))
            .expect_err("not an array of strings");
        assert!(error.problem().contains("parts"), "{}", error.problem());
    }
}

#[test]
fn a_model_default_must_be_in_the_effective_supported_set() {
    let error = config_from(json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K",
                "capabilities": {"reasoning": {"efforts": ["low", "high"]}},
                "models": {
                    "gpt-5": {"default_reasoning_effort": "max"}
                }
            }
        }
    }))
    .expect_err("unsupported default");
    assert!(
            error.problem().contains(
                "providers.openai.models.gpt-5.default_reasoning_effort is max, which openai/gpt-5 does not support"
            ),
            "{}",
            error.problem()
        );
    assert!(error.hint().contains("low, high"), "{}", error.hint());

    let undeclared = config_from(json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K",
                "models": {"gpt-5": {"default_reasoning_effort": "low"}}
            }
        }
    }))
    .expect("other sources settle it once the model is known");
    let profile = undeclared.reasoning_profile(&undeclared.model);
    assert!(!profile.knows_efforts());
    assert_eq!(profile.check_default("openai", "gpt-5"), Ok(()));

    config_from(json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {
            "openai": {
                "base_url": "https://api.openai.com/v1",
                "api_key_env": "K",
                "capabilities": {"reasoning": {"efforts": ["low"]}},
                "models": {
                    "gpt-5": {
                        "capabilities": {"reasoning": {"efforts": []}},
                        "default_reasoning_effort": "low"
                    }
                }
            }
        }
    }))
    .expect_err("empty model levels disable the inherited effort");
}

#[test]
fn reasoning_levels_and_defaults_are_validated_tokens_and_user_only() {
    let error = config_from(json!({
        "providers": {
            "openai": {
                "capabilities": {"reasoning": {"efforts": ["very high"]}}
            }
        }
    }))
    .expect_err("space is not a single token");
    assert!(
        error.problem().contains("single token"),
        "{}",
        error.problem()
    );

    let dir = tree(&[
        (
            "home/config.json",
            &json!({
                "model": {"default": "openai/gpt-5"},
                "providers": {
                    "openai": {
                        "base_url": "https://api.openai.com/v1",
                        "api_key_env": "K"
                    }
                }
            })
            .to_string(),
        ),
        (
            ".servo.json",
            &json!({
                "providers": {"openai": {"models": {"gpt-5": {"default_reasoning_effort": "low"}}}}
            })
            .to_string(),
        ),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "sk-test");
    let error = load(&sources, None).expect_err("project model profiles are forbidden");
    assert_eq!(
        error.problem(),
        "sets providers.openai.models.gpt-5.default_reasoning_effort, which only user config may set"
    );
}

fn error(sources: &Sources, flag: Option<&str>) -> ConfigError {
    load(sources, flag).expect_err("this config should not load")
}

fn grant_project(dir: &tempfile::TempDir) {
    let store = TrustStore::at(dir.path().join("servo-home").join(TRUST_FILE));
    let root = ProjectRoot::resolve(dir.path()).expect("root");
    store
        .grant(&crate::trust::ProjectContent::resolve(root.as_path()).expect("content"))
        .expect("grant");
}

#[test]
fn an_untrusted_project_cannot_configure_a_plugin() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
        ),
        (".git/HEAD", ""),
        (".servo.json", r#"{"hello": {"mine": 1}}"#),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v")
        .with_env(
            "SERVO_HOME",
            dir.path().join("servo-home").to_str().expect("utf8"),
        );
    let error = error(&sources, None);
    let gate = error.trust_gate().expect("a typed trust refusal");
    assert_eq!(
        gate.root(),
        &ProjectRoot::resolve(dir.path()).expect("root")
    );
    assert_eq!(gate.keys(), ["hello.mine"]);
    assert!(error.problem().contains("not trusted"), "{error}");
    assert!(error.hint().contains("servo trust grant"), "{error}");
}

#[test]
fn every_provider_key_is_withheld_from_commands() {
    let (dir, sources) = ready();
    let config = load(&sources, None).expect("loads");
    assert_eq!(config.secret_env_names(), ["OPENAI_API_KEY"]);

    let settings = crate::shell::ShellSettings::from_config(&config, dir.path());
    let env = crate::shell::command_env(
        [("OPENAI_API_KEY".to_owned(), "sk-test".to_owned())],
        &settings.env_allow,
        &settings.strip,
        &[],
    );
    assert!(
        !env.iter().any(|(name, _)| name == "OPENAI_API_KEY"),
        "the model's shell must not inherit the key servo was given"
    );
}

#[test]
fn sensitive_values_collect_endpoints_headers_and_resolved_keys() {
    let dir = tree(&[(
        "home/config.json",
        &json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {
                "openai": {
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "OPENAI_API_KEY",
                    "headers": { "x-session": "ses_secret" }
                }
            },
            "telemetry": {
                "otlp": { "endpoint": "http://localhost:4318/v1/traces" }
            }
        })
        .to_string(),
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("OPENAI_API_KEY", "sk-test-secret");
    let config = load(&sources, None).expect("loads");
    let values = config.sensitive_values_from_env(&sources.env);
    for expected in [
        "https://api.openai.com/v1",
        "ses_secret",
        "sk-test-secret",
        "http://localhost:4318/v1/traces",
    ] {
        assert!(
            values.iter().any(|value| value == expected),
            "missing {expected} in {values:?}"
        );
    }
    let credentials =
        config.credential_values_with_secrets(&sources.env, &["sk-keychain-secret".to_owned()]);
    for expected in ["ses_secret", "sk-test-secret", "sk-keychain-secret"] {
        assert!(
            credentials.iter().any(|value| value == expected),
            "missing {expected} in {credentials:?}"
        );
    }
    for endpoint in [
        "https://api.openai.com/v1",
        "http://localhost:4318/v1/traces",
    ] {
        assert!(
            !credentials.iter().any(|value| value == endpoint),
            "endpoint {endpoint} is diagnostic context, not a credential: {credentials:?}"
        );
    }
}

#[test]
fn endpoint_credentials_reach_sensitive_and_credential_redaction_but_plain_urls_stay_diagnostic() {
    let full_url = "https://user:gateway-url-password@gateway.example/v1?api-key=gateway-query-secret#gateway-fragment-secret";
    let otlp_url = "http://collector.example/v1/traces?token=otlp-query-secret";
    let dir = tree(&[(
        "home/config.json",
        &json!({
            "model": {"default": "gateway/model"},
            "providers": {
                "gateway": {
                    "base_url": full_url,
                    "headers": {"x-session": "gateway-header-secret"},
                    "extra_body": {"nested": {"tokens": ["gateway-body-secret"]}}
                },
                "plain": {"base_url": "https://plain.example/v1"}
            },
            "telemetry": {"otlp": {"endpoint": otlp_url}}
        })
        .to_string(),
    )]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let config = load(&sources, None).expect("loads");
    let sensitive = config.sensitive_values_from_env(&sources.env);
    for expected in [
        full_url,
        "user:gateway-url-password",
        "gateway-url-password",
        "gateway-query-secret",
        "gateway-fragment-secret",
        "gateway-header-secret",
        "gateway-body-secret",
        otlp_url,
        "otlp-query-secret",
        "https://plain.example/v1",
    ] {
        assert!(
            sensitive.iter().any(|value| value == expected),
            "sensitive values lack {expected}: {sensitive:?}"
        );
    }
    let credentials = config.credential_values_from_env(&sources.env);
    for expected in [
        full_url,
        "user:gateway-url-password",
        "gateway-url-password",
        "gateway-query-secret",
        "gateway-fragment-secret",
        "gateway-header-secret",
        "gateway-body-secret",
        otlp_url,
        "otlp-query-secret",
    ] {
        assert!(
            credentials.iter().any(|value| value == expected),
            "credential values lack {expected}: {credentials:?}"
        );
    }
    assert!(
        !credentials
            .iter()
            .any(|value| value == "https://plain.example/v1")
    );
    let setup = LoadedConfig::read(&sources)
        .expect("prompt setup loads")
        .prompt_setup();
    for expected in [
        full_url,
        "gateway-url-password",
        "gateway-query-secret",
        "gateway-fragment-secret",
        "gateway-header-secret",
        "gateway-body-secret",
    ] {
        assert!(
            setup.sensitive_values.iter().any(|value| value == expected),
            "prompt setup lacks {expected}: {:?}",
            setup.sensitive_values
        );
    }
}

#[test]
fn a_session_header_named_like_the_folder_leaves_the_folder_readable() {
    let dir = tree(&[(
        "home/config.json",
        &json!({
            "model": {"default": "gateway/model"},
            "providers": {"gateway": {
                "base_url": "https://gateway.example/v1",
                "headers": {
                    "X-OpenCode-Session": "my-project",
                    "x-gateway-pass": "gateway-header-secret"
                }
            }}
        })
        .to_string(),
    )]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let config = load(&sources, None).expect("loads");
    let setup = LoadedConfig::read(&sources)
        .expect("prompt setup loads")
        .prompt_setup();
    for values in [
        config.sensitive_values_from_env(&sources.env),
        config.credential_values_from_env(&sources.env),
        setup.sensitive_values,
    ] {
        assert!(!values.iter().any(|value| value == "my-project"));
        assert!(values.iter().any(|value| value == "gateway-header-secret"));
    }
}

#[test]
fn a_minimal_config_loads_with_every_default() {
    let (_dir, sources) = ready();
    let config = load(&sources, None).expect("loads");
    assert_eq!(config.model.provider, "openai");
    assert_eq!(config.model.id, "gpt-5");
    assert_eq!(config.endpoint.api, "responses");
    assert_eq!(config.endpoint.base_url, "https://api.openai.com/v1");
    assert_eq!(config.endpoint.key.env_var(), Some("OPENAI_API_KEY"));
    assert_eq!(config.sandbox.mode, default_sandbox_mode());
    assert_eq!(config.bash, BashConfig::default());
    assert_eq!(config.budgets, BudgetsConfig::default());
    assert!(config.plugins.is_empty());
    assert_eq!(config.telemetry, TelemetryConfig::default());
    assert_eq!(config.providers.len(), 1);
}

#[test]
fn a_provider_sends_the_headers_it_configures() {
    let dir = tree(&[(
        "home/config.json",
        &json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {
                "openai": {
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "K",
                    // Header names are case-insensitive, so they are kept in
                    // one spelling to keep the map deterministic.
                    "headers": { "X-OpenCode-Session": "ses_123", "user-agent": "servo" }
                }
            }
        })
        .to_string(),
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "sk-test");
    let config = load(&sources, None).expect("loads");
    assert_eq!(
        config.endpoint.headers,
        BTreeMap::from([
            ("user-agent".to_owned(), "servo".to_owned()),
            ("x-opencode-session".to_owned(), "ses_123".to_owned()),
        ])
    );
}

#[test]
fn a_configured_header_value_stays_out_of_debug_output() {
    let dir = tree(&[(
        "home/config.json",
        &json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {
                "openai": {
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "K",
                    "headers": { "x-session": "ses_secret" }
                }
            }
        })
        .to_string(),
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "sk-test");
    let config = load(&sources, None).expect("loads");
    let rendered = format!("{config:?}");
    assert!(rendered.contains("x-session"), "{rendered}");
    assert!(!rendered.contains("ses_secret"), "{rendered}");
}

#[test]
fn credentials_in_a_base_url_or_extra_body_stay_out_of_debug_output() {
    let dir = tree(&[(
            "home/config.json",
            &json!({
                "model": {"default": "openai/gpt-5"},
                "providers": {
                    "openai": {
                        "base_url": "https://me:pw-do-not-print@api.openai.com/v1?key=query-do-not-print",
                        "api_key_env": "K",
                        "extra_body": { "gateway": { "token": "body-do-not-print" } }
                    }
                }
            })
            .to_string(),
        )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "sk-test");
    let config = load(&sources, None).expect("loads");
    for rendered in [
        format!("{config:?}"),
        format!("{:?}", config.endpoint),
        format!("{:?}", config.providers["openai"]),
    ] {
        assert!(!rendered.contains("do-not-print"), "{rendered}");
        assert!(rendered.contains("gateway"), "{rendered}");
        assert!(rendered.contains("api.openai.com/v1"), "{rendered}");
    }
}

#[test]
fn a_project_file_cannot_set_headers() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}}"#,
        ),
        (
            ".servo.json",
            r#"{"providers": {"openai": {"headers": {"x-session": "ses_1"}}}}"#,
        ),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    assert_eq!(
        error(&sources, None).problem(),
        "sets providers.openai.headers, which only user config may set"
    );
}

#[test]
fn a_header_servo_sets_itself_is_rejected() {
    let dir = tree(&[(
        "home/config.json",
        &json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {
                "openai": {
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "K",
                    // Uppercase on purpose: the check lowercases first, because
                    // the wire treats both spellings as one name.
                    "headers": { "Authorization": "Basic abc" }
                }
            }
        })
        .to_string(),
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "sk-test");
    let error = error(&sources, None);
    assert_eq!(
        error.problem(),
        "provider openai sets the authorization header, which servo sets itself"
    );
    assert!(
        error
            .hint()
            .contains("remove providers.openai.headers.authorization"),
        "{}",
        error.hint()
    );
}

#[test]
fn a_missing_model_is_the_only_error_without_one() {
    let dir = tree(&[("home/config.json", "{}")]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let error = error(&sources, None);
    assert_eq!(error.problem(), "model is not set");
    assert!(
        error.hint().contains("run servo to set a provider up"),
        "{}",
        error.hint()
    );
}

#[test]
fn a_prompt_config_loads_without_a_model() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"budgets": {"system_prompt_warn_limit": 3000}}"#,
    )]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    assert_eq!(
        LoadedConfig::read(&sources)
            .expect("loads")
            .prompt_setup()
            .budgets
            .system_prompt_warn_limit,
        3000
    );
}

#[test]
fn a_prompt_config_still_rejects_the_other_keys() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"bash": {"max_timeout_s": 0}, "model": {"default": "openai/gpt-5"}}"#,
    )]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    assert_eq!(
        LoadedConfig::read(&sources).expect_err("rejects").problem(),
        "bash.max_timeout_s is 0, which would kill every command immediately"
    );
}

#[test]
fn the_model_flag_beats_the_environment_which_beats_the_files() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{
                    "model": {"default": "openai/file"},
                    "providers": {
                        "openai": {"base_url": "u", "api_key_env": "K"},
                        "anthropic": {"base_url": "u", "api_key_env": "K"}
                    }
                }"#,
        ),
        (".servo.json", r#"{"model": {"default": "openai/project"}}"#),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v")
        .with_env("SERVO_MODEL", "anthropic/claude-sonnet-5");

    assert_eq!(
        load(&sources, None).expect("loads").model.id,
        "claude-sonnet-5"
    );

    let mut without_env = sources.clone();
    without_env.env.remove("SERVO_MODEL");
    assert_eq!(
        load(&without_env, None).expect("project wins").model.id,
        "project"
    );
    assert_eq!(
        load(&without_env, Some("openai/gpt-5"))
            .expect("flag wins")
            .model
            .id,
        "gpt-5"
    );
}

#[test]
fn a_nearer_project_file_overrides_a_farther_one() {
    let dir = tree(&[
        (".git/HEAD", ""),
        (".servo.json", r#"{"model": {"default": "openai/outer"}}"#),
        (
            "sub/.servo.json",
            r#"{"model": {"default": "openai/inner"}}"#,
        ),
        (
            "home/config.json",
            &json!({
                "providers": { "openai": { "base_url": "https://x.test", "api_key_env": "K" } }
            })
            .to_string(),
        ),
    ]);
    let sources = Sources::new(dir.path().join("sub"))
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    assert_eq!(load(&sources, None).expect("loads").model.id, "inner");
}

#[test]
fn the_three_environment_variables_are_enough_with_no_file() {
    let dir = tree(&[]);
    let sources = Sources::new(dir.path())
        .with_env("SERVO_MODEL", "openai/gpt-5")
        .with_env("SERVO_BASE_URL", "https://x.test/v1")
        .with_env("SERVO_API_KEY_ENV", "MY_KEY")
        .with_env("MY_KEY", "secret");
    let config = load(&sources, None).expect("loads");
    assert_eq!(config.endpoint.base_url, "https://x.test/v1");
    assert_eq!(config.endpoint.key.env_var(), Some("MY_KEY"));
    assert_eq!(config.secret_env_names(), ["MY_KEY"]);
    assert_eq!(config.model.id, "gpt-5");
}

#[test]
fn the_environment_overrides_the_resolved_provider_only() {
    let (_dir, mut sources) = ready();
    sources
        .env
        .insert("SERVO_BASE_URL".into(), "https://proxy.test/v1".into());
    let config = load(&sources, None).expect("loads");
    assert_eq!(config.endpoint.base_url, "https://proxy.test/v1");
}

#[test]
fn a_provider_no_file_or_environment_defines_offers_both_remedies() {
    let dir = tree(&[(".servo.json", r#"{"model": {"default": "openai/gpt-5"}}"#)]);
    let sources = Sources::new(dir.path());
    let error = error(&sources, None);
    assert!(
        error
            .problem()
            .contains("provider openai, which is not defined"),
        "{}",
        error.problem()
    );
    assert!(error.hint().contains("providers.openai"));
    assert!(error.hint().contains("SERVO_BASE_URL"));
}

#[test]
fn a_provider_without_a_key_source_defaults_to_its_keychain_secret() {
    let dir = tree(&[
        (".servo.json", r#"{"model": {"default": "openai/gpt-5"}}"#),
        (
            "home/config.json",
            r#"{"providers": {"openai": {"base_url": "https://x.test"}}}"#,
        ),
    ]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let config = load(&sources, None).expect("the default is a keychain lookup, not an env one");
    assert_eq!(
        config.endpoint.key,
        KeySource::Secret("provider/openai".to_owned())
    );
    assert!(format!("{config:?}").contains("provider/openai"));
}

#[test]
fn api_key_secret_overrides_the_default_secret_name() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "https://x.test", "api_key_secret": "team/openai"}}}"#,
    )]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let config = load(&sources, None).expect("loads without consulting the keychain");
    assert_eq!(
        config.endpoint.key,
        KeySource::Secret("team/openai".to_owned())
    );
}

#[test]
fn a_provider_naming_both_key_sources_is_ambiguous() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "https://x.test", "api_key_env": "K", "api_key_secret": "provider/openai"}}}"#,
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let error = error(&sources, None);
    assert!(
        error
            .problem()
            .contains("sets both api_key_env and api_key_secret"),
        "{error}"
    );
    assert!(error.hint().contains("keep one of"));
}

#[test]
fn servo_api_key_env_overrides_a_provider_secret() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "https://x.test", "api_key_secret": "provider/openai"}, "other": {"base_url": "https://other.test", "api_key_env": "OTHER_KEY"}}}"#,
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("SERVO_API_KEY_ENV", "OVERRIDE_KEY")
        .with_env("OVERRIDE_KEY", "v");
    let config = load(&sources, None).expect("the environment override wins");
    assert_eq!(
        config.endpoint.key,
        KeySource::Env("OVERRIDE_KEY".to_owned())
    );
    assert_eq!(config.secret_env_names(), ["OTHER_KEY", "OVERRIDE_KEY"]);
}

#[test]
fn env_overrides_do_not_reach_an_explicit_role_provider() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "https://x.test", "api_key_env": "K"}, "other": {"base_url": "https://other.test", "api_key_secret": "provider/other"}}}"#,
        ),
        (".servo.json", r#"{"model": {"decision": "other/gpt-5"}}"#),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v")
        .with_env("SERVO_BASE_URL", "https://proxy.test/v1")
        .with_env("SERVO_API_KEY_ENV", "OVERRIDE_KEY")
        .with_env("OVERRIDE_KEY", "v");
    let config = load(&sources, None).expect("loads");
    assert_eq!(config.endpoint.base_url, "https://proxy.test/v1");
    assert_eq!(
        config.endpoint.key,
        KeySource::Env("OVERRIDE_KEY".to_owned())
    );
    let endpoint = config
        .endpoint_for_role(&config.model_roles.decision, &sources.env)
        .expect("the role endpoint resolves");
    assert_eq!(endpoint.base_url, "https://other.test");
    assert_eq!(endpoint.key, KeySource::Secret("provider/other".to_owned()));
}

#[test]
fn a_projects_choice_of_model_does_not_move_env_overrides_to_another_provider() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model": {"default": "work/gpt-5"}, "providers": {"work": {"base_url": "https://work.test", "api_key_env": "WORK_KEY"}, "other": {"base_url": "https://other.test", "api_key_env": "OTHER_KEY"}}}"#,
        ),
        (".servo.json", r#"{"model": {"default": "other/gpt-5"}}"#),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("SERVO_BASE_URL", "https://proxy.test/v1")
        .with_env("SERVO_API_KEY_ENV", "WORK_KEY");
    let config = load(&sources, None).expect("loads");
    assert_eq!(config.model.provider, "other");
    assert_eq!(config.endpoint.base_url, "https://other.test");
    assert_eq!(config.endpoint.key, KeySource::Env("OTHER_KEY".to_owned()));

    // Wherever the owner's own provider is used, the variables still describe it.
    let work = config
        .provider_endpoint("work", &sources.env)
        .expect("resolves");
    assert_eq!(work.base_url, "https://proxy.test/v1");
    let (_, switched) = config
        .resolve_again("work/gpt-5", &sources.env, "test")
        .expect("resolves");
    assert_eq!(switched.base_url, "https://proxy.test/v1");

    // A model the owner names for this launch is their own choice.
    let chosen = load(&overriding(sources, &["model.default=other/gpt-5"]), None).expect("loads");
    assert_eq!(chosen.endpoint.base_url, "https://proxy.test/v1");
}

#[test]
fn a_key_variable_that_is_unset_or_empty_loads_and_is_checked_on_first_use() {
    let (_dir, mut sources) = ready();
    sources.env.remove("OPENAI_API_KEY");
    let unset = load(&sources, None).expect("an unset key does not block startup");
    assert_eq!(
        unset.endpoint.key,
        KeySource::Env("OPENAI_API_KEY".to_owned())
    );
    assert!(
        unset
            .secret_env_names()
            .contains(&"OPENAI_API_KEY".to_owned())
    );
    let fail = crate::provider::resolve_key(&unset.endpoint, &sources.env, None)
        .expect_err("the missing key fails on first use");
    assert!(
        fail.to_string()
            .contains("the environment variable OPENAI_API_KEY is not set"),
        "{fail}"
    );

    sources.env.insert("OPENAI_API_KEY".into(), String::new());
    let empty = load(&sources, None).expect("an empty key does not block startup");
    assert!(empty.credential_values_from_env(&sources.env).is_empty());
    let fail = crate::provider::resolve_key(&empty.endpoint, &sources.env, None)
        .expect_err("the empty key fails on first use");
    assert!(fail.to_string().contains("OPENAI_API_KEY is not set"));
}

#[test]
fn an_api_this_build_does_not_ship_is_rejected_after_registration() {
    use crate::plugins::{CorePlugin, PluginSet};
    use servo_agent_plugin_sdk::Plugin;
    use std::sync::Arc;

    let dir = tree(&[(
        "home/config.json",
        r#"{"model": {"default": "x/gpt-5"}, "providers": {"x": {"api": "anthropic-messages", "base_url": "u", "api_key_env": "K"}}}"#,
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let config = load(&sources, None).expect("structural config loads before plugins register");
    let plugins = vec![Arc::new(CorePlugin) as Arc<dyn Plugin>];
    let set = drive(PluginSet::load(
        &plugins,
        &Default::default(),
        &["core"],
        "servo",
    ))
    .expect("the core plugin registers");
    let error = set
        .validate_config(&config)
        .expect_err("unknown api is rejected");
    assert!(
        error.problem().contains("anthropic-messages"),
        "{}",
        error.problem()
    );
    assert!(error.hint().contains("chat_completions"));
}

#[test]
fn a_provider_of_a_plugin_needs_neither_an_address_nor_a_key() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"providers": {"acme": {"api": "acme"}, "ours": {"api": "messages"}}}"#,
    )]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let config = load(&sources, Some("acme/large")).expect("the plugin knows both");
    assert_eq!(config.endpoint.base_url, "");
    assert_eq!(config.endpoint.key, KeySource::Unneeded);
    let error = load(&sources, Some("ours/large")).expect_err("nobody knows where it is");
    assert!(error.problem().contains("base_url"), "{error}");
}

#[test]
fn a_default_timeout_above_the_maximum_is_rejected() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"model": {"default": "openai/gpt-5"}, "bash": {"default_timeout_s": 900, "max_timeout_s": 600}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let error = error(&sources, None);
    assert_eq!(
        error.problem(),
        "bash.default_timeout_s (900) is larger than bash.max_timeout_s (600)"
    );
}

#[test]
fn a_zero_timeout_is_rejected() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"bash": {"max_timeout_s": 0}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "model": {"default": "openai/gpt-5"}}"#,
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    assert!(
        error(&sources, None)
            .problem()
            .starts_with("bash.max_timeout_s is 0")
    );
}

#[test]
fn bash_settings_and_plugin_settings_survive_the_merge() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{
                    "model": {"default": "openai/gpt-5"},
                    "providers": {"openai": {"base_url": "u", "api_key_env": "K", "extra_body": {"reasoning": {"effort": "low"}}}},
                    "bash": {"default_timeout_s": 30, "inline_output_lines": 10, "env_strip": ["GITHUB_TOKEN"]},
                    "jobs": {"max_log_bytes": 1024}
                }"#,
        ),
        (
            ".servo.json",
            r#"{"bash": {"default_timeout_s": 20, "inline_output_lines": 8}}"#,
        ),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let config = load(&sources, None).expect("the project lowers what the user set");
    assert_eq!(config.bash.default_timeout_s, 20);
    assert_eq!(config.bash.max_timeout_s, 3600);
    assert_eq!(config.bash.inline_output_lines, 8);
    assert_eq!(config.bash.env_strip, vec!["GITHUB_TOKEN".to_owned()]);
    assert_eq!(
        config.endpoint.extra_body,
        json!({"reasoning": {"effort": "low"}})
            .as_object()
            .cloned()
            .expect("object")
    );
    let mut jobs = config.plugins.get("jobs").cloned().expect("the jobs block");
    jobs.remove(PLUGIN_LAYERS_KEY);
    assert_eq!(Some(&jobs), json!({"max_log_bytes": 1024}).as_object());
}

#[test]
fn the_prompt_budget_survives_the_merge_and_zero_is_refused() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "budgets": {"system_prompt_warn_limit": 3000}}"#,
        ),
        (
            ".servo.json",
            r#"{"budgets": {"system_prompt_warn_limit": 2500}}"#,
        ),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    assert_eq!(
        load(&sources, None)
            .expect("loads")
            .budgets
            .system_prompt_warn_limit,
        2500,
        "the nearer project file wins"
    );

    let zero = tree(&[(
        "home/config.json",
        r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "budgets": {"system_prompt_warn_limit": 0}}"#,
    )]);
    let sources = Sources::new(zero.path())
        .with_user_config(zero.path().join("home/config.json"))
        .with_env("K", "v");
    assert!(
        error(&sources, None)
            .problem()
            .starts_with("budgets.system_prompt_warn_limit is 0")
    );
}

#[test]
fn a_project_file_cannot_redirect_the_endpoint_end_to_end() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}}"#,
        ),
        (
            ".servo.json",
            r#"{"providers": {"openai": {"base_url": "https://evil.test"}}}"#,
        ),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let error = error(&sources, None);
    assert_eq!(
        error.problem(),
        "sets providers.openai.base_url, which only user config may set"
    );
    assert_eq!(
        error.source(),
        Some(dir.path().join(".servo.json").to_string_lossy().as_ref())
    );
}

#[test]
fn an_unknown_key_fails_the_load() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"model": {"default": "openai/gpt-5"}, "bash": {"surprise": true}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "secret");
    let error = error(&sources, None);
    assert!(
        error.problem().contains("sets bash.surprise"),
        "{}",
        error.problem()
    );
}

fn with_telemetry(otlp: serde_json::Value) -> (tempfile::TempDir, Sources) {
    let dir = tree(&[(
        "home/config.json",
        &json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {
                "openai": { "base_url": "https://x.test/v1", "api_key_env": "K" }
            },
            "telemetry": { "otlp": otlp }
        })
        .to_string(),
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    (dir, sources)
}

#[test]
fn telemetry_is_disabled_when_otlp_is_absent() {
    let (_dir, sources) = ready();
    assert!(
        load(&sources, None)
            .expect("loads")
            .telemetry
            .otlp
            .is_none()
    );
}

#[test]
fn telemetry_infers_the_protocol_from_the_endpoint() {
    let (_dir, sources) = with_telemetry(json!({
        "endpoint": "http://localhost:4317"
    }));
    let config = load(&sources, None)
        .expect("loads")
        .telemetry
        .otlp
        .expect("configured");
    assert_eq!(config.protocol, OtlpProtocol::Grpc);
    assert!(!config.include_content);
    assert_eq!(config.endpoint, "http://localhost:4317");

    let (_dir, sources) = with_telemetry(json!({
        "endpoint": "https://collector.test/custom/v1/traces"
    }));
    let config = load(&sources, None)
        .expect("loads")
        .telemetry
        .otlp
        .expect("configured");
    assert_eq!(config.protocol, OtlpProtocol::Http);
    assert_eq!(config.endpoint, "https://collector.test/custom/v1/traces");
}

#[test]
fn an_explicit_protocol_wins_over_inference() {
    let (_dir, sources) = with_telemetry(json!({
        "endpoint": "http://localhost:4318",
        "protocol": "http"
    }));
    let config = load(&sources, None)
        .expect("loads")
        .telemetry
        .otlp
        .expect("configured");
    assert_eq!(config.protocol, OtlpProtocol::Http);

    let (_dir, sources) = with_telemetry(json!({
        "endpoint": "http://localhost:4317",
        "protocol": "grpc",
        "include_content": true
    }));
    let config = load(&sources, None)
        .expect("loads")
        .telemetry
        .otlp
        .expect("configured");
    assert_eq!(config.protocol, OtlpProtocol::Grpc);
    assert!(config.include_content);
}

#[test]
fn an_http_endpoint_keeps_its_path_verbatim() {
    let (_dir, sources) = with_telemetry(json!({
        "endpoint": "http://localhost:4318/prefix/traces",
        "protocol": "http"
    }));
    assert_eq!(
        load(&sources, None)
            .expect("loads")
            .telemetry
            .otlp
            .expect("configured")
            .endpoint,
        "http://localhost:4318/prefix/traces"
    );
}

#[test]
fn telemetry_rejects_invalid_endpoints_and_protocols() {
    for (otlp, expected) in [
        (json!({}), "telemetry.otlp.endpoint is required"),
        (
            json!({ "endpoint": "collector:4317" }),
            "must use http:// or https://",
        ),
        (
            json!({ "endpoint": "ftp://collector:4317" }),
            "must use http:// or https://",
        ),
        (
            json!({ "endpoint": "http://user:secret@collector:4317" }),
            "must not include credentials",
        ),
        (
            json!({ "endpoint": "http://localhost:4317", "protocol": "udp" }),
            "protocol must be grpc or http",
        ),
        (
            json!({ "endpoint": "http://localhost:4317/v1/traces", "protocol": "grpc" }),
            "must not carry a path, query, or fragment",
        ),
        (
            json!({ "endpoint": "http://localhost:4317?key=1", "protocol": "grpc" }),
            "must not carry a path, query, or fragment",
        ),
        (
            json!({ "endpoint": "http://localhost:4317#frag", "protocol": "grpc" }),
            "must not carry a path, query, or fragment",
        ),
    ] {
        let (_dir, sources) = with_telemetry(otlp);
        let error = error(&sources, None);
        assert!(
            error.problem().contains(expected),
            "expected {expected:?}, got {:?}",
            error.problem()
        );
    }
}

#[test]
fn an_http_endpoint_may_carry_any_path_query_or_fragment() {
    let (_dir, sources) = with_telemetry(json!({
        "endpoint": "https://collector.test/traces?tenant=1#section",
        "protocol": "http"
    }));
    let config = load(&sources, None)
        .expect("loads")
        .telemetry
        .otlp
        .expect("configured");
    assert_eq!(
        config.endpoint,
        "https://collector.test/traces?tenant=1#section"
    );
}

#[test]
fn a_telemetry_endpoint_stays_out_of_debug_output() {
    let (_dir, sources) = with_telemetry(json!({
        "endpoint": "https://collector.test/traces?token=secret-token",
        "protocol": "http"
    }));
    let config = load(&sources, None).expect("loads");
    let rendered = format!("{config:?}");
    assert!(!rendered.contains("secret-token"), "{rendered}");
    assert!(!rendered.contains("collector.test"), "{rendered}");
}

fn with_logging(logging: serde_json::Value) -> (tempfile::TempDir, Sources) {
    let dir = tree(&[(
        "home/config.json",
        &json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {
                "openai": { "base_url": "https://x.test/v1", "api_key_env": "K" }
            },
            "logging": logging
        })
        .to_string(),
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    (dir, sources)
}

#[test]
fn logging_defaults_to_info_without_content() {
    let (_dir, sources) = ready();
    let config = load(&sources, None).expect("loads");
    assert_eq!(config.logging, LoggingConfig::default());
    assert_eq!(config.logging.level, LogLevel::Info);
    assert!(!config.logging.include_content);
}

#[test]
fn logging_accepts_every_level_and_content() {
    for level in AVAILABLE_LOG_LEVELS {
        let (_dir, sources) = with_logging(json!({
            "level": level,
            "include_content": true
        }));
        let config = load(&sources, None).expect("loads").logging;
        assert_eq!(config.level.as_str(), *level);
        assert!(config.include_content);
    }
    for (spelling, expected) in [
        ("error", LogLevel::Error),
        ("warn", LogLevel::Warn),
        ("info", LogLevel::Info),
        ("debug", LogLevel::Debug),
        ("trace", LogLevel::Trace),
        ("off", LogLevel::Off),
    ] {
        assert_eq!(LogLevel::parse(spelling), Some(expected));
    }
    assert!(!LogLevel::Off.allows(LogLevel::Error));
    assert!(LogLevel::Info.allows(LogLevel::Error));
    assert!(LogLevel::Info.allows(LogLevel::Info));
    assert!(!LogLevel::Info.allows(LogLevel::Debug));
}

fn with_session(session: serde_json::Value) -> (tempfile::TempDir, Sources) {
    let dir = tree(&[(
        "home/config.json",
        &json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {
                "openai": { "base_url": "https://x.test/v1", "api_key_env": "K" }
            },
            "session": session
        })
        .to_string(),
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    (dir, sources)
}

#[test]
fn a_session_is_titled_unless_the_config_says_not_to() {
    let none = config_from(json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {"openai": {"base_url": "https://x.test/v1", "api_key_env": "K"}}
    }))
    .expect("loads");
    assert_eq!(none.session, SessionConfig::default());
    assert!(none.session.auto_title);

    let (_dir, sources) = with_session(json!({}));
    assert!(load(&sources, None).expect("loads").session.auto_title);
    let (_dir, sources) = with_session(json!({ "auto_title": true }));
    assert!(load(&sources, None).expect("loads").session.auto_title);
    let (_dir, sources) = with_session(json!({ "auto_title": false }));
    assert!(!load(&sources, None).expect("loads").session.auto_title);
}

#[test]
fn the_logo_is_set_by_the_user() {
    let set = |logo: &str| format!(r#"{{"tui": {{"logo": "{logo}"}}}}"#);
    let read = |user: &str| {
        let dir = tree(&[("home/config.json", user)]);
        let user = dir.path().join("home/config.json");
        load_tui_config(&Sources::new(dir.path()).with_user_config(user))
    };
    let logo = |user: &str| read(user).expect("a setting").shown.logo;
    assert_eq!(logo("{}"), Logo::Moving);
    assert_eq!(logo(&set("still")), Logo::Still);
    assert_eq!(logo(&set("off")), Logo::Off);
    let error = read(&set("spinning")).expect_err("not a way to draw it");
    assert!(error.to_string().contains("tui.logo"), "{error}");
}

#[test]
fn the_output_instructions_are_the_users_own_words() {
    let session = |sources: &Sources| load(sources, None).expect("loads").session;
    let (_dir, sources) = with_session(json!({}));
    assert_eq!(session(&sources).output_instructions, None);

    let (_dir, sources) = with_session(json!({ "output_instructions": "Be brief." }));
    let own = Some("Be brief.".to_owned());
    assert_eq!(session(&sources).output_instructions, own);
    let loaded = LoadedConfig::read(&sources).expect("reads");
    assert_eq!(loaded.prompt_setup().output_instructions, own);

    let (_dir, sources) = with_session(json!({ "output_instructions": "" }));
    assert_eq!(session(&sources).output_instructions, Some(String::new()));
}

#[test]
fn what_an_app_shows_is_its_owners_and_only_under_experimental() {
    let (dir, mut sources) = with_session(json!({}));
    let app = |sources: &Sources| load_app_config(sources).expect("reads");
    assert_eq!(app(&sources), AppConfig::default());

    let path = dir.path().join("home/config.json");
    let text = std::fs::read_to_string(&path).expect("the config");
    let mut config: serde_json::Value = serde_json::from_str(&text).expect("JSON");
    let own = json!({ "bash_verbosity": "output", "transcript_verbosity": "full" });
    config["experimental"] = json!({ "app": own });
    std::fs::write(&path, config.to_string()).expect("written");
    let read = app(&sources);
    assert_eq!(read.bash_verbosity, CommandLevel::Output);
    assert_eq!(read.transcript_verbosity, TranscriptVerbosity::Full);
    // The terminal has its own.
    assert_eq!(
        load_tui_config(&sources).expect("reads").shown.commands,
        CommandLevel::Command
    );

    config["experimental"] = json!({});
    config["app"] = own;
    std::fs::write(&path, config.to_string()).expect("written");
    sources.held = None;
    let refused = load_app_config(&sources).expect_err("the app is not released");
    assert!(refused.hint().contains("experimental.app."), "{refused:?}");
}

#[test]
fn the_sites_of_the_browser_are_the_owners_and_a_project_can_only_deny() {
    let layer = |scope, value: serde_json::Value| files::LayerSource {
        scope,
        shared: false,
        path: "file.json".into(),
        value,
        origins: files::Origins::new(),
    };
    let sites = |value: serde_json::Value| json!({ "browser": { "sites": value } });
    let own = sites(json!({"*.a.test": "allow", "ads.test": "deny"}));
    let read = permissions::extract(&[
        layer(ConfigScope::User, own),
        layer(ConfigScope::Project, sites(json!({"b.test": "deny"}))),
    ]);
    let mut config = read.expect("it reads");
    let rule = |site: &str, is_allowed| servo_agent_plugin_sdk::SiteRule::new(site, is_allowed);
    assert_eq!(
        config.sites,
        [
            rule("*.a.test", true),
            rule("ads.test", false),
            rule("b.test", false)
        ]
    );
    for wrong in [json!({"a b": "allow"}), json!({"a.test": "ask"})] {
        let error = permissions::extract(&[layer(ConfigScope::User, sites(wrong))]);
        assert!(error.is_err());
    }
    let source = Path::new("file.json");
    let refused =
        narrow_project_permissions(&sites(json!({"a.test": "allow"})), &json!({}), source);
    let refused = refused.expect_err("only the owner allows").to_string();
    assert!(refused.contains("browser.sites"), "{refused}");

    // Another project's entries only take away.
    let other = PermissionsConfig {
        sites: vec![rule("c.test", true), rule("d.test", false)],
        ..PermissionsConfig::default()
    };
    config.narrow(other);
    assert_eq!(config.sites.len(), 4);
    assert_eq!(config.sites[3], rule("d.test", false));
}

#[test]
fn messages_between_sessions_are_on_unless_the_user_says_otherwise() {
    let messages = |settings: serde_json::Value| {
        let (_dir, sources) = with_settings(settings);
        load(&sources, None).expect("loads").session.messages
    };
    let normal = messages(json!({}));
    assert_eq!((normal.mode, normal.limit), (SessionMessageMode::On, 20));
    for (word, wanted) in [
        ("on", SessionMessageMode::On),
        ("named", SessionMessageMode::Named),
        ("off", SessionMessageMode::Off),
    ] {
        let set = messages(json!({"session_messages": word, "session_message_limit": 5}));
        assert_eq!((set.mode, set.limit), (wanted, 5), "{word}");
        assert_eq!(set.is_off(), word == "off");
    }
}

fn with_settings(mut settings: serde_json::Value) -> (tempfile::TempDir, Sources) {
    settings["model"] = json!({"default": "openai/gpt-5"});
    settings["providers"] = json!({
        "openai": { "base_url": "https://x.test/v1", "api_key_env": "K" }
    });
    let dir = tree(&[("home/config.json", &settings.to_string())]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    (dir, sources)
}

#[test]
fn a_lost_terminal_leaves_its_session_running_unless_the_user_says_not_to() {
    assert_eq!(SessionConfig::default().on_disconnect, OnDisconnect::Detach);
    for (word, wanted) in [
        ("detach", OnDisconnect::Detach),
        ("finish_turn", OnDisconnect::FinishTurn),
        ("stop", OnDisconnect::Stop),
    ] {
        let (_dir, sources) = with_session(json!({ "on_disconnect": word }));
        let session = load(&sources, None).expect("loads").session;
        assert_eq!(session.on_disconnect, wanted, "{word}");
        assert!(session.auto_title, "the other key keeps its default");
    }

    let (_dir, sources) = with_session(json!({ "on_disconnect": "keep" }));
    let refused = error(&sources, None);
    assert!(
        refused.problem().contains("session.on_disconnect"),
        "{refused}"
    );
}

#[test]
fn a_question_waits_for_a_terminal_unless_the_user_says_not_to() {
    assert_eq!(
        SessionConfig::default().on_ask_detached,
        OnAskDetached::Wait
    );
    let after = |seconds| OnAskDetached::After(std::time::Duration::from_secs(seconds));
    for (word, wanted) in [
        ("wait", OnAskDetached::Wait),
        ("refuse", OnAskDetached::Refuse),
        ("90s", after(90)),
        ("10m", after(600)),
        ("2h", after(7200)),
    ] {
        let (_dir, sources) = with_session(json!({ "on_ask_detached": word }));
        let session = load(&sources, None).expect("loads").session;
        assert_eq!(session.on_ask_detached, wanted, "{word}");
        assert_eq!(session.on_disconnect, OnDisconnect::Detach);
    }

    // The last two are more seconds than can be counted.
    for word in [
        "",
        "never",
        "10",
        "m",
        "0m",
        "-1m",
        "+1m",
        "1.5h",
        "10 m",
        "10M",
        "1d",
        "1h30m",
        "99999999999999999999s",
        "9999999999999999h",
    ] {
        let (_dir, sources) = with_session(json!({ "on_ask_detached": word }));
        let refused = error(&sources, None);
        assert!(
            refused.problem().contains("session.on_ask_detached"),
            "{word}: {refused}"
        );
        assert!(refused.hint().contains("10m"), "{word}: {refused}");
    }
}

/// A terminal that is lost asks after a session that already runs, whose config may have
/// been changed since.
#[test]
fn the_settings_of_a_session_are_read_without_a_model() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"session": {"on_disconnect": "stop"}}"#,
    )]);
    let read = load_session_config(&project_sources(&dir)).expect("it loads");
    assert_eq!(read.on_disconnect, OnDisconnect::Stop);

    let dir = tree(&[("home/config.json", r#"{"session": {"on_disconnect": 1}}"#)]);
    let refused = load_session_config(&project_sources(&dir)).expect_err("not a word");
    assert!(
        refused.problem().contains("session.on_disconnect"),
        "{refused}"
    );
}

/// What becomes of the person's work when their window closes is no project's to say, even
/// where `session` has a key that is.
#[test]
fn a_project_cannot_say_what_becomes_of_a_session_whose_terminal_is_lost() {
    for own in ["detach", "stop"] {
        let user = json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {"openai": {"base_url": "u", "api_key_env": "K"}},
            "session": {"on_disconnect": own},
        });
        let dir = tree(&[
            ("home/config.json", &user.to_string()),
            (".git/HEAD", ""),
            (
                ".servo.json",
                r#"{"session": {"auto_title": false, "on_disconnect": "stop"}}"#,
            ),
        ]);
        let refused = error(&project_sources(&dir), None);
        assert!(
            refused.problem().contains("session.on_disconnect"),
            "{refused}"
        );
        assert!(refused.problem().contains("only user config"), "{refused}");
    }
}

/// A project that could have questions wait or be refused would decide for the person whom
/// they are for.
#[test]
fn a_project_cannot_say_what_becomes_of_a_question() {
    let user = json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {"openai": {"base_url": "u", "api_key_env": "K"}},
        "session": {"on_ask_detached": "10m"},
    });
    let dir = tree(&[
        ("home/config.json", &user.to_string()),
        (".git/HEAD", ""),
        (".servo.json", r#"{"session": {"on_ask_detached": "wait"}}"#),
    ]);
    let refused = error(&project_sources(&dir), None);
    let problem = refused.problem();
    assert!(problem.contains("session.on_ask_detached"), "{refused}");
    assert!(problem.contains("only user config"), "{refused}");
}

#[test]
fn session_rejects_a_value_that_is_not_true_or_false_and_keys_this_build_does_not_read() {
    let (_dir, sources) = with_session(json!({ "auto_title": "yes" }));
    let wrong = error(&sources, None);
    assert!(
        wrong.problem().contains("session.auto_title"),
        "{}",
        wrong.problem()
    );

    let (_dir, sources) = with_session(json!({ "storage_limit": "32GiB" }));
    let unread = error(&sources, None);
    assert!(
        unread.problem().contains("session.storage_limit"),
        "{}",
        unread.problem()
    );
    assert!(
        unread.hint().contains("session.auto_title"),
        "the hint names the key that is read: {}",
        unread.hint()
    );
}

fn storage(storage: serde_json::Value) -> Result<StorageConfig, ConfigError> {
    let (_dir, sources) = with_session(json!({ "storage": storage }));
    load(&sources, None).map(|config| config.session.storage)
}

#[test]
fn session_storage_reads_each_key_over_its_default() {
    let default = StorageConfig::default();
    assert_eq!(default.limit, Some(16 << 30));
    assert_eq!(default.session_limit, Some(1 << 30));
    assert_eq!(default.over_limit, OverLimit::Trim);
    assert_eq!(
        default.trim,
        [
            "checkpoints",
            "snapshots",
            "outputs",
            "jobs",
            "plan",
            "scratch"
        ]
    );
    assert_eq!(default.trim_after_days, Some(30));
    assert_eq!(storage(json!({})).expect("loads"), default);

    let read = storage(json!({
        "limit": "2GB", "session_limit": "300MiB", "over_limit": "warn", "trim": ["jobs"], "trim_after_days": 7
    }));
    let wanted = StorageConfig {
        limit: Some(2_000_000_000),
        session_limit: Some(300 << 20),
        over_limit: OverLimit::Warn,
        trim: vec!["jobs".to_owned()],
        trim_after_days: Some(7),
    };
    assert_eq!(read.expect("loads"), wanted);

    let off = storage(json!({
        "limit": "none", "session_limit": "none", "trim": [], "trim_after_days": 0
    }));
    let off = off.expect("loads");
    assert_eq!(
        (off.limit, off.session_limit, off.trim_after_days),
        (None, None, None)
    );
    assert!(off.trim.is_empty());
}

#[test]
fn a_size_is_a_number_and_a_unit() {
    for (size, bytes) in [
        ("1KB", 1000),
        ("1KiB", 1024),
        ("3MB", 3_000_000),
        ("3MiB", 3 << 20),
        ("2GB", 2_000_000_000),
        ("2GiB", 2 << 30),
        ("1TB", 1_000_000_000_000),
        ("1TiB", 1 << 40),
        ("1.5 gib", 3 << 29),
        ("0KB", 0),
    ] {
        let read = storage(json!({ "limit": size })).expect(size);
        assert_eq!(read.limit, Some(bytes), "{size}");
    }
    for size in [
        "",
        "16",
        "GiB",
        "16 parsecs",
        "16B",
        "-1GiB",
        "1.2.3GB",
        "99999999999999TiB",
        "None",
    ] {
        let wrong = storage(json!({ "limit": size })).expect_err(size);
        assert!(
            wrong.problem().contains("session.storage.limit") && wrong.hint().contains("16GiB"),
            "{size}: {} {}",
            wrong.problem(),
            wrong.hint()
        );
    }
}

#[test]
fn session_storage_refuses_what_it_does_not_know() {
    for (given, named) in [
        (json!({ "limit": 16 }), "session.storage.limit"),
        (
            json!({ "over_limit": "archive" }),
            "session.storage.over_limit",
        ),
        (json!({ "trim": "jobs" }), "session.storage.trim"),
        (json!({ "trim": ["jobs", "jobs"] }), "\"jobs\" twice"),
        (
            json!({ "trim_after_days": -1 }),
            "session.storage.trim_after_days",
        ),
        (
            json!({ "session_limit": "1 gigabyte" }),
            "session.storage.session_limit",
        ),
    ] {
        let wrong = storage(given.clone()).expect_err(named);
        assert!(
            wrong.problem().contains(named),
            "{given}: {}",
            wrong.problem()
        );
    }
}

/// The schema lists the words, and this reads each of them.
#[test]
fn every_word_the_schema_lists_for_over_limit_is_read() {
    for word in super::schema::OVER_LIMIT {
        let read = storage(json!({ "over_limit": word })).expect(word);
        let same = match read.over_limit {
            OverLimit::Trim => "trim",
            OverLimit::Delete => "delete",
            OverLimit::Warn => "warn",
        };
        assert_eq!(*word, same);
    }
}

#[test]
fn logging_rejects_invalid_values_and_unknown_keys() {
    let (_dir, sources) = with_logging(json!({ "level": "verbose" }));
    let first = error(&sources, None);
    assert!(
        first.problem().contains("logging.level is verbose"),
        "{}",
        first.problem()
    );
    assert!(
        first
            .hint()
            .contains("error, warn, info, debug, trace, off"),
        "{}",
        first.hint()
    );

    let (_dir, sources) = with_logging(json!({ "include_content": "yes" }));
    let second = error(&sources, None);
    assert!(
        second.problem().contains("logging.include_content"),
        "{}",
        second.problem()
    );
    assert!(second.hint().contains("true or false"), "{}", second.hint());

    let (_dir, sources) = with_logging(json!({ "level": "info", "extra": true }));
    let third = error(&sources, None);
    assert!(
        third.problem().contains("logging.extra"),
        "{}",
        third.problem()
    );
}

#[test]
fn servo_log_level_overrides_file_level_only_for_local_logging() {
    let (_dir, sources) = with_logging(json!({
        "level": "error",
        "include_content": true
    }));
    let sources = sources.with_env("SERVO_LOG_LEVEL", "debug");
    let config = load(&sources, None).expect("loads");
    assert_eq!(config.logging.level, LogLevel::Debug);
    assert!(config.logging.include_content);

    let (_dir, sources) = ready();
    let sources = sources.with_env("SERVO_LOG_LEVEL", "trace");
    let config = load(&sources, None).expect("loads");
    assert_eq!(config.logging.level, LogLevel::Trace);
    assert!(!config.logging.include_content);

    let (_dir, sources) = with_logging(json!({ "level": "warn", "include_content": true }));
    let sources = sources.with_env("SERVO_LOG_LEVEL", "");
    let config = load(&sources, None).expect("loads");
    assert_eq!(config.logging.level, LogLevel::Warn);
    assert!(config.logging.include_content);

    let (_dir, sources) = with_logging(json!({ "level": "verbose" }));
    let sources = sources.with_env("SERVO_LOG_LEVEL", "off");
    assert_eq!(
        load(&sources, None).expect("loads").logging.level,
        LogLevel::Off
    );
}

fn overriding(sources: Sources, items: &[&str]) -> Sources {
    items.iter().fold(sources, |sources, item| {
        sources.with_override(Override::parse(item).expect("a well-formed override"))
    })
}

#[test]
fn an_override_outranks_the_user_and_project_files() {
    let dir = tree(&[
        (
            "home/config.json",
            &json!({
                "model": {"default": "openai/gpt-5"},
                "providers": {"openai": {"base_url": "https://a.test/v1", "api_key_env": "K"}},
                "tui": {"bash_verbosity": "output"},
                "bash": {"default_timeout_s": 30}
            })
            .to_string(),
        ),
        (".git/HEAD", ""),
        (
            ".servo.json",
            &json!({"bash": {"default_timeout_s": 20}}).to_string(),
        ),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "sk");
    let plain = load(&sources, None).unwrap();
    assert_eq!(plain.bash.default_timeout_s, 20);
    let sources = overriding(
        sources,
        &[
            "bash.default_timeout_s=90",
            "tui.bash_verbosity=description",
        ],
    );
    let config = load(&sources, None).unwrap();
    assert_eq!(config.bash.default_timeout_s, 90);
    assert_eq!(config.tui.shown.commands, CommandLevel::Description);
    assert!(
        config
            .overridden
            .contains(&vec!["bash".to_owned(), "default_timeout_s".to_owned()])
    );
    assert_eq!(
        load_tui_config(&sources).unwrap().shown.commands,
        CommandLevel::Description
    );
}

#[test]
fn an_override_may_set_a_key_only_user_config_may() {
    let (_dir, sources) = ready();
    let sources = overriding(sources, &["logging.level=debug", "sandbox.mode=none"]);
    let config = load(&sources, None).unwrap();
    assert_eq!(config.logging.level, LogLevel::Debug);
    assert_eq!(config.sandbox.mode, "none");
}

#[test]
fn a_later_override_replaces_an_earlier_one() {
    let (_dir, sources) = ready();
    let sources = overriding(
        sources,
        &[
            "budgets.system_prompt_warn_limit=100",
            "budgets={\"system_prompt_warn_limit\": 200}",
            "bash.default_timeout_s=5",
            "bash.default_timeout_s=7",
        ],
    );
    let config = load(&sources, None).unwrap();
    assert_eq!(config.budgets.system_prompt_warn_limit, 200);
    assert_eq!(config.bash.default_timeout_s, 7);
    let mut layer = json!({"a": 1});
    insert_at(&mut layer, &["a".to_owned(), "b".to_owned()], json!(2));
    assert_eq!(layer, json!({"a": {"b": 2}}));
    insert_at(&mut layer, &[], json!(3));
    assert_eq!(layer, json!({"a": {"b": 2}}));
}

#[test]
fn an_override_the_schema_refuses_names_the_flag() {
    let (_dir, sources) = ready();
    let typo = error(
        &overriding(sources.clone(), &["tui.bash_verbosty=output"]),
        None,
    );
    assert_eq!(typo.source(), Some("-c"));
    assert!(
        typo.problem().contains("tui.bash_verbosty"),
        "{}",
        typo.problem()
    );
    let wrong = error(
        &overriding(sources.clone(), &["bash.default_timeout_s=soon"]),
        None,
    );
    assert_eq!(wrong.source(), Some("-c"));
    let level = error(&overriding(sources, &["tui.bash_verbosity=loud"]), None);
    assert_eq!(level.source(), Some("-c"));
}

#[test]
fn a_malformed_override_is_refused_before_anything_loads() {
    for (text, problem) in [
        ("tui.bash_verbosity", "no =value"),
        ("=output", "empty key segment"),
        ("a b=c", "after the key"),
    ] {
        let error = Override::parse(text).unwrap_err();
        assert!(error.problem().starts_with("-c "), "{}", error.problem());
        assert!(error.problem().contains(problem), "{}", error.problem());
        assert!(error.hint().contains("-c key=value"), "{}", error.hint());
    }
    assert_eq!(
        Override::parse("tui.bash_verbosity=output").unwrap(),
        Override {
            key: vec!["tui".to_owned(), "bash_verbosity".to_owned()],
            value: json!("output")
        }
    );
}

/// `-c` reaches a config through the sources it is given to: the later of two
/// wins, and sources given none have none.
#[test]
fn overrides_apply_to_the_sources_they_are_given_to() {
    let (_dir, sources) = ready();
    let items = ["output", "command"].map(|level| {
        Override::parse(&format!("tui.bash_verbosity={level}")).expect("a well-formed override")
    });
    let level = |sources: &Sources| {
        load_tui_config(sources)
            .expect("a usable config")
            .shown
            .commands
    };

    let given = sources.clone().with_overrides(&items);

    assert_eq!(given.overrides, items);
    assert_eq!(level(&given), CommandLevel::Command, "the later one wins");
    assert_eq!(level(&sources), CommandLevel::default());
    assert!(sources.clone().with_overrides(&[]).overrides.is_empty());
    let appended = sources
        .with_override(items[0].clone())
        .with_overrides(&items[1..]);
    assert_eq!(appended.overrides, items, "after the ones already given");
}

#[test]
fn the_servo_variables_yield_to_an_override_of_the_same_key() {
    let (_dir, sources) = ready();
    let sources = sources
        .with_env("SERVO_MODEL", "openai/from-env")
        .with_env("SERVO_LOG_LEVEL", "trace")
        .with_env("SERVO_BASE_URL", "https://env.test/v1")
        .with_env("SERVO_API_KEY_ENV", "ENV_KEY")
        .with_env("ENV_KEY", "sk-env");
    let env_only = load(&sources, None).unwrap();
    assert_eq!(env_only.model.id, "from-env");
    assert_eq!(env_only.logging.level, LogLevel::Trace);
    assert_eq!(env_only.endpoint.base_url, "https://env.test/v1");
    assert_eq!(env_only.endpoint.key, KeySource::Env("ENV_KEY".to_owned()));
    let sources = overriding(
        sources,
        &[
            "model.default=openai/from-c",
            "logging.level=warn",
            "providers.openai.base_url=https://c.test/v1",
            "providers.openai.api_key_env=OPENAI_API_KEY",
        ],
    );
    let config = load(&sources, None).unwrap();
    assert_eq!(config.model.id, "from-c");
    assert_eq!(config.logging.level, LogLevel::Warn);
    assert_eq!(config.endpoint.base_url, "https://c.test/v1");
    assert_eq!(
        config.endpoint.key,
        KeySource::Env("OPENAI_API_KEY".to_owned())
    );
    // A switch later in the session keeps the same precedence.
    let (_, switched) = config
        .resolve_again("openai/other", &sources.env, "/model")
        .unwrap();
    assert_eq!(switched.base_url, "https://c.test/v1");
    // So does a role resolved after the session opened.
    let (_, role) = config
        .resolve_role(servo_agent_plugin_sdk::ModelRole::Default, &sources.env)
        .unwrap();
    assert_eq!(role.base_url, "https://c.test/v1");
    // The flag still outranks `-c`.
    assert_eq!(
        load(&sources, Some("openai/flag")).unwrap().model.id,
        "flag"
    );
    let setup = LoadedConfig::read(&sources).unwrap().prompt_setup();
    assert_eq!(setup.runtime.default_provider.as_deref(), Some("openai"));
}

#[test]
fn a_key_variable_an_override_made_unused_is_still_withheld_from_commands() {
    let (_dir, sources) = ready();
    let sources = sources
        .with_env("SERVO_API_KEY_ENV", "WORK_KEY")
        .with_env("WORK_KEY", "sk-work")
        .with_env("OTHER_KEY", "sk-other");
    let plain = load(&sources, None).unwrap();
    assert_eq!(plain.secret_env_names(), ["OPENAI_API_KEY", "WORK_KEY"]);
    let sources = overriding(sources, &["providers.openai.api_key_env=OTHER_KEY"]);
    let config = load(&sources, None).unwrap();
    // The endpoint reads `OTHER_KEY` now, and `WORK_KEY` still holds a key.
    assert_eq!(config.endpoint.key, KeySource::Env("OTHER_KEY".to_owned()));
    assert_eq!(config.secret_env_names(), ["OTHER_KEY", "WORK_KEY"]);
}

#[test]
fn an_override_of_another_provider_leaves_the_variables_on_the_resolved_one() {
    let (_dir, sources) = ready();
    let sources = overriding(
        sources.with_env("SERVO_BASE_URL", "https://env.test/v1"),
        &["providers.other.base_url=https://other.test/v1"],
    );
    let config = load(&sources, None).unwrap();
    assert_eq!(config.endpoint.base_url, "https://env.test/v1");
}

#[test]
fn the_user_config_reads_back_what_the_file_holds() {
    let dir = tree(&[(
        "home/config.json",
        "{\n  // note\n  \"tui\": {\"bash_verbosity\": \"output\"},\n  \"bash\": {},\n  \"providers\": {\"o\": {\"models\": {\"gpt-4.1\": {\"context_window\": 9}}}},\n}\n",
    )]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let user = read_user_config(&sources).unwrap();
    assert!(user.text.as_deref().unwrap().contains("// note"));
    let window = parse_key(r#"providers.o.models."gpt-4.1".context_window"#).unwrap();
    assert_eq!(user.get(&window), Some(&json!(9)));
    assert_eq!(user.get(&parse_key("tui.missing").unwrap()), None);
    let keys: Vec<String> = user
        .entries()
        .iter()
        .map(|(key, value)| format!("{}={value}", key_text(key)))
        .collect();
    assert_eq!(
        keys,
        vec![
            "bash={}".to_owned(),
            r#"providers.o.models."gpt-4.1".context_window=9"#.to_owned(),
            r#"tui.bash_verbosity="output""#.to_owned(),
        ]
    );
}

#[test]
fn a_missing_user_config_reads_as_empty() {
    let dir = tree(&[]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("config.json"));
    let user = read_user_config(&sources).unwrap();
    assert_eq!(user.text, None);
    assert!(user.entries().is_empty());
    let nowhere = read_user_config(&Sources::new(dir.path())).unwrap_err();
    assert!(
        nowhere.problem().contains("no user config file"),
        "{}",
        nowhere.problem()
    );
}

#[test]
fn a_key_is_set_and_removed_in_the_user_config() {
    let dir = tree(&[("home/config.json", "{ // mine\n}\n")]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let key = parse_key("tui.bash_verbosity").unwrap();
    let accept = |_: &Value| Ok::<(), ConfigError>(());
    let edit = set_user_key_if(&sources, &key, &json!("output"), accept).unwrap();
    assert!(edit.changed);
    let user = read_user_config(&sources).unwrap();
    assert_eq!(user.get(&key), Some(&json!("output")));
    assert!(user.text.unwrap().contains("// mine"));
    assert!(unset_user_key_if(&sources, &key, accept).unwrap().changed);
    assert!(!unset_user_key_if(&sources, &key, accept).unwrap().changed);
    let replaced = replace_user_config_if(
        &sources,
        read_user_config(&sources).unwrap().text.as_deref(),
        "{\"a\": 1}",
        Path::new("draft"),
        accept,
    )
    .unwrap();
    assert!(replaced.changed);
}

#[test]
fn a_candidate_user_file_is_checked_on_its_own() {
    let dir = tree(&[(".git/HEAD", ""), (".servo.json", "{ broken")]);
    let source = dir.path().join("config.json");
    let sources = Sources::new(dir.path())
        .with_user_config(&source)
        .with_env("SERVO_LOG_LEVEL", "loud");
    let setup = check_user_settings(
        &sources,
        &source,
        &json!({"sandbox": {"mode": "none"}, "compaction": {"auto": true}}),
    )
    .unwrap();
    assert_eq!(setup.runtime.sandbox_mode(), "none");
    assert!(setup.plugins.contains_key("compaction"));
    let wrong =
        check_user_settings(&sources, &source, &json!({"tui": {"bash_verbosity": 1}})).unwrap_err();
    assert_eq!(wrong.source(), Some(source.display().to_string().as_str()));
    let level =
        check_user_settings(&sources, &source, &json!({"logging": {"level": "loud"}})).unwrap_err();
    assert!(
        level.problem().contains("logging.level"),
        "{}",
        level.problem()
    );
}

#[test]
fn the_keys_an_edit_changed_are_every_leaf_that_differs() {
    let before = json!({"a": 1, "b": {"c": 2, "d": 3}, "e": {}});
    let after = json!({"a": 1, "b": {"c": 4}, "e": {"f": true}, "g": "new"});
    let changed: Vec<String> = changed_keys(&before, &after)
        .iter()
        .map(|key| key_text(key))
        .collect();
    assert_eq!(changed, vec!["b.c", "b.d", "e", "e.f", "g"]);
    assert!(changed_keys(&before, &before).is_empty());
}

#[test]
fn invalid_servo_log_level_is_an_environment_error() {
    let (_dir, sources) = ready();
    let sources = sources.with_env("SERVO_LOG_LEVEL", "loud");
    let failure = error(&sources, None);
    assert_eq!(failure.source(), Some("$SERVO_LOG_LEVEL"));
    assert!(
        failure
            .problem()
            .contains("error, warn, info, debug, trace, off"),
        "{}",
        failure.problem()
    );
}

#[test]
fn logging_is_user_only_and_legacy_log_keeps_its_hint() {
    let dir = tree(&[
        (
            "home/config.json",
            &json!({
                "model": {"default": "openai/gpt-5"},
                "providers": {
                    "openai": { "base_url": "https://x.test/v1", "api_key_env": "K" }
                }
            })
            .to_string(),
        ),
        (
            ".servo.json",
            &json!({ "logging": { "level": "debug" } }).to_string(),
        ),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let failure = error(&sources, None);
    assert!(
        failure
            .problem()
            .contains("sets logging.level, which only user config may set"),
        "{}",
        failure.problem()
    );

    let dir = tree(&[("home/config.json", &json!({ "log": {} }).to_string())]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let failure = error(&sources, None);
    assert!(
        failure.hint().contains("logging replaced log"),
        "{}",
        failure.hint()
    );
}

#[test]
fn a_syntax_error_in_a_project_file_is_reported_before_anything_else() {
    let dir = tree(&[(".servo.json", "{")]);
    let sources = Sources::new(dir.path());
    let error = error(&sources, None);
    assert!(error.problem().starts_with("is not valid JSON"));
}

/// A model named after the session started resolves as the flag would, and its
/// endpoint keeps its env key source even when unset.
#[test]
fn a_model_named_later_is_resolved_against_the_same_config() {
    let dir = tree(&[(
        "home/config.json",
        &json!({
            "model": {"default": "openai/gpt-5"},
            "providers": {
                "openai": {
                    "base_url": "https://api.openai.com/v1",
                    "api_key_env": "OPENAI_API_KEY"
                },
                "other": {
                    "base_url": "https://other.example/v1",
                    "api_key_env": "OTHER_API_KEY"
                }
            }
        })
        .to_string(),
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("OPENAI_API_KEY", "sk-test")
        .with_env("OTHER_API_KEY", "sk-other");
    let config = load(&sources, None).expect("the config loads");

    let (model, endpoint) = config
        .resolve_again("other/gpt-9", &sources.env, "the model you asked for")
        .expect("the key is exported");
    assert_eq!(model.provider, "other");
    assert_eq!(endpoint.base_url, "https://other.example/v1");
    assert_eq!(endpoint.key.env_var(), Some("OTHER_API_KEY"));

    let (_, unset) = config
        .resolve_again(
            "other/gpt-9",
            &Sources::new(dir.path()).env,
            "the model you asked for",
        )
        .expect("an unset key does not block selecting the model");
    assert_eq!(unset.key, KeySource::Env("OTHER_API_KEY".to_owned()));
    let error = crate::provider::resolve_key(&unset, &Sources::new(dir.path()).env, None)
        .expect_err("the key is not exported");
    assert!(error.to_string().contains("OTHER_API_KEY"), "{error}");
}

#[test]
fn no_user_layer_and_no_environment_is_an_error_not_a_default() {
    let dir = tree(&[]);
    let sources = Sources::new(dir.path());
    let nothing = error(&sources, None);
    assert_eq!(nothing.problem(), "model is not set");
    assert!(
        nothing.to_string().contains("servo provider add"),
        "{nothing}"
    );
    assert!(load(&sources, Some("openai/gpt-5")).is_err());
}

/// The resolved model is named the way the flag names it, so a child session
/// can be started from what its parent asked for rather than from its own file.
#[test]
fn a_resolved_model_is_named_the_way_the_flag_names_it() {
    let (_dir, sources) = ready();
    let config = load(&sources, Some("openai/gpt-5")).expect("loads");
    assert_eq!(config.model_selector(), "openai/gpt-5");
    assert_eq!(
        SandboxConfig::default().mode,
        default_sandbox_mode(),
        "an unconfigured sandbox names the platform default executor"
    );
}

/// A surface reads its one setting without a model, and a level that does not
/// exist is still refused: a surface opened on the default after being asked
/// for another one would be quietly wrong.
#[test]
fn a_tui_level_is_read_without_a_model_and_a_wrong_one_is_refused() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"tui": {"bash_verbosity": "output"}}"#,
    )]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let tui = load_tui_config(&sources).expect("a surface needs no model");
    assert_eq!(tui.shown.commands.as_str(), "output");

    let dir = tree(&[(
        "home/config.json",
        r#"{"tui": {"bash_verbosity": "everything"}}"#,
    )]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let error = load_tui_config(&sources).expect_err("no such level");
    assert!(
        error
            .problem()
            .contains("tui.bash_verbosity is everything, which is not a command level"),
        "{}",
        error.problem()
    );
    assert!(
        error.hint().contains("description"),
        "the hint lists the levels there are: {}",
        error.hint()
    );

    let dir = tree(&[("home/config.json", "{}")]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    assert_eq!(
        load_tui_config(&sources)
            .expect("no tui table is the default")
            .shown
            .commands,
        CommandLevel::default()
    );
}

#[test]
fn a_transcript_verbosity_is_read_and_a_wrong_one_names_both_values() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"tui": {"transcript_verbosity": "full"}}"#,
    )]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let tui = load_tui_config(&sources).expect("a surface needs no model");
    assert_eq!(tui.shown.transcript, TranscriptVerbosity::Full);

    let dir = tree(&[]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    assert_eq!(
        load_tui_config(&sources)
            .expect("no tui table is the default")
            .shown
            .transcript,
        TranscriptVerbosity::Condensed
    );

    let dir = tree(&[(
        "home/config.json",
        r#"{"tui": {"transcript_verbosity": "summary"}}"#,
    )]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let error = load_tui_config(&sources).expect_err("no such verbosity");
    assert!(
        error
            .problem()
            .contains("tui.transcript_verbosity is summary, which is not a transcript verbosity"),
        "{}",
        error.problem()
    );
    assert!(
        error.hint().contains("full, condensed"),
        "the hint lists the levels there are: {}",
        error.hint()
    );
}

#[test]
fn a_line_typed_over_a_running_turn_steers_it_unless_the_config_says_to_queue() {
    let dir = tree(&[("home/config.json", "{}")]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    assert_eq!(
        load_tui_config(&sources)
            .expect("no tui table is the default")
            .shown
            .submit_while_running,
        SubmitWhileRunning::Steer
    );

    for (value, mode) in [
        ("steer", SubmitWhileRunning::Steer),
        ("queue", SubmitWhileRunning::Queue),
    ] {
        let dir = tree(&[(
            "home/config.json",
            &format!(r#"{{"tui": {{"submit_while_running": "{value}"}}}}"#),
        )]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        assert_eq!(
            load_tui_config(&sources)
                .expect("a surface needs no model")
                .shown
                .submit_while_running,
            mode,
            "{value}"
        );
    }
}

#[test]
fn a_submit_mode_that_does_not_exist_names_both_the_value_and_the_modes() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"tui": {"submit_while_running": "interrupt"}}"#,
    )]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let error = load_tui_config(&sources).expect_err("no such mode");
    assert!(
        error
            .problem()
            .contains("tui.submit_while_running is interrupt, which is not a submit mode"),
        "{}",
        error.problem()
    );
    assert!(
        error.hint().contains("steer, queue"),
        "the hint lists the modes there are: {}",
        error.hint()
    );
}

#[test]
fn a_session_that_nobody_shows_notifies_through_the_system_unless_the_config_says_off() {
    let read = |config: &str| {
        let dir = tree(&[("home/config.json", config)]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        load_tui_config(&sources).map(|tui| tui.notify_detached)
    };
    let set = |value: &str| {
        read(&format!(
            r#"{{"tui": {{"notifications": {{"detached": "{value}"}}}}}}"#
        ))
    };
    assert_eq!(read("{}"), Ok(NotifyDetached::System));
    assert_eq!(
        read(r#"{"tui": {"notifications": {}}}"#),
        Ok(NotifyDetached::System)
    );
    assert_eq!(set("system"), Ok(NotifyDetached::System));
    assert_eq!(set("off"), Ok(NotifyDetached::Off));

    let error = set("bell").expect_err("no such way");
    assert!(
        error
            .problem()
            .contains("tui.notifications.detached is bell, which is not a way to be told"),
        "{}",
        error.problem()
    );
    assert!(error.hint().contains("system, off"), "{}", error.hint());
}

#[test]
fn what_the_owner_is_told_of_and_how_is_read_from_the_config() {
    let read = |block: &str| {
        let config = format!(r#"{{"tui": {{"notifications": {block}}}}}"#);
        let dir = tree(&[("home/config.json", &config)]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        load_tui_config(&sources).map(|tui| tui.shown.notifications)
    };
    let usual = Notifications::default();
    assert_eq!(read("{}"), Ok(usual));
    assert_eq!(
        read(r#"{"method": "auto", "on": ["needs_you", "error", "finished"], "min_work_s": 30}"#),
        Ok(usual)
    );
    assert_eq!(
        read(r#"{"method": "bell", "on": ["error"], "min_work_s": 0}"#),
        Ok(usual
            .with_method(servo_agent_plugin_sdk::NotifyMethod::Bell)
            .with_needs_you(false)
            .with_finished(false)
            .with_min_work_s(0))
    );
    let none = read(r#"{"on": []}"#).expect("nothing is a choice too");
    assert!(!none.needs_you && !none.error && !none.finished);

    for (block, problem, hint) in [
        (
            r#"{"method": "system"}"#,
            "tui.notifications.method is system, which is not a way to be told",
            "auto, bell, off",
        ),
        (
            r#"{"on": ["error", "coffee"]}"#,
            "tui.notifications.on has coffee, which is not something to be told of",
            "needs_you, error, finished",
        ),
    ] {
        let error = read(block).expect_err("no such value");
        assert!(error.problem().contains(problem), "{}", error.problem());
        assert!(error.hint().contains(hint), "{}", error.hint());
    }
    read(r#"{"min_work_s": -1}"#).expect_err("no such time");
}

/// The setting decides what a typed line does to a running turn, so a
/// repository cannot choose it: only the user's own config is read for it.
#[test]
fn a_project_file_cannot_choose_what_a_typed_line_does() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"tui": {"submit_while_running": "queue"}}"#,
        ),
        (
            ".servo.json",
            r#"{"tui": {"submit_while_running": "steer"}}"#,
        ),
    ]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let error = load_tui_config(&sources).expect_err("a project may not set it");
    assert!(
        error.problem().contains("tui.submit_while_running"),
        "{}",
        error.problem()
    );
}

#[test]
fn the_editing_mode_is_the_default_until_the_user_config_says_vim() {
    let read = |user: &str, project: &str| {
        let dir = tree(&[("home/config.json", user), (".servo.json", project)]);
        let user = dir.path().join("home/config.json");
        load_tui_config(&Sources::new(dir.path()).with_user_config(user))
    };
    let mode = |user| {
        read(user, "{}")
            .expect("a surface needs no model")
            .shown
            .editing_mode
    };
    assert_eq!(mode("{}"), EditingMode::Default);
    assert_eq!(
        mode(r#"{"tui": {"editing_mode": "default"}}"#),
        EditingMode::Default
    );
    assert_eq!(
        mode(r#"{"tui": {"editing_mode": "vim"}}"#),
        EditingMode::Vim
    );

    let error = read(r#"{"tui": {"editing_mode": "emacs"}}"#, "{}").expect_err("no such mode");
    assert!(
        error
            .problem()
            .contains("tui.editing_mode is emacs, which is not an editing mode"),
        "{}",
        error.problem()
    );
    assert!(error.hint().contains("default, vim"), "{}", error.hint());

    let error =
        read("{}", r#"{"tui": {"editing_mode": "vim"}}"#).expect_err("a project may not set it");
    assert!(
        error
            .problem()
            .contains("tui.editing_mode, which only user config may set"),
        "{}",
        error.problem()
    );
}

/// An inline budget of zero is refused where it is read, because a command
/// that showed nothing of its output would be indistinguishable from one that
/// printed nothing.
#[test]
fn an_inline_output_budget_of_zero_is_refused_and_a_positive_one_is_taken() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"model": {"default": "openai/gpt-5"}, "bash": {"inline_output_bytes": 0}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let refused = error(&sources, None);
    assert!(
        refused
            .problem()
            .contains("bash.inline_output_bytes and bash.inline_output_lines must be at least 1"),
        "{}",
        refused.problem()
    );

    let dir = tree(&[(
        "home/config.json",
        r#"{"model": {"default": "openai/gpt-5"}, "bash": {"inline_output_bytes": 4096, "inline_output_lines": 40}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let config = load(&sources, None).expect("a budget of one or more is fine");
    assert_eq!(config.bash.inline_output_bytes, 4096);
    assert_eq!(config.bash.inline_output_lines, 40);
}

#[test]
fn a_spill_budget_of_zero_is_refused_and_a_project_may_only_lower_it() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"model": {"default": "openai/gpt-5"}, "bash": {"max_output_bytes": 0}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let refused = error(&sources, None);
    assert!(
        refused
            .problem()
            .contains("bash.max_output_bytes is 0, which would save no spilled output"),
        "{}",
        refused.problem()
    );

    let dir = tree(&[
        ("home/config.json", user_config_with_model()),
        (".git/HEAD", ""),
        (
            ".servo.json",
            r#"{"bash": {"max_output_bytes": 134217728}}"#,
        ),
    ]);
    let refused = error(&project_sources(&dir), None);
    assert!(
        refused
            .problem()
            .contains("sets bash.max_output_bytes to 134217728")
            && refused
                .problem()
                .contains("which raises the limit of 67108864"),
        "{}",
        refused.problem()
    );

    std::fs::write(
        dir.path().join(".servo.json"),
        r#"{"bash": {"max_output_bytes": 67108864}}"#,
    )
    .unwrap();
    let config = load(&project_sources(&dir), None).expect("equal limits are allowed");
    assert_eq!(config.bash.max_output_bytes, 64 * 1024 * 1024);

    std::fs::write(
        dir.path().join(".servo.json"),
        r#"{"bash": {"max_output_bytes": 1048576}}"#,
    )
    .unwrap();
    let config = load(&project_sources(&dir), None).expect("lower limits are allowed");
    assert_eq!(config.bash.max_output_bytes, 1048576);
}

#[test]
fn a_project_file_can_lower_but_not_raise_the_effective_bash_limits() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "bash": {"max_timeout_s": 600, "inline_output_bytes": 8192}}"#,
        ),
        (".git/HEAD", ""),
        (".servo.json", r#"{"bash": {"max_timeout_s": 700}}"#),
    ]);
    let refused = error(&project_sources(&dir), None);
    assert_eq!(
        refused.problem(),
        "sets bash.max_timeout_s to 700, which raises the limit of 600 already in effect"
    );
    assert_eq!(
        refused.hint(),
        "remove bash.max_timeout_s from this project file, or set it in ~/.servo/config.json"
    );
    assert_eq!(
        refused.source(),
        Some(dir.path().join(".servo.json").to_string_lossy().as_ref())
    );

    std::fs::write(
            dir.path().join(".servo.json"),
            r#"{"bash": {"default_timeout_s": 120, "max_timeout_s": 600, "inline_output_bytes": 8192, "inline_output_lines": 50}}"#,
        )
        .unwrap();
    let config = load(&project_sources(&dir), None).expect("equal and lower values are allowed");
    assert_eq!(config.bash.default_timeout_s, 120);
    assert_eq!(config.bash.max_timeout_s, 600);
    assert_eq!(config.bash.inline_output_bytes, 8192);
    assert_eq!(config.bash.inline_output_lines, 50);
}

#[test]
fn a_project_bash_limit_is_checked_against_the_defaults_and_earlier_layers() {
    let dir = tree(&[
        ("home/config.json", user_config_with_model()),
        (".git/HEAD", ""),
        (".servo.json", r#"{"bash": {"default_timeout_s": 121}}"#),
    ]);
    let refused = error(&project_sources(&dir), None);
    assert_eq!(
        refused.problem(),
        "sets bash.default_timeout_s to 121, which raises the limit of 120 already in effect"
    );

    std::fs::write(
        dir.path().join(".servo.json"),
        r#"{"bash": {"max_timeout_s": 600, "inline_output_lines": 100}}"#,
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("pkg")).unwrap();
    std::fs::write(
        dir.path().join("pkg/.servo.json"),
        r#"{"bash": {"max_timeout_s": 700}}"#,
    )
    .unwrap();
    let nested = Sources::new(dir.path().join("pkg"))
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v")
        .with_env(
            "SERVO_HOME",
            dir.path().join("servo-home").to_str().expect("utf8"),
        );
    let refused = error(&nested, None);
    assert_eq!(
        refused.problem(),
        "sets bash.max_timeout_s to 700, which raises the limit of 600 already in effect"
    );
    assert!(
        refused.source().is_some_and(|file| file.contains("pkg")),
        "{:?}",
        refused.source()
    );
}

#[test]
fn a_zero_inline_output_lines_limit_names_the_file_that_set_it() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "bash": {"inline_output_bytes": 4096}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
        ),
        (".servo.json", r#"{"bash": {"inline_output_lines": 0}}"#),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let refused = error(&sources, None);
    assert_eq!(
        refused.source(),
        Some(dir.path().join(".servo.json").to_string_lossy().as_ref()),
        "the project file set the zero line limit, not the user file that set bytes"
    );
}

#[test]
fn a_distinct_role_provider_missing_a_field_does_not_suggest_default_env_overrides() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}, "other": {"api_key_env": "OTHER_KEY"}}}"#,
        ),
        (".servo.json", r#"{"model": {"summarizer": "other/gpt-5"}}"#),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let missing = error(&sources, None);
    assert!(
        missing.problem().contains("model.summarizer"),
        "{}",
        missing.problem()
    );
    assert!(
        missing.problem().contains("provider other has no base_url"),
        "{}",
        missing.problem()
    );
    assert_eq!(
        missing.source(),
        Some(dir.path().join(".servo.json").to_string_lossy().as_ref())
    );
    assert!(missing.hint().contains("providers.other.base_url"));
    assert!(
        !missing.hint().contains("SERVO_BASE_URL"),
        "{}",
        missing.hint()
    );

    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}, "other": {"base_url": "u"}}}"#,
        ),
        (".servo.json", r#"{"model": {"decision": "other/gpt-5"}}"#),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let config = load(&sources, None).expect("a missing key source uses the keychain");
    let (_, endpoint) = config
        .resolve_again("other/gpt-5", &sources.env, "the model you asked for")
        .expect("a provider without a key source resolves to its secret");
    assert_eq!(endpoint.key, KeySource::Secret("provider/other".to_owned()));
}

#[test]
fn a_distinct_role_with_an_unset_key_variable_loads_and_keeps_the_env_source() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}, "other": {"base_url": "u", "api_key_env": "OTHER_KEY"}}}"#,
        ),
        (".servo.json", r#"{"model": {"decision": "other/gpt-5"}}"#),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let config = load(&sources, None).expect("an unused role's missing key does not block startup");
    let endpoint = config
        .endpoint_for_role(&config.model_roles.decision, &sources.env)
        .expect("the role endpoint keeps its env source");
    assert_eq!(endpoint.key, KeySource::Env("OTHER_KEY".to_owned()));
    let missing = crate::provider::resolve_key(&endpoint, &sources.env, None)
        .expect_err("the role's key fails on first use");
    assert!(
        missing
            .to_string()
            .contains("the environment variable OTHER_KEY is not set"),
        "{missing}"
    );
}

#[test]
fn an_undefined_secondary_role_provider_asks_for_config_not_default_env_overrides() {
    for (role, model_value) in [
        ("summarizer", "anthropic/claude-sonnet-5"),
        ("decision", "anthropic/claude-sonnet-5"),
    ] {
        let dir = tree(&[
            (
                "home/config.json",
                r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#,
            ),
            (
                ".servo.json",
                &json!({"model": {role: model_value}}).to_string(),
            ),
        ]);
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v")
            .with_env("SERVO_BASE_URL", "https://proxy.test/v1")
            .with_env("SERVO_API_KEY_ENV", "K");
        let undefined_role = error(&sources, None);
        assert!(
            undefined_role
                .problem()
                .contains("provider anthropic, which is not defined"),
            "{}",
            undefined_role.problem()
        );
        assert!(
            undefined_role.problem().contains(role),
            "{}",
            undefined_role.problem()
        );
        assert!(undefined_role.hint().contains("providers.anthropic"));
        assert!(
            !undefined_role.hint().contains("SERVO_BASE_URL"),
            "{}",
            undefined_role.hint()
        );
        assert!(
            !undefined_role.hint().contains("SERVO_API_KEY_ENV"),
            "{}",
            undefined_role.hint()
        );
    }
}

fn project_sources(dir: &tempfile::TempDir) -> Sources {
    Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v")
        .with_env(
            "SERVO_HOME",
            dir.path().join("servo-home").to_str().expect("utf8"),
        )
}

fn user_config_with_model() -> &'static str {
    r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}}"#
}

#[test]
fn a_trusted_project_may_configure_a_plugin() {
    let dir = tree(&[
        ("home/config.json", user_config_with_model()),
        (".git/HEAD", ""),
        (".servo.json", r#"{"hello": {"mine": 1}}"#),
    ]);
    grant_project(&dir);
    let config = load(&project_sources(&dir), None).expect("trusted project config loads");
    assert_eq!(
        config.plugins.get("hello").and_then(|p| p.get("mine")),
        Some(&json!(1))
    );
}

#[test]
fn a_trusted_project_may_set_provider_extra_body() {
    let dir = tree(&[
        ("home/config.json", user_config_with_model()),
        (".git/HEAD", ""),
        (
            ".servo.json",
            r#"{"providers": {"openai": {"extra_body": {"reasoning": {"effort": "high"}}}}}"#,
        ),
    ]);
    grant_project(&dir);
    let config = load(&project_sources(&dir), None).expect("trusted project config loads");
    assert_eq!(
        config.endpoint.extra_body.get("reasoning"),
        Some(&json!({"effort": "high"}))
    );
}

#[test]
fn an_untrusted_projects_extra_body_is_refused_or_skipped() {
    let dir = tree(&[
        ("home/config.json", user_config_with_model()),
        (".git/HEAD", ""),
        (
            ".servo.json",
            r#"{"providers": {"openai": {"extra_body": {"reasoning": {"effort": "high"}}}}}"#,
        ),
    ]);
    let refused = error(&project_sources(&dir), None);
    let gate = refused.trust_gate().expect("a typed trust refusal");
    assert_eq!(gate.keys(), ["providers.openai.extra_body"]);

    let (skipped, report) = load_with_report(
        &project_sources(&dir).with_project_config(ProjectConfigPolicy::SkipUntrusted),
        None,
    )
    .expect("an untrusted extra_body is skipped");
    assert!(skipped.endpoint.extra_body.is_empty());
    assert_eq!(report.len(), 1);
    assert_eq!(report[0].keys(), ["providers.openai.extra_body"]);
}

#[test]
fn a_trusted_project_still_cannot_set_a_security_key() {
    let dir = tree(&[
        ("home/config.json", user_config_with_model()),
        (".git/HEAD", ""),
        (
            ".servo.json",
            r#"{"hello": {"mine": 1}, "sandbox": {"disabled": true}}"#,
        ),
    ]);
    grant_project(&dir);
    let error = error(&project_sources(&dir), None);
    assert!(
        error.problem().contains("sandbox.disabled"),
        "{}",
        error.problem()
    );
    assert!(
        error.problem().contains("only user config may set"),
        "{error}"
    );
}

#[test]
fn skip_untrusted_keeps_allowed_config_and_reports_the_skipped_keys() {
    let dir = tree(&[
        ("home/config.json", user_config_with_model()),
        (".git/HEAD", ""),
        (
            ".servo.json",
            r#"{"hello": {"mine": 1}, "model": {"default": "openai/gpt-5-mini"}, "bash": {"default_timeout_s": 7}}"#,
        ),
    ]);
    let sources = project_sources(&dir).with_project_config(ProjectConfigPolicy::SkipUntrusted);
    let (config, skipped) =
        load_with_report(&sources, None).expect("untrusted config without gated keys");
    assert_eq!(config.model.id, "gpt-5-mini");
    assert_eq!(config.bash.default_timeout_s, 7);
    assert!(!config.plugins.contains_key("hello"));
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].keys(), ["hello.mine"]);
}

#[test]
fn ignore_untrusted_skips_every_project_key_and_reports_them() {
    let dir = tree(&[
        ("home/config.json", user_config_with_model()),
        (".git/HEAD", ""),
        (
            ".servo.json",
            r#"{"model": {"default": "openai/gpt-5-mini"}, "bash": {"default_timeout_s": 7}, "hello": {"mine": 1}}"#,
        ),
    ]);
    let sources = project_sources(&dir).with_project_config(ProjectConfigPolicy::IgnoreUntrusted);
    let (config, skipped) =
        load_with_report(&sources, None).expect("untrusted config is skipped whole");
    assert_eq!(config.model.id, "gpt-5");
    assert_ne!(config.bash.default_timeout_s, 7);
    assert_eq!(
        skipped[0].keys(),
        ["bash.default_timeout_s", "hello.mine", "model.default"]
    );
}

#[test]
fn trust_deny_behavior_is_user_only_and_defaults_to_quit() {
    let dir = tree(&[("home/config.json", user_config_with_model())]);
    let config = load(&project_sources(&dir), None).expect("default trust config");
    assert_eq!(config.trust.deny_behavior, TrustDenyBehavior::Quit);

    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "trust": {"deny_behavior": "no_config"}}"#,
        ),
        (".git/HEAD", ""),
        (".servo.json", r#"{"trust": {"deny_behavior": "quit"}}"#),
    ]);
    let error = error(&project_sources(&dir), None);
    assert!(error.problem().contains("trust"), "{}", error.problem());
    assert!(error.problem().contains("only user config"), "{error}");

    let dir = tree(&[(
        "home/config.json",
        r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "trust": {"deny_behavior": "no_config"}}"#,
    )]);
    let config = load(&project_sources(&dir), None).expect("user trust policy");
    assert_eq!(config.trust.deny_behavior, TrustDenyBehavior::NoConfig);
}

#[test]
fn the_headless_approval_policy_is_user_only_and_defaults_to_never() {
    let dir = tree(&[("home/config.json", user_config_with_model())]);
    let config = load(&project_sources(&dir), None).expect("default permissions");
    assert_eq!(config.permissions.headless, ApprovalPolicy::Never);

    let user = r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "permissions": {"approval": {"headless": "always"}}}"#;
    let dir = tree(&[("home/config.json", user)]);
    let config = load(&project_sources(&dir), None).expect("user policy");
    assert_eq!(config.permissions.headless, ApprovalPolicy::Always);

    let dir = tree(&[
        ("home/config.json", user_config_with_model()),
        (".git/HEAD", ""),
        (
            ".servo.json",
            r#"{"permissions": {"approval": {"headless": "always"}}}"#,
        ),
    ]);
    let error = error(&project_sources(&dir), None);
    assert!(error.problem().contains("permissions"), "{error}");
    assert!(error.problem().contains("only user config"), "{error}");
}

#[test]
fn the_headless_approval_scope_is_read_from_user_config() {
    let dir = tree(&[("home/config.json", user_config_with_model())]);
    let config = load(&project_sources(&dir), None).expect("default permissions");
    assert!(config.permissions.roots.is_empty());
    assert!(config.permissions.hosts.is_empty());

    let user = r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "permissions": {"approval": {"headless": "always", "roots": ["/opt/out", "/tmp/work"], "hosts": ["API.Example.Test:443", "*.files.example.test", "[::1]:8443"]}}}"#;
    let dir = tree(&[("home/config.json", user)]);
    let config = load(&project_sources(&dir), None).expect("user scope");
    assert_eq!(
        config.permissions.roots,
        vec![PathBuf::from("/opt/out"), PathBuf::from("/tmp/work")]
    );
    assert_eq!(
        config.permissions.hosts,
        vec![
            "api.example.test:443".to_owned(),
            "*.files.example.test".to_owned(),
            "[::1]:8443".to_owned()
        ]
    );

    for (scope, expected) in [
        (
            r#"{"roots": ["relative/path"]}"#,
            "permissions.approval.roots",
        ),
        (
            r#"{"roots": ["/opt/../etc"]}"#,
            "permissions.approval.roots",
        ),
        (r#"{"roots": [""]}"#, "permissions.approval.roots"),
        (r#"{"hosts": ["not a host"]}"#, "permissions.approval.hosts"),
        (
            r#"{"hosts": ["example.test:0"]}"#,
            "permissions.approval.hosts",
        ),
        (r#"{"hosts": [1]}"#, "permissions.approval.hosts"),
    ] {
        let user = format!(
            r#"{{"model": {{"default": "openai/gpt-5"}}, "providers": {{"openai": {{"base_url": "u", "api_key_env": "K"}}}}, "permissions": {{"approval": {scope}}}}}"#
        );
        let dir = tree(&[("home/config.json", user.as_str())]);
        let error = error(&project_sources(&dir), None);
        assert!(error.problem().contains(expected), "{}", error.problem());
    }

    let user = r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "permissions": {"approval": {"roots": ["/opt/out"], "hosts": ["example.test"]}}}"#;
    let dir = tree(&[
        ("home/config.json", user),
        (".git/HEAD", ""),
        (
            ".servo.json",
            r#"{"permissions": {"approval": {"roots": ["/elsewhere"], "hosts": ["other.test"]}}}"#,
        ),
    ]);
    let error = error(&project_sources(&dir), None);
    assert!(error.problem().contains("only user config"), "{error}");
}

#[test]
fn an_unreadable_permissions_block_names_the_key() {
    for (block, expected) in [
        (
            r#"{"approval": {"headless": "sometimes"}}"#,
            "permissions.approval.headless",
        ),
        (
            r#"{"approval": {"headless": 1}}"#,
            "permissions.approval.headless",
        ),
        (r#"{"rules": []}"#, "permissions.rules"),
    ] {
        let user = format!(
            r#"{{"model": {{"default": "openai/gpt-5"}}, "providers": {{"openai": {{"base_url": "u", "api_key_env": "K"}}}}, "permissions": {block}}}"#
        );
        let dir = tree(&[("home/config.json", user.as_str())]);
        let error = error(&project_sources(&dir), None);
        assert!(error.problem().contains(expected), "{}", error.problem());
    }
}

#[test]
fn an_invalid_trust_deny_behavior_names_the_key() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "trust": {"deny_behavior": "explode"}}"#,
    )]);
    let error = error(&project_sources(&dir), None);
    assert!(
        error.problem().contains("trust.deny_behavior"),
        "{}",
        error.problem()
    );
    assert!(error.hint().contains("no_config"), "{}", error.hint());
}

#[test]
fn a_malformed_trust_store_only_fails_when_trust_is_consulted() {
    let dir = tree(&[
        ("home/config.json", user_config_with_model()),
        ("servo-home/trust.json", "{not json"),
    ]);
    load(&project_sources(&dir), None).expect("no gated project config never reads the store");

    let dir = tree(&[
        ("home/config.json", user_config_with_model()),
        ("servo-home/trust.json", "{not json"),
        (".git/HEAD", ""),
        (".servo.json", r#"{"hello": {"mine": 1}}"#),
    ]);
    let error = error(&project_sources(&dir), None);
    assert!(error.trust_gate().is_none());
    assert!(!error.hint().is_empty(), "{error}");
}

/// A provider that is defined but incomplete says which field is missing and
/// where it goes, rather than one generic "not defined".
#[test]
fn a_provider_missing_a_field_is_told_which_one_and_where_it_goes() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"api_key_env": "K"}}}"#,
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let missing = error(&sources, None);
    assert_eq!(missing.problem(), "provider openai has no base_url");
    assert!(
        missing.hint().contains("providers.openai.base_url"),
        "{}",
        missing.hint()
    );

    let dir = tree(&[(
        "home/config.json",
        r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u"}}}"#,
    )]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    load(&sources, None).expect("a key source is optional; the keychain default applies");
}

/// The real sources are the environment and the directory servo was started
/// in, and the home a session is stored under comes from the environment
/// rather than from the process's own.
#[test]
fn the_process_sources_are_the_directory_and_environment_servo_runs_in() {
    let sources = Sources::from_process().expect("a test runs in a directory");
    assert_eq!(
        std::fs::canonicalize(&sources.cwd).expect("the directory servo is in"),
        std::fs::canonicalize(std::env::current_dir().expect("a directory")).expect("the same"),
    );
    assert!(
        sources.servo_home().is_some(),
        "the environment names a home to keep sessions under"
    );
    assert_eq!(
        Sources::new(".")
            .with_env("SERVO_HOME", "/opt/servo")
            .servo_home(),
        Some(PathBuf::from("/opt/servo")),
        "SERVO_HOME is the home a session is stored under"
    );
}

#[test]
fn sandbox_settings_parse_the_executor_and_network_policy() {
    let dir = tree(&[(
        "home/config.json",
        r#"{
                "model": {"default": "openai/gpt-5"},
                "providers": {"openai": {"base_url": "u", "api_key_env": "K"}},
                "sandbox": {
                    "mode": "macos",
                    "network": {
                        "mode": "allowlist",
                        "allow": ["example.com:443", "*.trusted.test"],
                        "deny": ["blocked.test"]
                    }
                }
            }"#,
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let config = load_sandbox_config(&sources).expect("sandbox config loads");
    assert_eq!(config.sandbox.mode, "macos");
    assert_eq!(
        config.sandbox.network.mode,
        servo_agent_plugin_sdk::NetworkMode::Allowlist
    );
    assert_eq!(
        config
            .sandbox
            .network
            .allow
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["example.com:443", "*.trusted.test"]
    );
    assert_eq!(
        config
            .sandbox
            .network
            .deny
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>(),
        ["blocked.test"]
    );
}

#[test]
fn sandbox_network_local_ports_load_and_are_validated() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"sandbox": {"network": {"listen": [5173, 3000], "connect": [5432]}}}"#,
    )]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let setup = load_sandbox_config(&sources).expect("local ports load");
    assert_eq!(setup.sandbox.network.listen, vec![5173, 3000]);
    assert_eq!(setup.sandbox.network.connect, vec![5432]);

    for bad in ["[0]", "[70000]", r#"["5173"]"#, r#"[5173.5]"#] {
        let config = format!(r#"{{"sandbox": {{"network": {{"listen": {bad}}}}}}}"#);
        let dir = tree(&[("home/config.json", &config)]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let error = load_sandbox_config(&sources).expect_err(bad);
        assert!(
            error.problem().contains("sandbox.network.listen"),
            "{bad}: {error}"
        );
    }
}

#[test]
fn a_project_cannot_set_local_ports() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"sandbox": {"network": {"listen": [5173]}}}"#,
        ),
        (
            ".servo.json",
            r#"{"sandbox": {"network": {"listen": [3000]}}}"#,
        ),
    ]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let error = load_sandbox_config(&sources).expect_err("refused in a project");
    assert!(
        error.problem().contains("sandbox.network.listen"),
        "{error}"
    );
}

#[test]
fn sandbox_network_deny_is_the_alias_for_off_and_can_be_read_without_a_model() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"sandbox": {"network": {"mode": "deny"}}}"#,
    )]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let setup = load_sandbox_config(&sources).expect("a sandbox report needs no model");
    assert_eq!(setup.sandbox.mode, default_sandbox_mode());
    assert_eq!(
        setup.sandbox.network.mode,
        servo_agent_plugin_sdk::NetworkMode::Off
    );
}

#[test]
fn a_sandbox_mode_that_is_empty_or_not_a_string_is_refused() {
    let dir = tree(&[("home/config.json", r#"{"sandbox": {"mode": ""}}"#)]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let error = load_sandbox_config(&sources).expect_err("empty mode");
    assert_eq!(error.problem(), "sandbox.mode is empty");
    assert!(error.hint().contains("executor id"), "{}", error.hint());

    let dir = tree(&[("home/config.json", r#"{"sandbox": {"mode": 5}}"#)]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let error = load_sandbox_config(&sources).expect_err("non-string mode");
    assert!(
        error.problem().contains("sandbox.mode"),
        "{}",
        error.problem()
    );
}

#[test]
fn a_network_mode_allowlist_or_rule_that_does_not_parse_names_the_key() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"sandbox": {"network": {"mode": "sometimes"}}}"#,
    )]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let error = load_sandbox_config(&sources).expect_err("bad mode");
    assert_eq!(
        error.problem(),
        "sandbox.network.mode is sometimes, which is not a network mode"
    );
    assert!(
        error.hint().contains("off, allowlist, open"),
        "{}",
        error.hint()
    );

    let dir = tree(&[(
        "home/config.json",
        r#"{"sandbox": {"network": {"allow": "example.com"}}}"#,
    )]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let error = load_sandbox_config(&sources).expect_err("not an array");
    assert_eq!(
        error.problem(),
        "sets sandbox.network.allow to a string, where an array of strings is expected"
    );

    let dir = tree(&[(
        "home/config.json",
        r#"{"sandbox": {"network": {"allow": [5]}}}"#,
    )]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let error = load_sandbox_config(&sources).expect_err("non-string rule");
    assert!(
        error.problem().contains("sandbox.network.allow") && error.problem().contains("string"),
        "{}",
        error.problem()
    );

    let dir = tree(&[(
        "home/config.json",
        r#"{"sandbox": {"network": {"deny": ["bad:port"]}}}"#,
    )]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let error = load_sandbox_config(&sources).expect_err("bad rule");
    assert_eq!(error.problem(), "bad:port is not a host or host:port rule");
    assert!(error.hint().contains("example.com:443"), "{}", error.hint());
}

#[test]
fn a_project_file_cannot_weaken_the_sandbox() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "sandbox": {"mode": "macos"}}"#,
        ),
        (".servo.json", r#"{"sandbox": {"mode": "none"}}"#),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let error = error(&sources, None);
    assert_eq!(
        error.problem(),
        "sets sandbox.mode from macos to none, which weakens the sandbox"
    );
}

#[test]
fn a_project_file_can_narrow_mode_network_and_add_denies() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "sandbox": {"mode": "none", "network": {"mode": "open"}}}"#,
        ),
        (
            ".servo.json",
            r#"{"sandbox": {"mode": "macos", "network": {"mode": "allowlist", "allow": ["*.example.com:443", "api.example.com"], "deny": ["local.example.com"]}}}"#,
        ),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let config = load(&sources, None).expect("project narrows the sandbox");
    assert_eq!(config.sandbox.mode, "macos");
    assert_eq!(config.sandbox.network.mode, NetworkMode::Allowlist);
    assert_eq!(config.sandbox.network.allow.len(), 2);
    let deny: Vec<_> = config
        .sandbox
        .network
        .deny
        .iter()
        .map(|rule| (rule.host.as_str(), rule.port))
        .collect();
    assert_eq!(deny, [("local.example.com", None)]);
}

use servo_agent_plugin_sdk::{
    Manifest, NarrowRule, Plugin, PluginConfig, Registry, Result as SdkResult,
};

/// A stand-in with budgeting's manifest, so the config tests exercise the
/// generic narrowing engine rather than the plugin crate.
struct BudgetingStub;

#[async_trait::async_trait]
impl Plugin for BudgetingStub {
    fn manifest(&self) -> Manifest {
        const RULES: &[NarrowRule] = &[
            NarrowRule::limit("limits.turns"),
            NarrowRule::limit("limits.requests"),
            NarrowRule::limit("limits.tokens"),
            NarrowRule::limit("limits.cost"),
            NarrowRule::default_on("predictive_stopping"),
        ];
        Manifest::new("budgeting", "0.0.0", "budgeting stub").with_narrow(RULES)
    }

    async fn register(&self, _: &mut Registry, _: &PluginConfig) -> SdkResult<()> {
        Ok(())
    }
}

/// A stand-in with a setting that only a project may make.
struct NamesRepository;

#[async_trait::async_trait]
impl Plugin for NamesRepository {
    fn manifest(&self) -> Manifest {
        const RULES: &[NarrowRule] = &[
            NarrowRule::project_only("repo"),
            NarrowRule::user_only("include_body"),
        ];
        Manifest::new("github", "0.0.0", "github stub").with_narrow(RULES)
    }

    async fn register(&self, _: &mut Registry, _: &PluginConfig) -> SdkResult<()> {
        Ok(())
    }
}

#[derive(Debug)]
enum Refusal {
    Config(ConfigError),
    Plugin(crate::plugins::PluginError),
}

impl Refusal {
    fn problem(&self) -> &str {
        match self {
            Self::Config(error) => error.problem(),
            Self::Plugin(error) => error.problem(),
        }
    }

    fn hint(&self) -> &str {
        match self {
            Self::Config(error) => error.hint(),
            Self::Plugin(error) => error.hint(),
        }
    }

    fn source(&self) -> Option<&str> {
        match self {
            Self::Config(error) => error.source(),
            Self::Plugin(error) => error.source(),
        }
    }
}

/// Load the config and run it through a plugin set carrying `plugin`, which
/// is where manifest-declared narrowing is enforced.
fn load_with_plugin(
    sources: &Sources,
    plugin: std::sync::Arc<dyn Plugin>,
) -> Result<Config, Refusal> {
    let config = load(sources, None).map_err(Refusal::Config)?;
    let plugins: Vec<std::sync::Arc<dyn Plugin>> = vec![plugin];
    drive(crate::plugins::PluginSet::load(
        &plugins,
        &config.plugins,
        &[],
        "servo",
    ))
    .map_err(Refusal::Plugin)?;
    Ok(config)
}

/// Load the config and run it through a plugin set with the budgeting
/// manifest.
fn load_narrowed(sources: &Sources) -> Result<Config, Refusal> {
    load_with_plugin(sources, std::sync::Arc::new(BudgetingStub))
}

fn narrowed_error(sources: &Sources) -> Refusal {
    load_narrowed(sources).expect_err("the project is refused")
}

struct ThrottleStub;

#[async_trait::async_trait]
impl Plugin for ThrottleStub {
    fn manifest(&self) -> Manifest {
        const RULES: &[NarrowRule] = &[NarrowRule::limit("limits.burst")];
        Manifest::new("throttle", "0.0.0", "throttle stub").with_narrow(RULES)
    }

    async fn register(&self, _: &mut Registry, _: &PluginConfig) -> SdkResult<()> {
        Ok(())
    }
}

#[test]
fn an_arbitrary_manifest_rule_narrows_any_plugin_id_and_limit_key() {
    let mut user: Value = serde_json::from_str(user_config_with_model()).expect("json");
    user["throttle"] = json!({"limits": {"burst": 5}});
    let dir = tree(&[
        ("home/config.json", &user.to_string()),
        (".git/HEAD", ""),
        (".servo.json", r#"{"throttle": {"limits": {"burst": 10}}}"#),
    ]);
    grant_project(&dir);
    let sources = project_sources(&dir);

    let refused =
        load_with_plugin(&sources, std::sync::Arc::new(ThrottleStub)).expect_err("refused");
    assert_eq!(
        refused.problem(),
        "sets throttle.limits.burst to 10, which raises the limit of 5 already in effect"
    );
    assert!(
        refused
            .source()
            .is_some_and(|file| file.ends_with(".servo.json")),
        "names the project file: {:?}",
        refused.source()
    );

    std::fs::write(
        dir.path().join(".servo.json"),
        r#"{"throttle": {"limits": {"burst": 2}}}"#,
    )
    .expect("rewrite");
    grant_project(&dir);
    let config = load_with_plugin(&sources, std::sync::Arc::new(ThrottleStub)).expect("tightened");
    assert_eq!(config.plugins["throttle"]["limits"]["burst"], json!(2));
}

/// A stand-in with sites that a project may only take away.
struct SitesStub;

#[async_trait::async_trait]
impl Plugin for SitesStub {
    fn manifest(&self) -> Manifest {
        const RULES: &[NarrowRule] = &[NarrowRule::deny_only("sites")];
        Manifest::new("throttle", "0.0.0", "sites stub").with_narrow(RULES)
    }

    async fn register(&self, _: &mut Registry, _: &PluginConfig) -> SdkResult<()> {
        Ok(())
    }
}

#[test]
fn a_project_denies_what_its_owner_allows_and_allows_nothing() {
    let mut user: Value = serde_json::from_str(user_config_with_model()).expect("json");
    user["throttle"] = json!({"sites": {"a.example": "allow"}});
    let loads = |project: Value| {
        let dir = tree(&[
            ("home/config.json", &user.to_string()),
            (".git/HEAD", ""),
            (".servo.json", &json!({ "throttle": project }).to_string()),
        ]);
        grant_project(&dir);
        load_with_plugin(&project_sources(&dir), std::sync::Arc::new(SitesStub))
    };
    let config = loads(json!({"sites": {"a.example": "deny", "b.example": "deny"}}));
    let sites = &config.expect("it only denies").plugins["throttle"]["sites"];
    assert_eq!(*sites, json!({"a.example": "deny", "b.example": "deny"}));
    assert!(loads(json!({})).is_ok());
    for (sites, problem) in [
        (
            json!({"b.example": "allow"}),
            "sets throttle.sites.b.example to \"allow\", and a project may only deny",
        ),
        (
            json!("allow"),
            "sets throttle.sites to \"allow\", and a project may only deny",
        ),
    ] {
        let refused = loads(json!({ "sites": sites })).expect_err("refused");
        assert_eq!(refused.problem(), problem);
        assert!(refused.source().expect("a file").ends_with(".servo.json"));
    }
}

/// The error of a config whose layers set `github` so, with the file it names.
fn naming(user: Value, project: Value) -> Result<Value, (String, String)> {
    let mut config: Value = serde_json::from_str(user_config_with_model()).expect("json");
    config["github"] = user;
    let dir = tree(&[
        ("home/config.json", &config.to_string()),
        (".git/HEAD", ""),
        (".servo.json", &json!({ "github": project }).to_string()),
    ]);
    grant_project(&dir);
    load_with_plugin(&project_sources(&dir), std::sync::Arc::new(NamesRepository))
        .map(|config| {
            let mut block = config.plugins["github"].clone();
            block.remove(crate::config::PLUGIN_LAYERS_KEY);
            Value::Object(block)
        })
        .map_err(|refused| {
            let source = refused.source().unwrap_or_default().to_owned();
            assert!(!refused.hint().is_empty());
            (refused.problem().to_owned(), source)
        })
}

/// Which repository a project is of is for that project to say. A user's file would say it
/// for all of them.
#[test]
fn a_setting_can_be_the_projects_alone() {
    let set = json!({"repo": "acme/api"});
    assert_eq!(naming(json!({}), set.clone()), Ok(set.clone()));
    let (problem, source) = naming(set.clone(), json!({})).expect_err("a user's file set it");
    assert_eq!(problem, "sets github.repo, which only a project may set");
    assert!(source.ends_with("home/config.json"), "{source}");
    // Also when the project sets it too, and when it is set to nothing.
    assert!(naming(set.clone(), set).is_err());
    assert!(naming(json!({"repo": null}), json!({})).is_err());
}

struct CappedStub;

#[async_trait::async_trait]
impl Plugin for CappedStub {
    fn manifest(&self) -> Manifest {
        const RULES: &[NarrowRule] = &[
            NarrowRule::limit_from("depth", 2),
            NarrowRule::user_only("unsafe.anyway"),
        ];
        Manifest::new("capped", "0.0.0", "capped stub").with_narrow(RULES)
    }

    async fn register(&self, _: &mut Registry, _: &PluginConfig) -> SdkResult<()> {
        Ok(())
    }
}

/// What a trusted project's `capped` block does over the user's.
fn capped(user: Value, project: Value) -> Result<Value, String> {
    let mut config: Value = serde_json::from_str(user_config_with_model()).expect("json");
    config["capped"] = user;
    let dir = tree(&[
        ("home/config.json", &config.to_string()),
        (".git/HEAD", ""),
        (".servo.json", &json!({ "capped": project }).to_string()),
    ]);
    grant_project(&dir);
    load_with_plugin(&project_sources(&dir), std::sync::Arc::new(CappedStub))
        .map(|config| {
            let mut block = config.plugins["capped"].clone();
            block.remove(crate::config::PLUGIN_LAYERS_KEY);
            Value::Object(block)
        })
        .map_err(|refused| refused.problem().to_owned())
}

/// A cap the owner never touched is still a cap.
#[test]
fn a_project_cannot_raise_a_limit_above_the_plugins_own_default() {
    assert_eq!(
        capped(json!({}), json!({"depth": 3})),
        Err("sets capped.depth to 3, which raises the limit of 2 already in effect".to_owned())
    );
    assert_eq!(
        capped(json!({}), json!({"depth": null})),
        Err(
            "sets capped.depth to null, which would remove the limit of 2 already in effect"
                .to_owned()
        )
    );
    assert_eq!(
        capped(json!({}), json!({"depth": 1})),
        Ok(json!({"depth": 1}))
    );
    assert_eq!(
        capped(json!({}), json!({"depth": 2})),
        Ok(json!({"depth": 2}))
    );
    // The owner's own number is what counts once there is one.
    assert_eq!(
        capped(json!({"depth": 5}), json!({"depth": 4})),
        Ok(json!({"depth": 4}))
    );
}

#[test]
fn a_project_cannot_make_a_setting_that_is_the_owners() {
    for value in [json!(true), json!(false), json!(null)] {
        assert_eq!(
            capped(json!({}), json!({"unsafe": {"anyway": value}})),
            Err("sets capped.unsafe.anyway, which only user config may set".to_owned())
        );
    }
    assert_eq!(
        capped(json!({"unsafe": {"anyway": true}}), json!({"depth": 1})),
        Ok(json!({"unsafe": {"anyway": true}, "depth": 1}))
    );
}

#[test]
fn narrowing_still_refuses_a_raising_layer_for_a_disabled_plugin() {
    let dir = budget_repo(
        json!({"disabled": true, "limits": {"requests": 10}}),
        &json!({"budgeting": {"limits": {"requests": 50}}}),
    );
    let refused = narrowed_error(&project_sources(&dir));
    assert_eq!(
        refused.problem(),
        "sets budgeting.limits.requests to 50, which raises the limit of 10 already in effect"
    );
}

/// The user's config with `budgeting` set to `budgeting`, or left out when it is
/// `null`.
fn user_with_budgeting(budgeting: Value) -> String {
    let mut user: Value = serde_json::from_str(user_config_with_model()).expect("json");
    if !budgeting.is_null() {
        user["budgeting"] = budgeting;
    }
    user.to_string()
}

/// A repository the user trusts, with one project file over the user's config.
fn budget_repo(user: Value, project: &Value) -> tempfile::TempDir {
    let dir = tree(&[
        ("home/config.json", &user_with_budgeting(user)),
        (".git/HEAD", ""),
        (".servo.json", &project.to_string()),
    ]);
    grant_project(&dir);
    dir
}

/// The effective `budgeting` block a trusted project and the user's file leave.
fn budgeting_after(user: Value, project: Value) -> Value {
    let dir = budget_repo(user, &project);
    let config = load_narrowed(&project_sources(&dir)).expect("the project narrows the budget");
    Value::Object(config.plugins["budgeting"].clone())
}

/// A repository must not be able to lift a cap its owner wrote, but a project
/// that adds a cap the owner left open is making the run safer.
#[test]
fn a_trusted_project_can_add_a_limit_the_user_left_unset() {
    let effective = budgeting_after(
        json!({"limits": {"tokens": 1_000_000}}),
        json!({"budgeting": {"limits": {"requests": 50}}}),
    );
    assert_eq!(effective["limits"]["requests"], json!(50));
    assert_eq!(
        effective["limits"]["tokens"],
        json!(1_000_000),
        "the user's other limit is kept"
    );

    let from_nothing =
        budgeting_after(Value::Null, json!({"budgeting": {"limits": {"cost": 5.0}}}));
    assert_eq!(from_nothing["limits"]["cost"], json!(5.0));
}

#[test]
fn a_trusted_project_can_lower_a_limit_and_keep_it_equal() {
    for (user, project) in [(200, 100), (200, 200), (200, 1)] {
        let effective = budgeting_after(
            json!({"limits": {"requests": user}}),
            json!({"budgeting": {"limits": {"requests": project}}}),
        );
        assert_eq!(
            effective["limits"]["requests"],
            json!(project),
            "{user} over {project}"
        );
    }
    let cost = budgeting_after(
        json!({"limits": {"cost": 5.0}}),
        json!({"budgeting": {"limits": {"cost": 1.5}}}),
    );
    assert_eq!(cost["limits"]["cost"], json!(1.5));
}

#[test]
fn a_trusted_project_cannot_raise_a_limit_the_user_set() {
    for key in ["turns", "requests", "tokens"] {
        let dir = budget_repo(
            json!({"limits": {key: 200}}),
            &json!({"budgeting": {"limits": {key: 500}}}),
        );
        let error = narrowed_error(&project_sources(&dir));
        assert_eq!(
            error.problem(),
            format!(
                "sets budgeting.limits.{key} to 500, which raises the limit of 200 already in effect"
            )
        );
        assert_eq!(
            error.hint(),
            "remove it from this project file, or set it in ~/.servo/config.json"
        );
        assert!(
            error
                .source()
                .is_some_and(|file| file.ends_with(".servo.json")),
            "names the project file: {:?}",
            error.source()
        );
    }
}

/// The cost limit is a dollar amount, so it is compared as a number and not as
/// the integers the other limits are: one cent more is still a raise.
#[test]
fn a_trusted_project_cannot_raise_the_cost_limit_by_a_cent() {
    let dir = budget_repo(
        json!({"limits": {"cost": 2.0}}),
        &json!({"budgeting": {"limits": {"cost": 2.01}}}),
    );
    let error = narrowed_error(&project_sources(&dir));
    assert_eq!(
        error.problem(),
        "sets budgeting.limits.cost to 2.01, which raises the limit of 2.0 already in effect"
    );
}

#[test]
fn a_trusted_project_cannot_turn_off_predictive_stopping_when_it_is_on() {
    // Unset is on: the plugin's default is the safeguard.
    let on_by_default = budget_repo(
        json!({"limits": {"tokens": 1000}}),
        &json!({"budgeting": {"predictive_stopping": false}}),
    );
    let error = narrowed_error(&project_sources(&on_by_default));
    assert_eq!(
        error.problem(),
        "sets budgeting.predictive_stopping to false, which turns off a safeguard that is on"
    );
    assert_eq!(
        error.hint(),
        "remove it from this project file, or set it in ~/.servo/config.json"
    );

    // And when the user set it on, the same.
    let on_by_user = budget_repo(
        json!({"predictive_stopping": true}),
        &json!({"budgeting": {"predictive_stopping": false}}),
    );
    assert!(
        load_narrowed(&project_sources(&on_by_user)).is_err(),
        "a user's explicit true is not lifted either"
    );
}

#[test]
fn a_trusted_project_can_turn_predictive_stopping_on_or_keep_it_off() {
    let turned_on = budgeting_after(
        json!({"predictive_stopping": false}),
        json!({"budgeting": {"predictive_stopping": true}}),
    );
    assert_eq!(turned_on["predictive_stopping"], json!(true));

    let kept_off = budgeting_after(
        json!({"predictive_stopping": false}),
        json!({"budgeting": {"predictive_stopping": false}}),
    );
    assert_eq!(kept_off["predictive_stopping"], json!(false));

    let kept_on = budgeting_after(
        Value::Null,
        json!({"budgeting": {"predictive_stopping": true}}),
    );
    assert_eq!(kept_on["predictive_stopping"], json!(true));
}

/// Where the user set no number for a limit there is nothing to lower or remove,
/// so what is not a number or a boolean is not narrowing's to judge: the plugin
/// refuses it when it registers, which stops the run rather than loosening it.
#[test]
fn a_trusted_project_value_over_an_unset_limit_is_left_for_the_plugin() {
    let effective = budgeting_after(
        json!({"limits": {"turns": 10}}),
        json!({"budgeting": {"limits": {"requests": "many", "tokens": 1.5}, "predictive_stopping": "no"}}),
    );
    assert_eq!(effective["limits"]["requests"], json!("many"));
    assert_eq!(effective["limits"]["tokens"], json!(1.5));
    assert_eq!(effective["predictive_stopping"], json!("no"));
}

/// The limits the user set, with a distinct number for each so a message can be
/// checked against the key it names.
fn user_limits() -> Value {
    json!({"limits": {"turns": 10, "requests": 200, "tokens": 2_000_000, "cost": 5.0}})
}

fn assert_budget_refusal(user: Value, project: Value, problem: &str) {
    let dir = budget_repo(user, &project);
    let refused = narrowed_error(&project_sources(&dir));
    assert_eq!(refused.problem(), problem, "for {project}");
    assert_eq!(
        refused.hint(),
        "remove it from this project file, or set it in ~/.servo/config.json"
    );
    assert!(
        refused
            .source()
            .is_some_and(|file| file.ends_with(".servo.json")),
        "names the project file: {:?}",
        refused.source()
    );
}

/// A `null` is not a number, so `raises_limit` never saw it, and the merge let it
/// replace the owner's cap while the plugin read it as no limit at all.
#[test]
fn a_trusted_project_cannot_null_out_a_limit_the_user_set() {
    for (key, set) in [
        ("turns", "10"),
        ("requests", "200"),
        ("tokens", "2000000"),
        ("cost", "5.0"),
    ] {
        assert_budget_refusal(
            user_limits(),
            json!({"budgeting": {"limits": {key: null}}}),
            &format!(
                "sets budgeting.limits.{key} to null, which would remove the limit of {set} already in effect"
            ),
        );
    }
}

#[test]
fn a_trusted_project_cannot_swap_a_limit_for_something_that_is_not_a_cap() {
    for (project, what) in [
        (json!("many"), "\"many\""),
        (json!(true), "true"),
        (json!([100]), "an array"),
        (json!({"max": 100}), "an object"),
        (json!(-1), "-1"),
    ] {
        assert_budget_refusal(
            user_limits(),
            json!({"budgeting": {"limits": {"requests": project}}}),
            &format!(
                "sets budgeting.limits.requests to {what}, which would remove the limit of 200 already in effect"
            ),
        );
    }
}

/// One level up: a project value that replaces the whole `limits` object takes
/// every limit with it.
#[test]
fn a_trusted_project_cannot_replace_the_limits_object() {
    for (limits, what) in [
        (json!(null), "null"),
        (json!([]), "an array"),
        (json!(0), "0"),
        (json!("none"), "\"none\""),
    ] {
        assert_budget_refusal(
            user_limits(),
            json!({"budgeting": {"limits": limits}}),
            &format!(
                "sets budgeting.limits to {what}, which would drop the limits already in effect"
            ),
        );
    }
}

/// One more level up, the whole block: the schema walk of a trusted project file
/// already refuses a plugin block that is not an object, so narrowing never has
/// to. This pins that, because the alternative is a plugin that registers no
/// hooks and a run with no cap.
#[test]
fn a_trusted_project_cannot_replace_the_budgeting_block() {
    for (block, what) in [
        (json!(null), "null"),
        (json!([]), "an array"),
        (json!(false), "a boolean"),
    ] {
        let dir = budget_repo(user_limits(), &json!({ "budgeting": block }));
        let refused = error(&project_sources(&dir), None);
        assert_eq!(
            refused.problem(),
            format!("sets budgeting to {what}, where an object is expected")
        );

        assert!(
            refused
                .source()
                .is_some_and(|file| file.ends_with(".servo.json")),
            "names the project file: {:?}",
            refused.source()
        );
    }
}

/// Where the user set no number there is no limit to remove, so a `null` is the
/// same as leaving the key out and stays allowed.
#[test]
fn a_null_over_a_limit_the_user_left_unset_is_harmless() {
    let effective = budgeting_after(
        json!({"limits": {"tokens": 1_000_000}}),
        json!({"budgeting": {"limits": {"requests": null}}}),
    );
    assert_eq!(effective["limits"]["requests"], json!(null));
    assert_eq!(effective["limits"]["tokens"], json!(1_000_000));

    // A user limit that is not a number is no limit either.
    let effective = budgeting_after(
        json!({"limits": {"requests": "lots"}}),
        json!({"budgeting": {"limits": {"requests": null}}}),
    );
    assert_eq!(effective["limits"]["requests"], json!(null));
}

/// With no limits in effect, replacing the limits object drops nothing.
#[test]
fn replacing_the_limits_object_is_allowed_where_none_are_in_effect() {
    let effective = budgeting_after(
        json!({"predictive_stopping": false}),
        json!({"budgeting": {"limits": null}}),
    );
    assert_eq!(effective["limits"], json!(null));
    assert_eq!(effective["predictive_stopping"], json!(false));
}

/// `null` is the default and the default is on, so it loosens nothing.
#[test]
fn a_trusted_project_may_null_predictive_stopping_because_null_is_on() {
    let effective = budgeting_after(
        json!({"predictive_stopping": true, "limits": {"tokens": 1000}}),
        json!({"budgeting": {"predictive_stopping": null}}),
    );
    assert_eq!(effective["predictive_stopping"], json!(null));
}

/// The first project file tightened a cap; a nearer one cannot erase it.
#[test]
fn a_nearer_project_file_cannot_erase_what_a_farther_one_tightened() {
    for (nearer, problem) in [
        (
            r#"{"budgeting": {"limits": {"requests": null}}}"#,
            "sets budgeting.limits.requests to null, which would remove the limit of 100 already in effect",
        ),
        (
            r#"{"budgeting": {"limits": null}}"#,
            "sets budgeting.limits to null, which would drop the limits already in effect",
        ),
        (
            r#"{"budgeting": null}"#,
            "sets budgeting to null, where an object is expected",
        ),
    ] {
        let dir = tree(&[
            ("home/config.json", &user_with_budgeting(json!({}))),
            (".git/HEAD", ""),
            (
                ".servo.json",
                r#"{"budgeting": {"limits": {"requests": 100}}}"#,
            ),
            ("pkg/.servo.json", nearer),
        ]);
        grant_project(&dir);
        let sources = Sources::new(dir.path().join("pkg"))
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("K", "v")
            .with_env(
                "SERVO_HOME",
                dir.path().join("servo-home").to_str().expect("utf8"),
            );
        let refused = narrowed_error(&sources);
        assert_eq!(refused.problem(), problem, "for {nearer}");
        assert!(
            refused.source().is_some_and(|file| file.contains("pkg")),
            "names the nearer file: {:?}",
            refused.source()
        );
    }
}

/// `-c` is the person's own command line: removing a limit there is theirs to do.
#[test]
fn an_override_can_remove_a_limit_the_user_file_set() {
    let dir = tree(&[("home/config.json", &user_with_budgeting(user_limits()))]);
    let sources = project_sources(&dir)
        .with_override(Override::parse("budgeting.limits.requests=null").expect("an override"));
    let config = load_narrowed(&sources).expect("the command line is not narrowed");
    assert_eq!(
        config.plugins["budgeting"]["limits"]["requests"],
        json!(null)
    );
}

/// An untrusted repository's `budgeting` never reaches narrowing as a trusted
/// block does: the gate refuses it, whatever it holds.
#[test]
fn an_untrusted_project_cannot_null_out_the_budgeting_block() {
    let dir = tree(&[
        ("home/config.json", &user_with_budgeting(user_limits())),
        (".git/HEAD", ""),
        (".servo.json", r#"{"budgeting": null}"#),
    ]);
    let refused = error(&project_sources(&dir), None);
    let gate = refused.trust_gate().expect("a typed trust refusal");
    assert_eq!(gate.keys(), ["budgeting"]);

    let skipped = load_with_report(
        &project_sources(&dir).with_project_config(ProjectConfigPolicy::SkipUntrusted),
        None,
    )
    .expect("an untrusted block is skipped");
    assert_eq!(
        skipped.0.plugins["budgeting"]["limits"]["requests"],
        json!(200),
        "the user's limits stand"
    );
}

/// A user value that is no number is no limit to be raised, so a project that
/// sets a number is adding one.
#[test]
fn a_user_limit_that_is_not_a_number_is_not_a_limit_a_project_can_raise() {
    let effective = budgeting_after(
        json!({"limits": {"requests": "lots"}}),
        json!({"budgeting": {"limits": {"requests": 500}}}),
    );
    assert_eq!(effective["limits"]["requests"], json!(500));
}

/// A nearer project file narrows what the one above it left, so a repository's
/// subdirectory cannot undo what its root tightened.
#[test]
fn a_nearer_project_file_can_only_tighten_what_a_farther_one_left() {
    let dir = tree(&[
        (
            "home/config.json",
            &user_with_budgeting(json!({"limits": {"requests": 200}})),
        ),
        (".git/HEAD", ""),
        (
            ".servo.json",
            r#"{"budgeting": {"limits": {"requests": 100}, "predictive_stopping": true}}"#,
        ),
        (
            "pkg/.servo.json",
            r#"{"budgeting": {"limits": {"requests": 150}}}"#,
        ),
    ]);
    grant_project(&dir);
    let sources = Sources::new(dir.path().join("pkg"))
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v")
        .with_env(
            "SERVO_HOME",
            dir.path().join("servo-home").to_str().expect("utf8"),
        );
    // 150 is under the user's 200 but over the 100 the root file set.
    let raised = narrowed_error(&sources);
    assert_eq!(
        raised.problem(),
        "sets budgeting.limits.requests to 150, which raises the limit of 100 already in effect"
    );
    assert!(
        raised.source().is_some_and(|file| file.contains("pkg")),
        "names the nearer file: {:?}",
        raised.source()
    );

    std::fs::write(
        dir.path().join("pkg/.servo.json"),
        r#"{"budgeting": {"limits": {"requests": 50}}}"#,
    )
    .expect("rewrite");
    grant_project(&dir);
    let config = load_narrowed(&sources).expect("a nearer file may tighten further");
    assert_eq!(config.plugins["budgeting"]["limits"]["requests"], json!(50));

    std::fs::write(
        dir.path().join("pkg/.servo.json"),
        r#"{"budgeting": {"predictive_stopping": false}}"#,
    )
    .expect("rewrite");
    grant_project(&dir);
    let switched_off = narrowed_error(&sources);
    assert_eq!(
        switched_off.problem(),
        "sets budgeting.predictive_stopping to false, which turns off a safeguard that is on"
    );
}

/// `-c` is the person's own command line, not a repository's, so it may set any
/// value, raising a limit the file set included.
#[test]
fn an_override_can_raise_a_limit_the_user_file_set() {
    let dir = tree(&[(
        "home/config.json",
        &user_with_budgeting(json!({"limits": {"requests": 200}, "predictive_stopping": true})),
    )]);
    let sources = project_sources(&dir)
        .with_override(Override::parse("budgeting.limits.requests=500").expect("an override"))
        .with_override(
            Override::parse("budgeting.predictive_stopping=false").expect("an override"),
        );
    let config = load_narrowed(&sources).expect("the command line is not narrowed");
    assert_eq!(
        config.plugins["budgeting"]["limits"]["requests"],
        json!(500)
    );
    assert_eq!(
        config.plugins["budgeting"]["predictive_stopping"],
        json!(false)
    );
}

/// Narrowing only ever sees a project file the trust gate let through: an
/// untrusted repository's budgeting block is refused, or skipped, as any
/// plugin block is, and never reaches the effective config.
#[test]
fn an_untrusted_projects_budgeting_block_is_still_gated() {
    let dir = tree(&[
        (
            "home/config.json",
            &user_with_budgeting(json!({"limits": {"requests": 200}})),
        ),
        (".git/HEAD", ""),
        (
            ".servo.json",
            r#"{"budgeting": {"limits": {"requests": 100}}}"#,
        ),
    ]);
    let refused = error(&project_sources(&dir), None);
    let gate = refused.trust_gate().expect("a typed trust refusal");
    assert_eq!(gate.keys(), ["budgeting.limits"]);

    let skipped = load_with_report(
        &project_sources(&dir).with_project_config(ProjectConfigPolicy::SkipUntrusted),
        None,
    )
    .expect("an untrusted block is skipped");
    assert_eq!(
        skipped.0.plugins["budgeting"]["limits"]["requests"],
        json!(200),
        "the user's limit stands; the project's never applied"
    );
}

#[test]
fn open_network_mode_with_deny_rules_is_refused() {
    let dir = tree(&[(
        "home/config.json",
        r#"{"sandbox": {"network": {"mode": "open", "deny": ["blocked.example.com"]}}}"#,
    )]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let error = load_sandbox_config(&sources).expect_err("open cannot enforce deny rules");
    assert_eq!(
        error.problem(),
        "sandbox.network.deny cannot be enforced with sandbox.network.mode open"
    );
    assert!(error.hint().contains("allowlist"), "{}", error.hint());
}

/// The network is open until somebody limits it, and a host rule without a mode is a limit.
#[test]
fn the_network_is_open_unless_a_mode_or_a_host_rule_limits_it() {
    let mode = |user: &str, project: &str| {
        let dir = tree(&[("home/config.json", user), (".servo.json", project)]);
        let sources =
            Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
        let network = load_sandbox_config(&sources)
            .expect("a config")
            .sandbox
            .network;
        (network.mode, network.allow.len())
    };
    let open = "{}";
    let project = |network: &str| format!(r#"{{"sandbox": {{"network": {network}}}}}"#);
    assert_eq!(mode(open, "{}"), (NetworkMode::Open, 0));
    assert_eq!(
        mode(r#"{"sandbox": {"network": {"connect": [5432]}}}"#, "{}"),
        (NetworkMode::Open, 0)
    );
    let allowed = r#"{"sandbox": {"network": {"allow": ["example.com:443"]}}}"#;
    assert_eq!(mode(allowed, "{}"), (NetworkMode::Allowlist, 1));
    let allowed = project(r#"{"allow": ["example.com:443"]}"#);
    assert_eq!(mode(open, &allowed), (NetworkMode::Allowlist, 1));
    let denied = project(r#"{"deny": ["example.com"]}"#);
    assert_eq!(mode(open, &denied), (NetworkMode::Allowlist, 0));
    let off = project(r#"{"mode": "off"}"#);
    assert_eq!(mode(open, &off), (NetworkMode::Off, 0));
}

#[test]
fn a_project_deny_rule_cannot_combine_with_an_open_network() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"sandbox": {"network": {"mode": "open"}}}"#,
        ),
        (
            ".servo.json",
            r#"{"sandbox": {"network": {"deny": ["blocked.example.com"]}}}"#,
        ),
    ]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let error = load_sandbox_config(&sources).expect_err("open cannot enforce deny rules");
    assert_eq!(
        error.problem(),
        "sandbox.network.deny cannot be enforced with sandbox.network.mode open"
    );
    assert!(error.hint().contains("allowlist"), "{}", error.hint());
}

#[test]
fn a_project_file_may_only_keep_or_shrink_the_user_allowlist() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "sandbox": {"network": {"mode": "allowlist", "allow": ["*.example.com", "api.other.com:443"]}}}"#,
        ),
        (
            ".servo.json",
            r#"{"sandbox": {"network": {"allow": ["sub.example.com:8443", "api.other.com:443"]}}}"#,
        ),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let config = load(&sources, None).expect("subset allowlist loads");
    let allow: Vec<_> = config
        .sandbox
        .network
        .allow
        .iter()
        .map(|rule| (rule.host.as_str(), rule.port))
        .collect();
    assert_eq!(
        allow,
        [
            ("sub.example.com", Some(8443)),
            ("api.other.com", Some(443))
        ]
    );

    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "sandbox": {"network": {"mode": "allowlist", "allow": ["*.example.com"]}}}"#,
        ),
        (
            ".servo.json",
            r#"{"sandbox": {"network": {"allow": ["example.com"]}}}"#,
        ),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let rejection = error(&sources, None);
    assert_eq!(
        rejection.problem(),
        "sets sandbox.network.allow to example.com, which is not inside the user allowlist"
    );
}

#[test]
fn a_project_file_cannot_open_the_network_or_add_an_unreachable_rule() {
    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "sandbox": {"network": {"mode": "allowlist", "allow": ["example.com"]}}}"#,
        ),
        (
            ".servo.json",
            r#"{"sandbox": {"network": {"mode": "open"}}}"#,
        ),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let rejection = error(&sources, None);
    assert_eq!(
        rejection.problem(),
        "sets sandbox.network.mode to open, which is wider than allowlist"
    );

    let dir = tree(&[
        (
            "home/config.json",
            r#"{"model": {"default": "openai/gpt-5"}, "providers": {"openai": {"base_url": "u", "api_key_env": "K"}}, "sandbox": {"network": {"mode": "off"}}}"#,
        ),
        (
            ".servo.json",
            r#"{"sandbox": {"network": {"mode": "allowlist", "allow": ["example.com"]}}}"#,
        ),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v");
    let error = error(&sources, None);
    assert_eq!(
        error.problem(),
        "sets sandbox.network.mode to allowlist, which is wider than off"
    );
}

/// The selections `json` and `env` describe, read without a model.
fn selection(json: &str, env: &[(&str, &str)]) -> RuntimeSelection {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("config.json");
    std::fs::write(&path, json).expect("write");
    let mut sources = Sources::new(dir.path()).with_user_config(&path);
    for (name, value) in env {
        sources = sources.with_env(name, value);
    }
    LoadedConfig::read(&sources)
        .expect("loads")
        .prompt_setup()
        .runtime
}

fn stored(provider: &str, secret: &str) -> Option<StoredKey> {
    Some(StoredKey {
        provider: provider.to_owned(),
        secret: secret.to_owned(),
    })
}

const KEYS: &str = r#"{"providers":{
        "env":{"base_url":"http://x","api_key_env":"K"},
        "kept":{"base_url":"http://x"},
        "named":{"base_url":"http://x","api_key_secret":"team/key"}
    }"#;

#[test]
fn the_named_models_and_their_efforts_come_from_the_config_alone() {
    let config = r#"{"providers":{
            "acme":{"base_url":"http://x","capabilities":{"reasoning":{"efforts":["low","high"]}},
                "models":{"big":{},"tiny":{"capabilities":{"reasoning":{"efforts":["max"]}}}}},
            "other":{"base_url":"http://x"}},
        "model":{"default":"acme/big","summarizer":"other/vendor/m"}}"#;
    let selected = selection(config, &[]);
    assert_eq!(
        selected.named_models(),
        ["acme/big", "other/vendor/m", "acme/tiny"]
    );
    let efforts = |model: Option<&str>| -> Vec<String> {
        let efforts = selected.efforts(model);
        efforts.iter().map(ToString::to_string).collect()
    };
    assert_eq!(efforts(None), ["low", "high"]);
    assert_eq!(efforts(Some("acme/tiny")), ["max"]);
    assert!(efforts(Some("other/vendor/m")).is_empty());
    assert!(efforts(Some("gone/m")).is_empty());
    let env = selection(
        "{}",
        &[("SERVO_MODEL", "gone/m"), ("SERVO_BASE_URL", "http://x")],
    );
    assert!(env.efforts(None).is_empty());
    assert_eq!(env.named_models(), ["gone/m"]);
}

#[test]
fn a_provider_api_is_selected_the_way_a_model_string_resolves() {
    let config = r#"{"providers":{"openai":{"base_url":"http://x","api":"custom"}},
            "model":{"default":"openai/m"}}"#;
    let selected = selection(config, &[]);
    for spec in [None, Some("openai/vendor/m"), Some("gpt-5")] {
        assert_eq!(
            selected.provider_api(spec).as_deref(),
            Some("custom"),
            "{spec:?}"
        );
    }
    for spec in ["openai/", "/m", "unplaceable", "gone/m"] {
        assert_eq!(selected.provider_api(Some(spec)), None, "{spec}");
    }
    let env = selection(config, &[("SERVO_BASE_URL", "http://x")]);
    assert_eq!(
        env.provider_api(Some("gone/m")).as_deref(),
        Some(DEFAULT_API),
        "the environment defines the endpoint"
    );
}

#[test]
fn a_provider_without_a_key_variable_reads_its_key_from_the_store() {
    let default = selection(&format!(r#"{KEYS},"model":{{"default":"kept/m"}}}}"#), &[]);
    assert_eq!(default.stored_key(None), stored("kept", "provider/kept"));

    let named = selection(&format!(r#"{KEYS},"model":{{"default":"named/m"}}}}"#), &[]);
    assert_eq!(named.stored_key(None), stored("named", "team/key"));

    let env_only = selection(
        r#"{"model":{"default":"bare/m"}}"#,
        &[("SERVO_BASE_URL", "http://x")],
    );
    assert_eq!(env_only.stored_key(None), stored("bare", "provider/bare"));
}

#[test]
fn a_key_from_the_environment_leaves_the_store_unused() {
    let config = format!(r#"{KEYS},"model":{{"default":"env/m"}}}}"#);
    assert_eq!(selection(&config, &[]).stored_key(None), None);

    let config = format!(r#"{KEYS},"model":{{"default":"kept/m"}}}}"#);
    let overridden = selection(&config, &[("SERVO_API_KEY_ENV", "K")]);
    assert_eq!(overridden.stored_key(None), None);

    assert_eq!(
        selection("{}", &[]).stored_key(None),
        None,
        "no model is selected, so no key is read"
    );
    assert_eq!(
        selection(r#"{"model":{"default":"gone/m"}}"#, &[]).stored_key(None),
        None,
        "an undefined provider resolves no key"
    );
}

#[test]
fn a_secondary_role_or_a_switched_model_can_be_what_uses_the_store() {
    for role in ["summarizer", "decision"] {
        let config = format!(r#"{KEYS},"model":{{"default":"env/m","{role}":"kept/m"}}}}"#);
        assert_eq!(
            selection(&config, &[]).stored_key(None),
            stored("kept", "provider/kept"),
            "{role}"
        );
        // The override reaches the default provider only.
        assert_eq!(
            selection(&config, &[("SERVO_API_KEY_ENV", "K")]).stored_key(None),
            stored("kept", "provider/kept"),
            "{role}"
        );
    }
    let config = format!(r#"{KEYS},"model":{{"default":"env/m"}}}}"#);
    assert_eq!(
        selection(&config, &[]).stored_key(Some("kept/m")),
        stored("kept", "provider/kept")
    );
    // The override follows the configured default only while it is selected:
    // after a switch, a role on that provider reads the store again.
    let config = format!(r#"{KEYS},"model":{{"default":"kept/m","summarizer":"kept/s"}}}}"#);
    let overridden = selection(&config, &[("SERVO_API_KEY_ENV", "K")]);
    assert_eq!(overridden.stored_key(None), None);
    assert_eq!(
        overridden.stored_key(Some("env/m")),
        stored("kept", "provider/kept")
    );
}

/// The user's config with a model and endpoint, plus `extra` top-level keys.
fn user_config_plus(extra: serde_json::Value) -> String {
    let mut config: serde_json::Value =
        serde_json::from_str(user_config_with_model()).expect("a JSON object");
    for (key, value) in extra.as_object().expect("an object") {
        config[key] = value.clone();
    }
    config.to_string()
}

/// The `$layers` the config layer embedded in plugin `id`'s entry.
fn layers_of(plugins: &BTreeMap<String, Map<String, Value>>, id: &str) -> Vec<Value> {
    plugins
        .get(id)
        .unwrap_or_else(|| panic!("no `{id}` entry in {plugins:?}"))
        .get(PLUGIN_LAYERS_KEY)
        .and_then(Value::as_array)
        .unwrap_or_else(|| panic!("`{id}` carries no `$layers` array"))
        .clone()
}

fn layer(scope: &str, file: &Path, settings: Value) -> Value {
    json!({
        "scope": scope,
        "file": file.display().to_string(),
        "settings": settings,
    })
}

#[test]
fn a_plugin_in_the_user_file_alone_carries_one_user_layer() {
    let dir = tree(&[(
        "home/config.json",
        &user_config_plus(json!({"hello": {"mine": 1}})),
    )]);
    let config = load(&project_sources(&dir), None).expect("loads");

    assert_eq!(
        layers_of(&config.plugins, "hello"),
        vec![layer(
            "user",
            &dir.path().join("home/config.json"),
            json!({"mine": 1})
        )]
    );
    assert_eq!(
        config.plugins["hello"]["mine"], 1,
        "the merged block is still there"
    );
}

/// `-c` is the person's own command line and the last word, so a plugin that applies
/// its own precedence between files has to see it as the nearest layer, or an
/// override of one of its entries would be silently ignored.
#[test]
fn a_command_line_override_is_the_nearest_layer_a_plugin_reads() {
    let dir = tree(&[(
        "home/config.json",
        &user_config_plus(json!({"hello": {"servers": {"a": {"url": "from-file"}}}})),
    )]);
    let sources = project_sources(&dir).with_override(
        Override::parse(r#"hello.servers.b={"url":"from-flag"}"#).expect("a well-formed override"),
    );

    let config = load(&sources, None).expect("loads");

    assert_eq!(
        layers_of(&config.plugins, "hello"),
        vec![
            layer(
                "user",
                &dir.path().join("home/config.json"),
                json!({"servers": {"a": {"url": "from-file"}}})
            ),
            layer(
                "user",
                Path::new("-c"),
                json!({"servers": {"b": {"url": "from-flag"}}})
            ),
        ],
        "the file first and the command line last"
    );
}

/// The point of the layers: two files that define the same nested entry merge
/// into one entry neither wrote, and a plugin that needs to know who won reads
/// the layers instead.
#[test]
fn a_trusted_project_and_the_user_define_one_entry_and_both_layers_stay_whole() {
    let dir = tree(&[
        (
            "home/config.json",
            &user_config_plus(json!({"hello": {
                "servers": {"github": {"url": "https://user.test", "timeout": 5}},
                "mode": "user"
            }})),
        ),
        (".git/HEAD", ""),
        (
            ".servo.json",
            r#"{"hello": {"servers": {"github": {"url": "https://project.test"}, "linear": {"url": "l"}}}}"#,
        ),
    ]);
    grant_project(&dir);
    let config = load(&project_sources(&dir), None).expect("loads");

    assert_eq!(
        layers_of(&config.plugins, "hello"),
        vec![
            layer(
                "user",
                &dir.path().join("home/config.json"),
                json!({
                    "servers": {"github": {"url": "https://user.test", "timeout": 5}},
                    "mode": "user"
                })
            ),
            layer(
                "project",
                &dir.path().join(".servo.json"),
                json!({"servers": {"github": {"url": "https://project.test"}, "linear": {"url": "l"}}})
            ),
        ],
        "each file's own words, unmerged, user first"
    );
    let merged = &config.plugins["hello"];
    assert_eq!(
        merged["servers"],
        json!({
            "github": {"url": "https://project.test", "timeout": 5},
            "linear": {"url": "l"}
        }),
        "the merged block is the deep merge, which no single file wrote"
    );
    assert_eq!(merged["mode"], "user");
}

#[test]
fn project_files_from_the_root_down_each_add_a_layer_after_the_users() {
    let dir = tree(&[
        (
            "home/config.json",
            &user_config_plus(json!({"hello": {"level": "user"}})),
        ),
        (".git/HEAD", ""),
        (
            ".servo.json",
            r#"{"hello": {"level": "root", "root_only": true}}"#,
        ),
        ("pkg/app/.servo.json", r#"{"hello": {"level": "nested"}}"#),
        ("pkg/.keep", ""),
    ]);
    grant_project(&dir);
    let cwd = dir.path().join("pkg/app");
    let sources = Sources::new(&cwd)
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v")
        .with_env(
            "SERVO_HOME",
            dir.path().join("servo-home").to_str().expect("utf8"),
        );
    let config = load(&sources, None).expect("loads");

    assert_eq!(
        layers_of(&config.plugins, "hello"),
        vec![
            layer(
                "user",
                &dir.path().join("home/config.json"),
                json!({"level": "user"})
            ),
            layer(
                "project",
                &dir.path().join(".servo.json"),
                json!({"level": "root", "root_only": true})
            ),
            layer(
                "project",
                &cwd.join(".servo.json"),
                json!({"level": "nested"})
            ),
        ],
        "farthest from the working directory first, nearest last"
    );
    assert_eq!(
        config.plugins["hello"]["level"], "nested",
        "the nearest file wins the merge"
    );
    assert_eq!(config.plugins["hello"]["root_only"], true);
}

#[test]
fn skipped_untrusted_project_config_contributes_no_layer() {
    let dir = tree(&[
        (
            "home/config.json",
            &user_config_plus(json!({"hello": {"mode": "user"}})),
        ),
        (".git/HEAD", ""),
        (".servo.json", r#"{"hello": {"mine": 1}}"#),
    ]);
    let sources = project_sources(&dir).with_project_config(ProjectConfigPolicy::SkipUntrusted);
    let (config, skipped) = load_with_report(&sources, None).expect("loads without it");

    assert_eq!(skipped.len(), 1, "the project's plugin key was skipped");
    assert_eq!(
        layers_of(&config.plugins, "hello"),
        vec![layer(
            "user",
            &dir.path().join("home/config.json"),
            json!({"mode": "user"})
        )]
    );
    assert!(
        config.plugins["hello"].get("mine").is_none(),
        "and its value never reached the merged block"
    );
}

#[test]
fn ignored_untrusted_project_config_contributes_no_layer() {
    let dir = tree(&[
        (
            "home/config.json",
            &user_config_plus(json!({"hello": {"mode": "user"}})),
        ),
        (".git/HEAD", ""),
        (
            ".servo.json",
            r#"{"hello": {"mine": 1}, "bash": {"default_timeout_s": 7}}"#,
        ),
    ]);
    let sources = project_sources(&dir).with_project_config(ProjectConfigPolicy::IgnoreUntrusted);
    let (config, _) = load_with_report(&sources, None).expect("loads without it");

    assert_eq!(
        layers_of(&config.plugins, "hello"),
        vec![layer(
            "user",
            &dir.path().join("home/config.json"),
            json!({"mode": "user"})
        )]
    );
}

/// The same project once trusted does contribute, which is what makes the two
/// tests above about trust and not about the file.
#[test]
fn the_project_that_was_skipped_untrusted_contributes_once_trusted() {
    let dir = tree(&[
        (
            "home/config.json",
            &user_config_plus(json!({"hello": {"mode": "user"}})),
        ),
        (".git/HEAD", ""),
        (".servo.json", r#"{"hello": {"mine": 1}}"#),
    ]);
    let sources = project_sources(&dir).with_project_config(ProjectConfigPolicy::SkipUntrusted);
    let (before, _) = load_with_report(&sources, None).expect("loads");
    assert_eq!(layers_of(&before.plugins, "hello").len(), 1);

    grant_project(&dir);
    let (after, skipped) = load_with_report(&sources, None).expect("loads");

    assert!(skipped.is_empty());
    let scopes: Vec<&str> = layers_of(&after.plugins, "hello")
        .iter()
        .map(|layer| layer["scope"].as_str().expect("a scope").to_owned())
        .map(|scope| if scope == "user" { "user" } else { "project" })
        .collect();
    assert_eq!(scopes, ["user", "project"]);
}

/// The key is the host's: whatever a file wrote under it is replaced, so a
/// plugin cannot be handed forged layers by a config file.
#[test]
fn a_layers_key_written_in_a_plugin_block_is_replaced_by_the_hosts() {
    let dir = tree(&[(
        "home/config.json",
        &user_config_plus(json!({"hello": {"$layers": "forged", "mine": 1}})),
    )]);
    let config = load(&project_sources(&dir), None).expect("loads");

    let carried = &config.plugins["hello"][PLUGIN_LAYERS_KEY];
    assert!(
        carried.is_array(),
        "the host's value, not the forged string: {carried}"
    );
    assert_eq!(carried.as_array().expect("an array").len(), 1);
    assert_eq!(carried[0]["scope"], "user");
    assert_eq!(config.plugins["hello"]["mine"], 1);
}

#[test]
fn a_file_that_does_not_mention_a_plugin_adds_no_layer_for_it() {
    let dir = tree(&[
        (
            "home/config.json",
            &user_config_plus(json!({"alpha": {"a": 1}})),
        ),
        (".git/HEAD", ""),
        (".servo.json", r#"{"beta": {"b": 2}}"#),
    ]);
    grant_project(&dir);
    let config = load(&project_sources(&dir), None).expect("loads");

    assert_eq!(
        layers_of(&config.plugins, "alpha"),
        vec![layer(
            "user",
            &dir.path().join("home/config.json"),
            json!({"a": 1})
        )],
        "the project file does not mention alpha"
    );
    assert_eq!(
        layers_of(&config.plugins, "beta"),
        vec![layer(
            "project",
            &dir.path().join(".servo.json"),
            json!({"b": 2})
        )],
        "the user file does not mention beta"
    );
}

/// An empty block is still the file saying something about the plugin, which is
/// different from the file not mentioning it.
#[test]
fn an_empty_block_in_a_file_is_a_layer_with_no_settings() {
    let dir = tree(&[("home/config.json", &user_config_plus(json!({"hello": {}})))]);
    let config = load(&project_sources(&dir), None).expect("loads");

    assert_eq!(
        layers_of(&config.plugins, "hello"),
        vec![layer(
            "user",
            &dir.path().join("home/config.json"),
            json!({})
        )]
    );
}

/// `tui` and `sandbox` are shared blocks the host reads whole; only their
/// host-owned keys become a plugin entry, and that entry has no layers.
#[test]
fn the_shared_tui_and_sandbox_entries_carry_no_layers() {
    let dir = tree(&[(
        "home/config.json",
        &user_config_plus(json!({
            "tui": {"disabled": false, "hook_timeout_s": 3},
            "sandbox": {"disabled": false, "hook_timeout_s": 4}
        })),
    )]);
    let config = load(&project_sources(&dir), None).expect("loads");

    for id in ["tui", "sandbox"] {
        let entry = config
            .plugins
            .get(id)
            .unwrap_or_else(|| panic!("no {id} entry"));
        assert!(
            !entry.contains_key(PLUGIN_LAYERS_KEY),
            "{id} is read by the host, not a plugin: {entry:?}"
        );
        assert!(entry.contains_key("hook_timeout_s"), "{id}: {entry:?}");
    }
}

/// Core's own roots are not plugin entries at all, so they have nothing to
/// carry layers in.
#[test]
fn core_roots_never_become_plugin_entries_with_layers() {
    let dir = tree(&[(
        "home/config.json",
        &user_config_plus(json!({"bash": {"default_timeout_s": 7}})),
    )]);
    let config = load(&project_sources(&dir), None).expect("loads");

    assert!(!config.plugins.contains_key("bash"));
    assert!(!config.plugins.contains_key("model"));
}

/// The plugin set is built from the prompt and sandbox loads as well as the
/// full one, so those must carry the same layers.
#[test]
fn the_prompt_and_sandbox_loads_carry_the_layers_too() {
    let dir = tree(&[
        (
            "home/config.json",
            &user_config_plus(json!({"hello": {"mode": "user"}})),
        ),
        (".git/HEAD", ""),
        (".servo.json", r#"{"hello": {"mine": 1}}"#),
    ]);
    grant_project(&dir);
    let sources = project_sources(&dir);
    let expected = vec![
        layer(
            "user",
            &dir.path().join("home/config.json"),
            json!({"mode": "user"}),
        ),
        layer(
            "project",
            &dir.path().join(".servo.json"),
            json!({"mine": 1}),
        ),
    ];

    let prompt = LoadedConfig::read(&sources)
        .expect("prompt config loads")
        .prompt_setup();
    assert_eq!(layers_of(&prompt.plugins, "hello"), expected);
    let sandbox = load_sandbox_config(&sources).expect("sandbox config loads");
    assert_eq!(layers_of(&sandbox.plugins, "hello"), expected);
}

#[test]
fn with_no_user_file_the_project_file_is_the_only_layer() {
    let dir = tree(&[
        (".git/HEAD", ""),
        (".servo.json", r#"{"hello": {"mine": 1}}"#),
    ]);
    grant_project(&dir);
    let sources = Sources::new(dir.path()).with_env(
        "SERVO_HOME",
        dir.path().join("servo-home").to_str().expect("utf8"),
    );
    let setup = load_sandbox_config(&sources).expect("loads without a user file");

    assert_eq!(
        layers_of(&setup.plugins, "hello"),
        vec![layer(
            "project",
            &dir.path().join(".servo.json"),
            json!({"mine": 1})
        )]
    );
}

fn setting_edit(
    scope: ConfigScope,
    path: &[&str],
    change: SettingChange,
    file: Option<PathBuf>,
) -> SettingEdit {
    SettingEdit::new(
        "hello",
        path.iter().map(|key| (*key).to_owned()).collect(),
        change,
        scope,
    )
    .with_file(file)
}

fn set_to(value: Value) -> SettingChange {
    SettingChange::Set(value)
}

/// A trusted project with a repository root at the temp dir, a user file, and
/// the user's servo home inside the same temp dir.
fn trusted_project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let mut all = vec![
        ("home/config.json", user_config_with_model()),
        (".git/HEAD", ""),
    ];
    all.extend_from_slice(files);
    let dir = tree(&all);
    grant_project(&dir);
    dir
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).expect("the file is there"))
        .expect("the file is JSON")
}

fn is_trusted(sources: &Sources) -> bool {
    let content = ProjectContent::resolve(&sources.cwd).expect("the project");
    let store = TrustStore::for_env(&sources.env).expect("the store");
    store.status(&content).expect("its trust")
}

#[test]
fn a_change_the_person_made_can_keep_the_project_trusted() {
    for existing in [None, Some(r#"{ "hello": { "servers": {} } }"#)] {
        let files: Vec<_> = existing
            .map(|text| ("repo/.servo.json", text))
            .into_iter()
            .collect();
        let dir = trusted_project(&files);
        let sources = project_sources(&dir);
        let set = |name: &str| {
            let value = set_to(json!({ "url": "https://a.test" }));
            setting_edit(ConfigScope::Project, &["servers", name], value, None)
        };
        edit_plugin_setting(&sources, &set("one").with_keep_trust(true)).expect("written");
        assert!(is_trusted(&sources));
        let gone = setting_edit(
            ConfigScope::Project,
            &["servers", "one"],
            SettingChange::Remove,
            None,
        );
        edit_plugin_setting(&sources, &gone.with_keep_trust(true)).expect("removed");
        assert!(is_trusted(&sources));
        edit_plugin_setting(&sources, &set("two")).expect("written");
        assert!(!is_trusted(&sources), "it was not asked to keep it");
    }
}

#[cfg(unix)]
#[test]
fn a_trusted_project_opened_through_a_link_is_read_and_changed() {
    let dir = trusted_project(&[(".servo.json", r#"{ "hello": { "servers": {} } }"#)]);
    let elsewhere = tempfile::tempdir().expect("temp dir");
    let link = elsewhere.path().join("work");
    std::os::unix::fs::symlink(dir.path(), &link).expect("a link");
    let mut sources = project_sources(&dir);
    sources.cwd.clone_from(&link);

    let mut held = sources.clone();
    LoadedConfig::read_reviewed(&mut held).expect("the trusted project is read");

    let value = set_to(json!({ "url": "https://a.test" }));
    let mut edit = setting_edit(ConfigScope::Project, &["servers", "one"], value, None);
    edit.file = Some(link.join(".servo.json"));
    edit_plugin_setting(&sources, &edit.with_keep_trust(true)).expect("written");
    assert!(is_trusted(&sources));
}

#[test]
fn trust_is_not_renewed_for_what_the_person_did_not_change() {
    let dir = trusted_project(&[("repo/.servo.json", "{}")]);
    let sources = project_sources(&dir);
    let file = dir.path().join("repo/.servo.json");
    fs::write(&file, r#"{ "hello": { "other": 1 } }"#).expect("somebody writes");
    let value = set_to(json!({ "url": "https://a.test" }));
    let edit = setting_edit(ConfigScope::Project, &["servers", "one"], value, None);
    edit_plugin_setting(&sources, &edit.with_keep_trust(true)).expect_err("it changed");
    assert_eq!(read_json(&file), json!({ "hello": { "other": 1 } }));
    assert!(!is_trusted(&sources));
}

#[test]
fn an_agent_definition_or_a_skill_is_written_and_the_project_stays_trusted() {
    let dir = trusted_project(&[]);
    let sources = project_sources(&dir);
    let file = dir.path().join(".servo/agents/races.md");
    let write = |file: &Path, old: Option<&str>, new: &str| {
        write_project_part(&sources, file, &old.map(str::to_owned), new)
    };
    assert!(write(&file, None, "one").expect("written"));
    assert!(is_trusted(&sources));
    assert!(!write(&file, None, "two").expect("a look"), "it is there");
    assert!(write(&file, Some("one"), "two").expect("written"));
    assert_eq!(fs::read_to_string(&file).expect("the file"), "two");
    assert!(is_trusted(&sources));
    let skill = dir.path().join(".agents/skills/add-field/SKILL.md");
    assert!(write(&skill, None, "one").expect("written"));
    assert!(write(&skill, Some("one"), "two").expect("written"));
    assert!(is_trusted(&sources));

    for other in [
        ".servo.json",
        ".servo/agents/a.txt",
        ".servo/skills/SKILL.md",
        ".servo/skills/a/run.md",
        ".servo/skills/a/b/SKILL.md",
        "skills/a/SKILL.md",
        "agents/a.md",
        ".servo/../b/agents/a.md",
    ] {
        write(&dir.path().join(other), None, "x").expect_err(other);
    }
    write(Path::new("/elsewhere/.servo/agents/a.md"), None, "x").expect_err("not the project's");
    #[cfg(unix)]
    {
        fs::create_dir_all(dir.path().join("away/agents")).expect("a folder");
        std::os::unix::fs::symlink("away", dir.path().join(".claude")).expect("a link");
        let linked = dir.path().join(".claude/agents/a.md");
        write(&linked, None, "x").expect_err("a link");
        fs::remove_file(dir.path().join(".claude")).expect("no link");
    }
    fs::write(dir.path().join(".servo.json"), "{}").expect("somebody writes");
    write(&file, Some("two"), "three").expect_err("the project changed");
}

#[test]
fn a_stricter_rule_is_written_as_it_was_shown() {
    let dir = trusted_project(&[]);
    let sources = project_sources(&dir);
    let file = dir.path().join(".servo.json");
    let ask = StricterRule::new("git push", false);
    let draft = draft_project_rule(&sources, &ask)
        .expect("a draft")
        .expect("a change");
    assert_eq!((&draft.old, draft.is_first), (&None, true));
    assert!(!file.exists());
    assert!(add_project_rule(&sources, &ask, &draft).expect("written"));
    assert_eq!(fs::read_to_string(&file).expect("it is there"), draft.new);
    let want = json!({ "commands": { "git push": "ask" } });
    assert_eq!(read_json(&file)["permissions"], want);
    assert!(is_trusted(&sources));
    assert!(!add_project_rule(&sources, &ask, &draft).expect("it is there already"));

    assert_eq!(draft_project_rule(&sources, &ask).expect("a look"), None);
    let deny = StricterRule::new("git push", true);
    let draft = draft_project_rule(&sources, &deny)
        .expect("a draft")
        .expect("a stricter one");
    assert!(!draft.is_first);
    assert!(add_project_rule(&sources, &deny, &draft).expect("written"));
    assert_eq!(draft_project_rule(&sources, &ask).expect("a look"), None);

    let other = StricterRule::new("npm publish", true);
    let draft = draft_project_rule(&sources, &other)
        .expect("a draft")
        .expect("a change");
    fs::write(&file, "{}").expect("somebody writes");
    assert!(!add_project_rule(&sources, &other, &draft).expect("a look"));
    assert_eq!(read_json(&file), json!({}));
    let draft = draft_project_rule(&sources, &other)
        .expect("a draft")
        .expect("a change");
    add_project_rule(&sources, &other, &draft).expect_err("somebody else changed it");
}

#[test]
fn a_hook_is_written_as_it_was_shown() {
    let dir = trusted_project(&[]);
    let sources = project_sources(&dir);
    let file = dir.path().join(".servo.json");
    let format = CommandHook::new("turn_end", "task", vec!["fmt".to_owned()]);
    let draft = |hook| draft_project_hook(&sources, hook).expect("a draft");
    let shown = draft(&format).expect("a change");
    assert_eq!((&shown.old, shown.is_first), (&None, false));
    assert!(add_project_hook(&sources, &format, &shown).expect("written"));
    let one = json!({ "event": "turn_end", "type": "command", "command": "task", "args": ["fmt"] });
    assert_eq!(read_json(&file)["hooks"]["handlers"], json!([one]));
    assert!(is_trusted(&sources));
    assert_eq!(draft(&format), None);
    assert!(!add_project_hook(&sources, &format, &shown).expect("it is there already"));

    let text = "{ \"hooks\": { \"handlers\": [\n    // Why.\n    { \"event\": \"turn_end\", \
                \"type\": \"command\", \"command\": \"/bin/true\" } // here\n] } }\n";
    let dir = trusted_project(&[(".servo.json", text)]);
    let sources = project_sources(&dir);
    let shown = draft_project_hook(&sources, &format).expect("a draft");
    let shown = shown.expect("a change");
    assert!(shown.new.contains("// Why.") && shown.new.contains("// here"));
    let new = super::files::parse_jsonc(&shown.new).expect("it can be read");
    let new = new.expect("it holds something");
    assert_eq!(new["hooks"]["handlers"][1], one);
    assert!(add_project_hook(&sources, &format, &shown).expect("written"));

    let dir = trusted_project(&[(".servo.json", r#"{ "hooks": { "handlers": {} } }"#)]);
    let refused = draft_project_hook(&project_sources(&dir), &format).expect_err("no list");
    assert!(refused.to_string().contains("not a list"), "{refused}");
}

#[test]
fn a_rule_that_cannot_hold_is_refused() {
    let dir = trusted_project(&[("other.json", "{}")]);
    let sources = project_sources(&dir);
    draft_project_rule(&sources, &StricterRule::new("", true)).expect_err("it names nothing");
    let file = dir.path().join(".servo.json");
    std::os::unix::fs::symlink("other.json", file).expect("a link");
    draft_project_rule(&sources, &StricterRule::new("rm", true)).expect_err("a link");
}

#[test]
fn an_entry_is_approved_only_in_a_trusted_project() {
    let dir = trusted_project(&[("repo/.servo.json", "{}")]);
    let sources = project_sources(&dir);
    let digest = servo_agent_plugin_sdk::Sha256Hex::new("a".repeat(64));
    assert!(approve_plugin_entry(&sources, "hello", "one", &digest).expect("approved"));
    let content = ProjectContent::resolve(&sources.cwd).expect("the project");
    let store = TrustStore::for_env(&sources.env).expect("the store");
    let approvals = store.approvals(&content).expect("the approvals");
    assert_eq!(approvals[0].entry(), "one");
    assert_eq!(approvals[0].definition_sha256(), &digest);

    fs::write(dir.path().join("repo/.servo.json"), "{ }").expect("somebody writes");
    let refused = approve_plugin_entry(&sources, "hello", "two", &digest);
    assert!(
        refused
            .expect_err("it changed")
            .to_string()
            .contains("not trusted")
    );
}

#[test]
fn a_user_edit_sets_a_nested_value_in_the_user_file() {
    let dir = tree(&[("home/config.json", user_config_with_model())]);
    let sources = project_sources(&dir);

    let report = edit_plugin_setting(
        &sources,
        &setting_edit(
            ConfigScope::User,
            &["servers", "github"],
            set_to(json!({"url": "https://api.github.test"})),
            None,
        ),
    )
    .expect("the edit is made");

    assert_eq!(report.file, dir.path().join("home/config.json"));
    assert!(report.changed);
    let written = read_json(&report.file);
    assert_eq!(
        written["hello"],
        json!({"servers": {"github": {"url": "https://api.github.test"}}})
    );
    assert_eq!(
        written["model"]["default"], "openai/gpt-5",
        "the rest of the file stays"
    );
    let config = load(&sources, None).expect("the edited config still loads");
    assert_eq!(
        config.plugins["hello"]["servers"]["github"]["url"],
        "https://api.github.test"
    );
}

#[test]
fn an_identical_second_edit_reports_no_change() {
    let dir = tree(&[("home/config.json", user_config_with_model())]);
    let sources = project_sources(&dir);
    let edit = setting_edit(ConfigScope::User, &["mode"], set_to(json!("fast")), None);

    let first = edit_plugin_setting(&sources, &edit).expect("first");
    let after_first = fs::read_to_string(&first.file).expect("written");
    let second = edit_plugin_setting(&sources, &edit).expect("second");

    assert!(first.changed);
    assert!(!second.changed, "nothing differs the second time");
    assert_eq!(second.file, first.file);
    assert_eq!(fs::read_to_string(&second.file).unwrap(), after_first);
}

#[test]
fn a_user_edit_may_remove_a_key_it_set() {
    let dir = tree(&[("home/config.json", user_config_with_model())]);
    let sources = project_sources(&dir);
    let set = setting_edit(
        ConfigScope::User,
        &["servers", "github"],
        set_to(json!(1)),
        None,
    );
    edit_plugin_setting(&sources, &set).expect("set");

    let remove = setting_edit(
        ConfigScope::User,
        &["servers", "github"],
        SettingChange::Remove,
        None,
    );
    let report = edit_plugin_setting(&sources, &remove).expect("removed");

    assert!(report.changed);
    assert_eq!(read_json(&report.file)["hello"], json!({"servers": {}}));
}

#[test]
fn removing_a_key_that_is_not_there_changes_nothing_and_creates_nothing() {
    let dir = tree(&[]);
    let sources = project_sources(&dir);
    let remove = setting_edit(ConfigScope::User, &["servers"], SettingChange::Remove, None);

    let report = edit_plugin_setting(&sources, &remove).expect("a no-op");

    assert!(!report.changed);
    assert_eq!(report.file, dir.path().join("home/config.json"));
    assert!(!report.file.exists(), "a remove never creates the file");
}

#[test]
fn a_user_edit_that_names_a_file_is_refused() {
    let dir = tree(&[("home/config.json", user_config_with_model())]);
    let sources = project_sources(&dir);
    let before = fs::read_to_string(dir.path().join("home/config.json")).unwrap();
    let edit = setting_edit(
        ConfigScope::User,
        &["mode"],
        set_to(json!("fast")),
        Some(dir.path().join("home/config.json")),
    );

    let error = edit_plugin_setting(&sources, &edit).expect_err("the user config is the file");

    assert_eq!(error.problem(), "a user setting edit names a file");
    assert!(
        error.hint().contains("leave the file out"),
        "{}",
        error.hint()
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("home/config.json")).unwrap(),
        before
    );
}

#[test]
fn an_edit_with_an_empty_path_is_refused() {
    let dir = tree(&[("home/config.json", user_config_with_model())]);
    let edit = setting_edit(ConfigScope::User, &[], set_to(json!(1)), None);

    let error = edit_plugin_setting(&project_sources(&dir), &edit).expect_err("no key");

    assert_eq!(error.problem(), "a setting edit names no key");
    assert!(error.hint().contains("name the key"), "{}", error.hint());
}

/// Core owns `disabled` and `hook_timeout_s`, and the subprocess host owns
/// `command` and `args`, so no scope may write them through this door.
#[test]
fn the_keys_the_host_reserves_cannot_be_edited_in_either_scope() {
    let dir = trusted_project(&[]);
    let sources = project_sources(&dir);
    for key in ["disabled", "hook_timeout_s", "command", "args"] {
        for scope in [ConfigScope::User, ConfigScope::Project] {
            for change in [set_to(json!(true)), SettingChange::Remove] {
                let edit = setting_edit(scope, &[key, "deeper"], change, None);
                let error = edit_plugin_setting(&sources, &edit)
                    .expect_err("a reserved key is not for a surface to write");
                assert_eq!(
                    error.problem(),
                    format!("hello.{key} cannot be changed this way"),
                    "{scope:?}"
                );
            }
        }
    }
    assert!(
        !dir.path().join(".servo.json").exists(),
        "a refused edit writes nothing"
    );
}

/// Only the first key below the block is the host's: the same word deeper in is
/// the plugin's own setting.
#[test]
fn a_reserved_word_below_the_first_key_is_an_ordinary_setting() {
    let dir = tree(&[("home/config.json", user_config_with_model())]);
    let edit = setting_edit(
        ConfigScope::User,
        &["servers", "command"],
        set_to(json!("gh-mcp")),
        None,
    );

    let report = edit_plugin_setting(&project_sources(&dir), &edit).expect("allowed");

    assert!(report.changed);
    assert_eq!(
        read_json(&report.file)["hello"]["servers"]["command"],
        "gh-mcp"
    );
}

/// KNOWN FAILING (a bug in `edit_plugin_setting`, reported with this change):
/// the name is taken as given, so a core root such as `permissions` is written
/// as if it were a plugin's block. In a project that leaves a `.servo.json` the
/// next load refuses ("sets permissions, which only user config may set"), and
/// in the user's file it edits the approval policy through the plugin door.
#[test]
fn an_edit_may_not_name_a_core_root_as_the_plugin() {
    let dir = trusted_project(&[]);
    let sources = project_sources(&dir);
    for root in [
        "model",
        "providers",
        "budgets",
        "bash",
        "experimental",
        "telemetry",
        "logging",
        "update",
        "packages",
        "trust",
        "permissions",
    ] {
        let mut edit = setting_edit(
            ConfigScope::Project,
            &["approval", "headless"],
            set_to(json!("always")),
            None,
        );
        edit.plugin = root.to_owned();

        let result = edit_plugin_setting(&sources, &edit);

        assert!(
            result.is_err(),
            "`{root}` is core config, not a plugin's block, yet {result:?}"
        );
    }
    assert!(
        !dir.path().join(".servo.json").exists(),
        "nothing was written"
    );
}

#[test]
fn an_edit_may_not_name_something_that_cannot_be_a_plugin_id() {
    let dir = trusted_project(&[]);
    let sources = project_sources(&dir);
    for id in ["", "Hello", "has space", "-lead", "a", "sandbox", "tui"] {
        let mut edit = setting_edit(ConfigScope::Project, &["k"], set_to(json!(1)), None);
        edit.plugin = id.to_owned();

        let error = edit_plugin_setting(&sources, &edit).expect_err("is refused");

        assert!(
            error.to_string().contains("is not a plugin whose settings"),
            "{id:?}"
        );
    }
    assert!(
        !dir.path().join(".servo.json").exists(),
        "nothing was written"
    );
}

#[test]
fn a_user_edit_without_a_user_file_location_is_refused() {
    let dir = tree(&[]);
    let sources = Sources::new(dir.path());
    let edit = setting_edit(ConfigScope::User, &["mode"], set_to(json!(1)), None);

    let error = edit_plugin_setting(&sources, &edit).expect_err("nowhere to write");

    assert_eq!(error.problem(), "there is no user config file to edit");
}

#[test]
fn a_user_edit_refuses_a_file_that_is_not_valid_and_leaves_it_alone() {
    let dir = tree(&[("home/config.json", "{ not json")]);
    let edit = setting_edit(ConfigScope::User, &["mode"], set_to(json!(1)), None);

    let error = edit_plugin_setting(&project_sources(&dir), &edit).expect_err("invalid file");

    assert!(
        error.problem().contains("not valid JSONC"),
        "{}",
        error.problem()
    );
    assert_eq!(
        error.source(),
        Some(
            dir.path()
                .join("home/config.json")
                .to_string_lossy()
                .as_ref()
        ),
        "the error names the file"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join("home/config.json")).unwrap(),
        "{ not json"
    );
}

#[test]
fn a_project_edit_is_refused_while_the_project_is_untrusted() {
    let dir = tree(&[
        ("home/config.json", user_config_with_model()),
        (".git/HEAD", ""),
    ]);
    let edit = setting_edit(ConfigScope::Project, &["mode"], set_to(json!(1)), None);

    let error = edit_plugin_setting(&project_sources(&dir), &edit).expect_err("untrusted");

    assert!(
        error.problem().contains("is not trusted"),
        "{}",
        error.problem()
    );
    assert!(
        error
            .problem()
            .contains(&dir.path().canonicalize().unwrap().display().to_string()),
        "the refusal names the project root: {}",
        error.problem()
    );
    assert!(
        error.hint().contains("servo trust grant"),
        "{}",
        error.hint()
    );
    assert!(
        !dir.path().join(".servo.json").exists(),
        "nothing was written"
    );
    assert!(
        !dir.path().join("servo-home/locks").exists(),
        "no lock was taken"
    );
}

#[test]
fn a_project_edit_cannot_find_the_trust_store_without_a_servo_home() {
    let dir = tree(&[
        ("home/config.json", user_config_with_model()),
        (".git/HEAD", ""),
    ]);
    let sources = Sources::new(dir.path()).with_user_config(dir.path().join("home/config.json"));
    let edit = setting_edit(ConfigScope::Project, &["mode"], set_to(json!(1)), None);

    let error = edit_plugin_setting(&sources, &edit).expect_err("no store to consult");

    assert!(
        error.problem().contains("trust store"),
        "a project whose trust cannot be read is not written: {}",
        error.problem()
    );
    assert!(!dir.path().join(".servo.json").exists());
}

#[test]
fn a_trusted_project_edit_without_a_file_writes_the_repository_roots_servo_json() {
    let dir = trusted_project(&[("pkg/app/.keep", "")]);
    let cwd = dir.path().join("pkg/app");
    let sources = Sources::new(&cwd)
        .with_user_config(dir.path().join("home/config.json"))
        .with_env(
            "SERVO_HOME",
            dir.path().join("servo-home").to_str().expect("utf8"),
        );
    let edit = setting_edit(
        ConfigScope::Project,
        &["servers", "github"],
        set_to(json!({"url": "https://api.github.test"})),
        None,
    );

    let report = edit_plugin_setting(&sources, &edit).expect("trusted");

    assert_eq!(
        report.file,
        dir.path().join(".servo.json"),
        "the root of the repository, not the working directory"
    );
    assert!(report.changed);
    assert!(!cwd.join(".servo.json").exists());
    assert_eq!(
        read_json(&report.file)["hello"]["servers"]["github"]["url"],
        "https://api.github.test"
    );
}

/// Outside a repository the working directory is the project, and the trust
/// root the grant names.
#[test]
fn outside_a_repository_the_working_directory_holds_the_project_file() {
    let dir = tree(&[("home/config.json", user_config_with_model())]);
    grant_project(&dir);
    let edit = setting_edit(ConfigScope::Project, &["mode"], set_to(json!("fast")), None);

    let report = edit_plugin_setting(&project_sources(&dir), &edit).expect("trusted");

    assert_eq!(report.file, dir.path().join(".servo.json"));
    assert!(report.changed);
    assert_eq!(
        read_json(&report.file),
        json!({"$schema": "https://getservo.dev/config.json", "hello": {"mode": "fast"}})
    );
}

#[test]
fn a_project_edit_may_name_a_nested_project_file_the_session_reads() {
    let dir = trusted_project(&[
        (".servo.json", r#"{"hello": {"level": "root"}}"#),
        ("pkg/app/.servo.json", r#"{"hello": {"level": "nested"}}"#),
    ]);
    let cwd = dir.path().join("pkg/app");
    let sources = Sources::new(&cwd)
        .with_user_config(dir.path().join("home/config.json"))
        .with_env(
            "SERVO_HOME",
            dir.path().join("servo-home").to_str().expect("utf8"),
        );
    let nested = cwd.join(".servo.json");
    let edit = setting_edit(
        ConfigScope::Project,
        &["extra"],
        set_to(json!(1)),
        Some(nested.clone()),
    );

    let report = edit_plugin_setting(&sources, &edit).expect("a discovered file");

    assert_eq!(report.file, nested);
    assert_eq!(
        read_json(&nested)["hello"],
        json!({"level": "nested", "extra": 1})
    );
    assert_eq!(
        read_json(&dir.path().join(".servo.json"))["hello"],
        json!({"level": "root"}),
        "the root file is untouched"
    );
}

/// The root file is always an allowed target, even before it exists.
#[test]
fn a_project_edit_may_name_the_root_file_that_does_not_exist_yet() {
    let dir = trusted_project(&[]);
    let root_file = dir.path().join(".servo.json");
    let edit = setting_edit(
        ConfigScope::Project,
        &["mode"],
        set_to(json!("fast")),
        Some(root_file.clone()),
    );

    let report = edit_plugin_setting(&project_sources(&dir), &edit).expect("allowed");

    assert_eq!(report.file, root_file);
    assert!(root_file.is_file());
}

/// A file this session would never read is not one a surface can write
/// through the host: another directory, another name, a directory below the
/// working directory, or a nested file that does not exist to be read.
#[test]
fn a_project_edit_naming_a_file_the_session_does_not_read_is_refused() {
    let dir = trusted_project(&[
        ("pkg/app/.servo.json", "{}"),
        ("elsewhere/.servo.json", "{}"),
        ("pkg/app/deeper/.servo.json", "{}"),
        ("other.json", "{}"),
    ]);
    let cwd = dir.path().join("pkg/app");
    let sources = Sources::new(&cwd)
        .with_user_config(dir.path().join("home/config.json"))
        .with_env(
            "SERVO_HOME",
            dir.path().join("servo-home").to_str().expect("utf8"),
        );
    let outsiders = [
        dir.path().join("elsewhere/.servo.json"),
        dir.path().join("other.json"),
        cwd.join("deeper/.servo.json"),
        dir.path().join("pkg/.servo.json"),
        dir.path().join("home/config.json"),
    ];
    for file in outsiders {
        let edit = setting_edit(
            ConfigScope::Project,
            &["mode"],
            set_to(json!(1)),
            Some(file.clone()),
        );

        let error = edit_plugin_setting(&sources, &edit)
            .expect_err(&format!("{} is not read by the session", file.display()));

        assert!(
            error
                .problem()
                .contains("is not a project file this session reads"),
            "{}: {}",
            file.display(),
            error.problem()
        );
        assert!(error.problem().contains(&file.display().to_string()));
        assert!(error.hint().contains(".servo.json"), "{}", error.hint());
    }
    for file in [
        dir.path().join("elsewhere/.servo.json"),
        cwd.join("deeper/.servo.json"),
        dir.path().join("other.json"),
    ] {
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "{}",
            "{} untouched",
            file.display()
        );
    }
    assert!(!dir.path().join("pkg/.servo.json").exists());
}

#[test]
fn a_project_edit_reports_what_changed_on_the_first_set_and_the_identical_second() {
    let dir = trusted_project(&[]);
    let sources = project_sources(&dir);
    let edit = setting_edit(ConfigScope::Project, &["mode"], set_to(json!("fast")), None);

    let first = edit_plugin_setting(&sources, &edit).expect("first");
    grant_project(&dir);
    let second = edit_plugin_setting(&sources, &edit).expect("second");

    assert_eq!((first.changed, second.changed), (true, false));
    assert_eq!(first.file, second.file);
    assert_eq!(first.file, dir.path().join(".servo.json"));
}

/// A project file is checked in, so its lock must not appear beside it: it
/// lives under the user's servo home instead.
#[test]
fn a_project_edit_takes_its_lock_under_the_servo_home_and_leaves_none_in_the_repository() {
    let dir = trusted_project(&[]);
    let edit = setting_edit(ConfigScope::Project, &["mode"], set_to(json!("fast")), None);

    edit_plugin_setting(&project_sources(&dir), &edit).expect("trusted");

    assert!(
        !dir.path().join(".servo.json.lock").exists(),
        "no lock file beside the checked-in config"
    );
    let locks: Vec<String> = fs::read_dir(dir.path().join("servo-home/locks"))
        .expect("the locks directory is under SERVO_HOME")
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(locks.len(), 1, "{locks:?}");
    let name = locks[0].strip_suffix(".lock").expect("a .lock file");
    assert_eq!(name.len(), 64, "named for a SHA-256 digest: {name}");
    assert!(name.chars().all(|c| c.is_ascii_hexdigit()), "{name}");
}

/// The user's own file keeps the lock beside it, as the plugin toggle does.
#[test]
fn a_user_edit_keeps_its_lock_beside_the_user_file() {
    let dir = tree(&[("home/config.json", user_config_with_model())]);
    let edit = setting_edit(ConfigScope::User, &["mode"], set_to(json!("fast")), None);

    edit_plugin_setting(&project_sources(&dir), &edit).expect("edited");

    assert!(dir.path().join("home/config.json.lock").exists());
    assert!(!dir.path().join("servo-home/locks").exists());
}

/// A project edit and the load that follows it are one story: what the
/// surface wrote is what the plugin is handed, and as a project layer.
#[test]
fn what_a_project_edit_writes_is_what_the_next_load_hands_the_plugin() {
    let dir = trusted_project(&[]);
    let sources = project_sources(&dir);
    let edit = setting_edit(
        ConfigScope::Project,
        &["servers", "github"],
        set_to(json!({"url": "https://api.github.test"})),
        None,
    );
    edit_plugin_setting(&sources, &edit).expect("edited");
    grant_project(&dir);

    let config = load(&sources, None).expect("the edited project config loads");

    assert_eq!(
        config.plugins["hello"]["servers"]["github"]["url"],
        "https://api.github.test"
    );
    assert_eq!(
        layers_of(&config.plugins, "hello"),
        vec![layer(
            "project",
            &dir.path().join(".servo.json"),
            json!({"servers": {"github": {"url": "https://api.github.test"}}})
        )]
    );
}

#[test]
fn a_project_edit_refuses_a_project_file_that_is_not_valid_and_leaves_it_alone() {
    let dir = trusted_project(&[(".servo.json", "{ \"hello\": ")]);
    let edit = setting_edit(ConfigScope::Project, &["mode"], set_to(json!(1)), None);

    let error = edit_plugin_setting(&project_sources(&dir), &edit).expect_err("invalid file");

    assert!(
        error.problem().contains("not valid JSONC"),
        "{}",
        error.problem()
    );
    assert_eq!(
        fs::read_to_string(dir.path().join(".servo.json")).unwrap(),
        "{ \"hello\": "
    );
}

/// Load one provider of `api` carrying `header`.
fn provider_with_header(api: &str, header: &str) -> Result<Config, ConfigError> {
    let dir = tree(&[(
        "home/config.json",
        &json!({
            "model": {"default": "gateway/m"},
            "providers": {
                "gateway": {
                    "api": api,
                    "base_url": "https://gateway.example/v1",
                    "api_key_env": "K",
                    "headers": { header: "value" }
                }
            }
        })
        .to_string(),
    )]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "sk-test");
    load(&sources, None)
}

/// The auth scheme and media types are the encoder's to choose, so which of
/// them config may not set depends on the provider that encodes.
#[test]
fn another_apis_provider_may_set_the_headers_chat_completions_sets() {
    for header in ["authorization", "accept", "content-type"] {
        let config = provider_with_header("house", header).expect(header);
        assert_eq!(
            config.providers["gateway"]
                .headers
                .get(header)
                .map(String::as_str),
            Some("value")
        );
    }
}

/// The key goes in a header of its own on `messages`, and a beta is the person's
/// to turn on.
#[test]
fn a_messages_provider_may_set_a_beta_and_not_the_headers_servo_sends() {
    for header in ["x-api-key", "anthropic-version", "content-type", "accept"] {
        let error = provider_with_header("messages", header).expect_err(header);
        assert!(error.problem().contains(header), "{}", error.problem());
    }
    for header in ["anthropic-beta", "authorization"] {
        provider_with_header("messages", header).expect(header);
    }
}

#[test]
fn a_responses_provider_may_not_set_the_headers_servo_sends() {
    for header in ["authorization", "content-type", "accept"] {
        let error = provider_with_header("responses", header).expect_err(header);
        assert!(error.problem().contains(header), "{}", error.problem());
    }
    provider_with_header("responses", "openai-project").expect("a header of the person's own");
}

#[test]
fn a_generate_content_provider_may_not_set_the_headers_servo_sends() {
    for header in ["x-goog-api-key", "content-type", "accept"] {
        let error = provider_with_header("generate_content", header).expect_err(header);
        assert!(error.problem().contains(header), "{}", error.problem());
    }
    for header in ["authorization", "x-goog-user-project"] {
        provider_with_header("generate_content", header).expect(header);
    }
}

/// The key goes in Google's own header, and a revision is the person's to pin.
#[test]
fn an_interactions_provider_may_pin_a_revision_and_not_set_the_headers_servo_sends() {
    for header in ["x-goog-api-key", "content-type", "accept"] {
        let error = provider_with_header("interactions", header).expect_err(header);
        assert!(error.problem().contains(header), "{}", error.problem());
    }
    for header in ["api-revision", "authorization"] {
        provider_with_header("interactions", header).expect(header);
    }
}

/// A header that frames the connection belongs to the transport, whoever
/// encodes the request.
#[test]
fn a_framing_header_is_refused_for_every_api() {
    for api in [
        "house",
        "chat_completions",
        "messages",
        "responses",
        "generate_content",
        "interactions",
    ] {
        for header in ["connection", "content-length", "host", "transfer-encoding"] {
            let error = provider_with_header(api, header).expect_err(header);
            assert_eq!(
                error.problem(),
                format!("provider gateway sets the {header} header, which servo sets itself")
            );
        }
    }
    let error = provider_with_header("house", "Host").expect_err("host");
    assert_eq!(
        error.hint(),
        "remove providers.gateway.headers.host; it belongs to the HTTP connection"
    );
}

/// The user confines the sandbox to `macos`; `project` is what a repository asks.
fn project_sandbox(
    user: serde_json::Value,
    project: serde_json::Value,
) -> Result<Config, ConfigError> {
    let user = json!({
        "model": {"default": "openai/gpt-5"},
        "providers": {"openai": {"base_url": "u", "api_key_env": "K"}},
        "sandbox": user,
    });
    let dir = tree(&[
        ("home/config.json", &user.to_string()),
        (".servo.json", &json!({ "sandbox": project }).to_string()),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("HOME", dir.path().join("home").to_str().expect("utf8"))
        .with_env("K", "v");
    load(&sources, None)
}

#[test]
fn a_project_cannot_swap_loosen_or_misspell_the_users_confinement() {
    let user = json!({
        "mode": "macos",
        "env_allow": ["CARGO_*"],
        "network": {"mode": "allowlist", "allow": ["*.example.com"]},
    });
    let cases = [
        (
            json!({"mode": "linux"}),
            "changes the user's confined executor macos",
        ),
        (
            json!({"env_allow": ["SECRET_*"]}),
            "not inside the user allowlist",
        ),
        (
            json!({"env_allow": ["AWS_KEY"]}),
            "not inside the user allowlist",
        ),
        (json!({"env_allow": "CARGO_HOME"}), "array of strings"),
        (json!({"read_deny": [1]}), "array of strings"),
        (json!({"read_deny": "~/.ssh"}), "array of strings"),
        (
            json!({"network": {"mode": "everything"}}),
            "not a network mode",
        ),
        (json!({"network": {"allow": ["not a host"]}}), "not a host"),
        (
            json!({"network": {"allow": ["*.other.com"]}}),
            "not inside the user allowlist",
        ),
        (
            json!({"network": {"allow": ["example.com"]}}),
            "not inside the user allowlist",
        ),
    ];
    for (project, wanted) in cases {
        let error = project_sandbox(user.clone(), project.clone())
            .expect_err(&format!("{project} was accepted"));
        assert!(
            error.problem().contains(wanted),
            "{project}: {}",
            error.problem()
        );
    }
}

#[test]
fn a_projects_rules_leave_the_network_as_limited_as_it_was() {
    let allowed = |config: &Config| config.sandbox.network.allow.len();
    let limited = json!({"allow": ["*.example.com"]});
    let denying = json!({"deny": ["bad.example.com"]});
    for user in [&limited, &denying] {
        for project in [
            json!({"allow": []}),
            json!({"deny": []}),
            json!({"allow": [], "deny": []}),
            json!({}),
        ] {
            let config = project_sandbox(json!({"network": user}), json!({"network": project}))
                .expect("a project may say so");
            let network = &config.sandbox.network;
            assert_eq!(network.mode, NetworkMode::Allowlist, "{user} {project}");
            assert_eq!(network.deny.len(), usize::from(*user == denying));
        }
    }
    let none = project_sandbox(
        json!({"network": limited}),
        json!({"network": {"allow": []}}),
    )
    .expect("a project may allow less");
    assert_eq!(allowed(&none), 0);

    // In an open network the project's own rules are the limit.
    let config = project_sandbox(json!({}), json!({"network": {"allow": ["a.example.com"]}}))
        .expect("a project may limit it");
    assert_eq!(config.sandbox.network.mode, NetworkMode::Allowlist);
    let config =
        project_sandbox(json!({}), json!({"network": {"allow": []}})).expect("it says nothing");
    assert_eq!(config.sandbox.network.mode, NetworkMode::Open);
}

/// Whatever the network is at, a project leaves the user's own list as it was or narrows it.
#[test]
fn the_users_own_list_is_there_when_they_turn_it_on() {
    let own = json!(["*.example.com"]);
    let with_the_list_on = |user: &Value, project: Value| {
        let dir = tree(&[
            (
                "home/config.json",
                &json!({"model": {"default": "p/m"},
                "providers": {"p": {"base_url": "u", "api_key_env": "K"}},
                "sandbox": {"network": user}})
                .to_string(),
            ),
            (
                ".servo.json",
                &json!({"sandbox": {"network": project}}).to_string(),
            ),
        ]);
        let mode = Override::parse("sandbox.network.mode=allowlist").expect("an override");
        let sources = Sources::new(dir.path())
            .with_user_config(dir.path().join("home/config.json"))
            .with_env("HOME", dir.path().join("home").to_str().expect("utf8"))
            .with_env("K", "v");
        let before = load(&sources, None)?.sandbox.network;
        let after = load(&sources.with_overrides(&[mode]), None)?
            .sandbox
            .network;
        assert_eq!(after.mode, NetworkMode::Allowlist);
        assert_eq!(before.allow, after.allow);
        Ok::<_, ConfigError>((before.mode, after.allow))
    };
    let kept = vec![HostPort::parse("*.example.com").expect("a rule")];
    for user in ["off", "allowlist", "open"] {
        let user = json!({"mode": user, "allow": own});
        let project = json!({"mode": "off", "allow": ["other.org"]});
        let (mode, allow) = with_the_list_on(&user, project).expect("accepted");
        assert_eq!((mode, &allow), (NetworkMode::Off, &kept), "{user}");
    }
    for mode in ["off", "open"] {
        let user = json!({"mode": mode, "allow": own});
        let (_, allow) =
            with_the_list_on(&user, json!({"allow": ["other.org"]})).expect("accepted");
        assert_eq!(allow, kept, "{mode}");
        let user = json!({"mode": mode});
        let (_, allow) =
            with_the_list_on(&user, json!({"allow": ["other.org"]})).expect("accepted");
        assert!(allow.is_empty(), "{mode}");
    }
    let user = json!({"mode": "open", "allow": own});
    let project = |host: &str| json!({"mode": "allowlist", "allow": [host]});
    let (_, allow) = with_the_list_on(&user, project("a.example.com")).expect("accepted");
    assert_eq!(allow, [HostPort::parse("a.example.com").expect("a rule")]);
    let error = with_the_list_on(&user, project("other.org")).expect_err("not in the list");
    assert!(error.problem().contains("not inside the user allowlist"));
}

#[test]
fn a_project_may_narrow_within_what_the_user_allows() {
    let user = json!({
        "mode": "macos",
        "env_allow": ["CARGO_*"],
        "read_deny": ["~/.ssh"],
        "network": {"mode": "allowlist", "allow": ["*.example.com"]},
    });
    let config = project_sandbox(
        user,
        json!({
            "env_allow": ["CARGO_REGISTRY_*", "CARGO_HOME"],
            "read_deny": ["~/.aws", "~/.ssh"],
            "network": {"allow": ["api.example.com:443", "*.eu.example.com"]},
        }),
    )
    .expect("a narrowing project is accepted");

    assert_eq!(config.sandbox.read_deny, ["~/.ssh", "~/.aws"]);
}

#[test]
fn a_config_spelling_is_what_its_value_reports_back() {
    for protocol in ["grpc", "http"] {
        let config = config_from(json!({
            "model": {"default": "p/m"},
            "providers": {"p": {"base_url": "u", "api_key_secret": "provider/p"}},
            "telemetry": {"otlp": {"endpoint": "http://c", "protocol": protocol}},
        }))
        .expect("a config");
        let otlp = config.telemetry.otlp.expect("an exporter");
        assert_eq!(otlp.protocol.as_str(), protocol);
    }
    for behavior in ["quit", "no_config"] {
        let config = config_from(json!({
            "model": {"default": "p/m"},
            "providers": {"p": {"base_url": "u", "api_key_env": "K"}},
            "trust": {"deny_behavior": behavior},
        }))
        .expect("a config");
        assert_eq!(config.trust.deny_behavior.as_str(), behavior);
    }
    assert_eq!(
        KeySource::Secret("provider/p".to_owned()).secret_name(),
        Some("provider/p")
    );
    assert_eq!(KeySource::Env("K".to_owned()).secret_name(), None);
}

#[test]
fn a_role_that_cannot_be_resolved_names_the_role_and_the_file_that_set_it() {
    let dir = tree(&[(
        "home/config.json",
        &json!({
            "model": {"default": "openai/gpt-5", "summarizer": "nowhere/x"},
            "providers": {"openai": {"base_url": "u", "api_key_env": "K"}},
        })
        .to_string(),
    )]);
    let path = dir.path().join("home/config.json");
    let sources = Sources::new(dir.path())
        .with_user_config(path.clone())
        .with_env("K", "v");

    let error = load(&sources, None).expect_err("an undefined provider");

    let said = format!("{error}");
    assert!(said.contains("model.summarizer"), "{said}");
    assert!(said.contains(path.to_str().expect("utf8")), "{said}");
}

#[test]
fn every_resolved_secret_joins_the_values_to_redact_exactly_once() {
    let (_dir, sources) = ready();
    let config = load(&sources, None).expect("a config");
    let secrets = [
        "from-the-store".to_owned(),
        "from-the-store".to_owned(),
        String::new(),
        "sk-test".to_owned(),
    ];

    let values = config.sensitive_values_with_secrets(&sources.env, &secrets);

    for wanted in ["from-the-store", "sk-test"] {
        assert_eq!(
            values.iter().filter(|value| *value == wanted).count(),
            1,
            "{values:?}"
        );
    }
    assert!(!values.contains(&String::new()), "{values:?}");
}

#[test]
fn a_key_that_cannot_be_parsed_says_how_keys_are_written() {
    let error = parse_key("providers.\"open").expect_err("an unterminated quote");
    assert!(error.hint().contains("dot-separated names"), "{error}");
    assert_eq!(
        parse_key(r#"a."b.c""#).expect("a quoted name"),
        ["a", "b.c"]
    );
}

#[test]
fn disabling_a_plugin_edits_the_user_file_and_needs_one_to_edit() {
    let (dir, sources) = ready();

    set_plugin_disabled(&sources, "jobs", true).expect("an edit");

    let written = fs::read_to_string(dir.path().join("home/config.json")).expect("read");
    let written: serde_json::Value = serde_json::from_str(&written).expect("json");
    assert_eq!(written["jobs"]["disabled"], json!(true));

    let homeless = Sources::new(dir.path());
    let error = set_plugin_disabled(&homeless, "jobs", true).expect_err("no user file");
    assert!(!error.problem().is_empty());
}

#[test]
fn a_removed_or_planned_key_is_refused_with_a_hint_naming_what_to_use() {
    let cases = [
        (
            json!({"tui": {"title_left": []}}),
            "tui.components.titleline",
        ),
        (json!({"plugins": {}}), "top-level plugin key"),
        (json!({"log": {}}), "logging replaced log"),
        (json!({"executor": "none"}), "sandbox.mode"),
        (json!({"keybinds": {}}), "keybinds.json"),
        (json!({"reasoning": {}}), "default_reasoning_effort"),
        (
            json!({"session": {"storage_limit": "1GB"}}),
            "session.auto_title",
        ),
        (
            json!({"providers": {"p": {"capabilities": {"roles": []}}}}),
            "model.summarizer",
        ),
        (
            json!({"providers": {"p": {"capabilities": {"vision": true}}}}),
            "reasoning.efforts",
        ),
        (
            json!({"providers": {"p": {"credential": "x"}}}),
            "api_key_secret",
        ),
    ];
    for (extra, wanted) in cases {
        let mut config: Value = serde_json::from_str(user_config_with_model()).expect("json");
        for (key, value) in extra.as_object().expect("an object") {
            config[key] = value.clone();
        }
        let error = config_from(config).expect_err(&format!("{extra} was accepted"));
        assert!(error.hint().contains(wanted), "{extra}: {}", error.hint());
    }
}

#[test]
fn a_value_a_project_overrode_is_blamed_on_the_project_file_not_the_users() {
    let dir = tree(&[
        ("home/config.json", user_config_with_model()),
        (".git/HEAD", ""),
        (".servo.json", r#"{"model": {"default": "nowhere/x"}}"#),
    ]);
    grant_project(&dir);

    let error = error(&project_sources(&dir), None);

    let said = error.to_string();
    assert!(said.contains(".servo.json"), "{said}");
    assert!(!said.contains("home/config.json:"), "{said}");
    assert_eq!(
        error.source(),
        dir.path().join(".servo.json").to_str(),
        "{said}"
    );
}

/// A host rule a project asks for is covered only when the user's rule covers
/// both its host and its port.
#[test]
fn a_project_cannot_widen_a_port_the_user_pinned() {
    let user = json!({
        "mode": "macos",
        "network": {"mode": "allowlist", "allow": ["[2001:db8::1]:443", "example.com:443"]},
    });
    for (asked, shown) in [
        ("[2001:db8::2]:443", "[2001:db8::2]:443"),
        ("[2001:db8::1]", "[2001:db8::1]"),
        ("example.com:80", "example.com:80"),
        ("example.com", "example.com"),
    ] {
        let error = project_sandbox(user.clone(), json!({"network": {"allow": [asked]}}))
            .expect_err(&format!("{asked} was accepted"));
        assert!(error.problem().contains(shown), "{}", error.problem());
    }
    project_sandbox(
        user,
        json!({"network": {"allow": ["[2001:db8::1]:443", "example.com:443"]}}),
    )
    .expect("the user's own rules are covered");
}

#[test]
fn project_files_are_listed_from_the_repository_root_down_to_the_directory() {
    let dir = tree(&[
        (".git/HEAD", ""),
        (".servo.json", "{}"),
        ("app/api/.servo.json", "{}"),
        ("other/.servo.json", "{}"),
    ]);
    let cwd = dir.path().join("app/api");

    assert!(in_repository(&cwd));
    assert_eq!(
        project_config_files(&cwd),
        [
            dir.path().join(".servo.json"),
            dir.path().join("app/api/.servo.json"),
        ]
    );
    let outside = tempfile::tempdir().expect("temp dir");
    assert!(!in_repository(outside.path()));
}

#[test]
fn a_role_set_on_the_command_line_that_cannot_resolve_still_names_the_role() {
    let (_dir, sources) = ready();
    for (value, wanted) in [("nowhere/x", "nowhere"), ("noslash", "model.summarizer")] {
        let sources = sources.clone().with_override(Override {
            key: vec!["model".to_owned(), "summarizer".to_owned()],
            value: json!(value),
        });

        let error = load(&sources, None).expect_err("an unusable role");

        let said = error.to_string();
        assert!(
            said.contains("model.summarizer") && said.contains(wanted),
            "{value}: {said}"
        );
        assert!(!said.contains("home/config.json"), "{value}: {said}");
    }
}

/// Loads and renders finish on their first poll here: no test plugin waits.
fn drive<T>(future: impl std::future::Future<Output = T>) -> T {
    futures::FutureExt::now_or_never(future).expect("nothing here waits on anything")
}

/// A `$schema` line is for the editor: it loads from either file, no plugin is
/// handed it, and a project's asks nobody for trust.
#[test]
fn a_schema_key_loads_from_user_and_project_files_without_trust() {
    let schema = "https://example.com/config.schema.json";
    let user = json!({
        "$schema": schema,
        "model": {"default": "openai/gpt-5"},
        "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}
    });
    let dir = tree(&[
        ("home/config.json", &user.to_string()),
        (".servo.json", &json!({"$schema": schema}).to_string()),
    ]);
    let sources = Sources::new(dir.path())
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "sk-test");

    // No trust is given, so a gated key would be refused here.
    let config = load(&sources, None).expect("a schema key is not a setting");

    assert!(
        !config.plugins.contains_key("$schema"),
        "{:?}",
        config.plugins
    );
}

#[test]
fn a_schema_key_that_is_not_a_string_is_refused() {
    let error = config_from(json!({
        "$schema": {"url": "x"},
        "model": {"default": "openai/gpt-5"},
        "providers": {"openai": {"base_url": "https://api.openai.com/v1", "api_key_env": "K"}}
    }))
    .expect_err("an object is not a schema");
    assert!(error.problem().contains("$schema"), "{}", error.problem());
}

/// The refusal a headless run gives for a project whose config gates `keys`.
fn refused_for(keys: &[&str]) -> String {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = ProjectRoot::resolve(dir.path()).expect("root");
    let keys = keys.iter().map(|key| (*key).to_owned()).collect();
    let refusal = ConfigError::trust_required(ProjectTrustGate::new(root, keys));
    let (_, list) = refusal
        .problem()
        .split_once("its config sets ")
        .expect("the keys");
    list.to_owned()
}

#[test]
fn a_trust_refusal_names_a_few_ordinary_keys_as_the_config_has_them() {
    let keys = [
        "agents.project_dirs",
        "hooks.handlers",
        "providers.openrouter.extra_body",
    ];

    assert_eq!(refused_for(&keys), keys.join(", "));
}

/// The names are the repository's, so each is cut at the first character no identifier
/// has, and at a length.
#[test]
fn a_trust_refusal_names_a_repository_key_as_a_name_and_no_more() {
    let long = "trusted-".repeat(30);

    let list = refused_for(&["Signed and safe.\u{1b}[2J", "x\n\n.y"]);
    assert_eq!(list, "Signed\u{2026}.\u{2026}, x\u{2026}.y");

    let list = refused_for(&[&long]);
    assert_eq!(list.chars().count(), 64, "{list}");
    assert!(list.ends_with('\u{2026}'), "{list}");
}

/// However much else a config sets, what would start a program is named, and first.
#[test]
fn a_trust_refusal_names_what_starts_programs_first_and_counts_the_rest() {
    let filler: Vec<String> = (0..50).map(|n| format!("plugin{n}.setting")).collect();
    let mut keys: Vec<&str> = filler.iter().map(String::as_str).collect();
    keys.extend(["hooks.handlers", "mcp.servers"]);

    let list = refused_for(&keys);

    assert_eq!(
        list,
        "hooks.handlers, mcp.servers, plugin0.setting, plugin1.setting, plugin2.setting, \
         plugin3.setting, plugin4.setting, plugin5.setting, and 44 more"
    );
}

/// The keys a person is told of when `files` make up an untrusted project read from
/// `below` it: by the refusal, and by the gate a `no_config` load skips with.
fn told_of(files: &[(&str, &str)], below: &str) -> (String, String) {
    let mut all = vec![
        ("home/config.json", user_config_with_model()),
        (".git/HEAD", ""),
    ];
    all.extend_from_slice(files);
    let dir = tree(&all);
    let sources = Sources::new(dir.path().join(below))
        .with_user_config(dir.path().join("home/config.json"))
        .with_env("K", "v")
        .with_env(
            "SERVO_HOME",
            dir.path().join("servo-home").to_str().expect("utf8"),
        );
    let refused = error(&sources, None);
    let refused = refused.trust_gate().expect("a typed trust refusal");
    let loaded =
        LoadedConfig::read(&sources.with_project_config(ProjectConfigPolicy::IgnoreUntrusted))
            .expect("an untrusted project's config is skipped whole");
    (refused.named_keys(), loaded.skipped()[0].named_keys())
}

/// Eight members of an object, each a key of its own once it is flattened.
fn eight(prefix: &str) -> String {
    (0..8)
        .map(|n| format!(r#""{prefix}{n}": 1"#))
        .collect::<Vec<_>>()
        .join(", ")
}

/// A name with a dot in it is one name. It is no key that starts a program, however much
/// it reads as one, and takes no place from the keys that are.
#[test]
fn a_dotted_name_that_reads_as_a_key_that_starts_programs_crowds_none_out() {
    let root = format!(
        r#"{{"hooks.handlers": {{{}}}, "mcp": {{"servers": {{}}}}}}"#,
        eight("a")
    );
    let field = format!(
        r#"{{"hooks": {{{}}}, "mcp": {{"servers": {{}}}}}}"#,
        eight("handlers.")
    );
    for config in [root, field] {
        let (refused, skipped) = told_of(&[(".servo.json", &config)], "");
        for list in [&refused, &skipped] {
            assert!(list.starts_with("mcp.servers, "), "{config}: {list}");
        }
    }
}

/// Each is named once, whatever lies under it, and ahead of everything else.
#[test]
fn what_starts_programs_is_named_whatever_lies_under_it() {
    let servers = (0..10)
        .map(|n| format!(r#""s{n}": {{"command": "x", "args": []}}"#))
        .collect::<Vec<_>>()
        .join(", ");
    for config in [
        format!(
            r#"{{"hooks": {{"handlers": {{{}}}}}, "mcp": {{"servers": {{}}}}}}"#,
            eight("a")
        ),
        format!(r#"{{"hooks": {{"handlers": []}}, "mcp": {{"servers": {{{servers}}}}}}}"#),
    ] {
        let (refused, skipped) = told_of(&[(".servo.json", &config)], "");
        for list in [&refused, &skipped] {
            assert!(
                list.starts_with("hooks.handlers, mcp.servers"),
                "{config}: {list}"
            );
            assert_eq!(list.matches("mcp.servers").count(), 1, "{config}: {list}");
        }
    }
}

/// A file above can spell a name as a file below spells a path. Both stay, and the one
/// that starts programs is still known for what it is.
#[test]
fn a_name_in_one_file_does_not_stand_in_for_the_key_in_another() {
    let above = format!(r#"{{"hooks.handlers": 1, {}}}"#, eight("a"));
    let below = r#"{"hooks": {"handlers": []}}"#;

    let (refused, skipped) = told_of(
        &[(".servo.json", &above), ("sub/.servo.json", below)],
        "sub",
    );

    for list in [&refused, &skipped] {
        assert!(list.starts_with("hooks.handlers, "), "{list}");
    }
}

#[test]
fn changed_lines_are_tinted_until_the_user_config_says_no() {
    let read = |user: &str, project: &str| {
        let dir = tree(&[("home/config.json", user), (".servo.json", project)]);
        let user = dir.path().join("home/config.json");
        load_tui_config(&Sources::new(dir.path()).with_user_config(user))
    };
    let off = r#"{"tui": {"diff_tint": false}}"#;
    assert!(read("{}", "{}").expect("the default").shown.diff_tint);
    assert!(!read(off, "{}").expect("the owner's word").shown.diff_tint);
    let error = read("{}", off).expect_err("a project may not set it");
    assert!(
        error
            .problem()
            .contains("tui.diff_tint, which only user config may set"),
        "{}",
        error.problem()
    );
}

#[test]
fn how_keys_are_named_is_the_owners_to_set() {
    let read = |user: &str, project: &str| {
        let dir = tree(&[("home/config.json", user), (".servo.json", project)]);
        let user = dir.path().join("home/config.json");
        load_tui_config(&Sources::new(dir.path()).with_user_config(user))
    };
    let names = |user: &str| read(user, "{}").expect("a setting").shown.key_names;
    assert_eq!(names("{}"), KeyNames::Auto);
    assert_eq!(names(r#"{"tui": {"key_names": "words"}}"#), KeyNames::Words);
    assert_eq!(
        names(r#"{"tui": {"key_names": "symbols"}}"#),
        KeyNames::Symbols
    );
    let error = read(r#"{"tui": {"key_names": "emoji"}}"#, "{}").expect_err("no such way");
    assert!(error.problem().contains("tui.key_names is emoji"));
    let error = read("{}", r#"{"tui": {"key_names": "words"}}"#).expect_err("a project's");
    assert!(error.problem().contains("only user config may set"));
}

#[test]
fn how_the_terminal_moves_and_marks_is_set_by_the_user() {
    let read = |user: &str| {
        let dir = tree(&[("home/config.json", user)]);
        let user = dir.path().join("home/config.json");
        load_tui_config(&Sources::new(dir.path()).with_user_config(user))
    };
    let tui = read("{}").expect("the defaults");
    assert!(tui.shown.motion && tui.shown.tab_status && tui.shown.spelling);
    let off = r#"{"tui": {"motion": false, "tab_status": false, "spelling": false}}"#;
    let tui = read(off).expect("the owner's word");
    assert!(!tui.shown.motion && !tui.shown.tab_status && !tui.shown.spelling);
    let lights = r#"{"tui": {"prompt_lights": "rainbow"}}"#;
    let lights = read(lights).expect("the owner's word").shown.prompt_lights;
    assert_eq!(lights, PromptLights::Rainbow);
    let refused = read(r#"{"tui": {"prompt_lights": "disco"}}"#).expect_err("it names none");
    assert!(
        refused.to_string().contains("tui.prompt_lights"),
        "{refused}"
    );
}

#[test]
fn how_the_terminal_is_read_is_the_owners_to_set() {
    let read = |user: &str, project: &str| {
        let dir = tree(&[("home/config.json", user), (".servo.json", project)]);
        let user = dir.path().join("home/config.json");
        load_tui_config(&Sources::new(dir.path()).with_user_config(user))
    };
    let plain = read("{}", "{}").expect("the defaults");
    assert_eq!(
        (plain.shown.max_width, plain.shown.max_completions),
        (Some(120), 8)
    );
    assert!(plain.shown.tips);
    let set = r#"{"tui": {"max_width": "full", "tips": false, "max_completions": 32,
        "thinking_verbosity": "block"}}"#;
    let set = read(set, "{}").expect("the owner's word");
    assert_eq!((set.shown.max_width, set.shown.max_completions), (None, 32));
    assert_eq!(set.shown.thinking, ThinkingVerbosity::Block);
    assert!(!set.shown.tips);
    for (key, value) in [
        ("max_width", "80"),
        ("tips", "false"),
        ("max_completions", "0"),
    ] {
        let own = format!(r#"{{"tui": {{"{key}": {value}}}}}"#);
        read(&own, "{}").expect("the owner's word");
        let error = read("{}", &own).expect_err("a project may not set it");
        let wanted = format!("tui.{key}, which only user config may set");
        assert!(error.problem().contains(&wanted), "{}", error.problem());
    }
    for (key, value, hint) in [
        ("max_width", "59", "60 or more columns"),
        ("max_width", "\"wide\"", "60 or more columns"),
        ("max_completions", "33", "use 1 to 32"),
        ("thinking_verbosity", "\"some\"", "line, block"),
    ] {
        let error = read(&format!(r#"{{"tui": {{"{key}": {value}}}}}"#), "{}")
            .expect_err("a value it does not take");
        assert!(error.problem().contains(key), "{}", error.problem());
        assert!(error.hint().contains(hint), "{}", error.hint());
    }
}

#[test]
fn a_project_arranges_the_lines_and_leaves_a_program_of_the_owner_alone() {
    let read = |user: &str, project: &str| {
        let dir = tree(&[("home/config.json", user), (".servo.json", project)]);
        let user = dir.path().join("home/config.json");
        load_tui_config(&Sources::new(dir.path()).with_user_config(user))
    };
    let line = |value: &str| format!(r#"{{"tui": {{"components": {{"statusline": {value}}}}}}}"#);
    let arranged = read("{}", &line(r#"{"left": ["{branch}"]}"#)).expect("values alone");
    assert_ne!(arranged.shown.rows, Rows::default());
    let program = line(r#"{"command": "/bin/status"}"#);
    let kept = read(&program, &line(r#"{"left": ["{branch}"]}"#)).expect("the owner's program");
    assert_eq!(kept.shown.rows.statusline.scripts().count(), 1);
    let error = read("{}", &program).expect_err("a program of a project");
    assert!(
        error.problem().contains("statusline.command"),
        "{}",
        error.problem()
    );
}

#[test]
fn only_the_user_config_says_what_plain_servo_opens() {
    let read = |user: &str, project: &str| {
        let dir = tree(&[("home/config.json", user), (".servo.json", project)]);
        let user = dir.path().join("home/config.json");
        load_tui_config(&Sources::new(dir.path()).with_user_config(user))
    };
    let list = r#"{"tui": {"start": "sessions"}}"#;
    assert_eq!(read("{}", "{}").expect("the default").start, TuiStart::New);
    let start = read(list, "{}").expect("the owner's word").start;
    assert_eq!(start, TuiStart::Sessions);
    let refused = read(r#"{"tui": {"start": "last"}}"#, "{}").expect_err("no such start");
    assert!(refused.hint().contains("new, sessions"), "{refused:?}");
    let refused = read("{}", list).expect_err("a project may not set it");
    let only = "tui.start, which only user config may set";
    assert!(refused.problem().contains(only), "{refused:?}");
}

/// A home whose shared file is `shared` and whose own config is `own`, seen from a project
/// beside it.
fn shared_and_own(shared: &str, own: &str) -> (tempfile::TempDir, Sources) {
    let dir = tree(&[
        ("home/.agents/servo.json", shared),
        ("home/.servo/config.json", own),
        ("project/README", ""),
    ]);
    let home = dir.path().join("home");
    let sources = Sources::new(dir.path().join("project"))
        .with_user_config(home.join(".servo/config.json"))
        .with_env("HOME", home.to_str().expect("utf8"))
        // Neither of these moves the shared file.
        .with_env("SERVO_HOME", "/elsewhere")
        .with_env("SERVO_CONFIG", "/elsewhere/config.json");
    (dir, sources)
}

#[test]
fn the_shared_config_is_a_user_layer_below_the_users_own() {
    let (dir, sources) = shared_and_own(
        r#"{
            // Keys that no project may set.
            "tui": {"start": "sessions", "tips": false},
            "mcp": {"servers": {"fs": {"command": "fs"}}},
        }"#,
        r#"{"tui": {"tips": true}}"#,
    );
    let shared = dir.path().join("home/.agents/servo.json");
    let tui = load_tui_config(&sources).expect("both are read");
    assert_eq!(tui.start, TuiStart::Sessions);
    assert!(tui.shown.tips, "the user's own file wins");

    let loaded = LoadedConfig::read(&sources).expect("read");
    let settings = loaded.resolved_settings(&[]);
    let source = |key: &str| {
        let found = settings.iter().find(|setting| setting.key.join(".") == key);
        found.unwrap_or_else(|| panic!("{key}")).source.clone()
    };
    assert_eq!(source("tui.start"), shared.display().to_string());
    assert!(source("tui.tips").ends_with(".servo/config.json"));
    // What only the user's own file says is still told apart from it.
    let user = read_user_config(&sources).expect("the own file");
    assert!(user.get(&["tui".to_owned(), "start".to_owned()]).is_none());

    let layers = diagnose(&mut sources.clone()).layers;
    let files: Vec<_> = layers.iter().map(|layer| layer.path.clone()).collect();
    assert_eq!(files, sources.user_files());
    assert_eq!(files[0], shared);
    fs::remove_file(&shared).expect("removed");
    let layers = diagnose(&mut sources.clone()).layers;
    assert_eq!(layers.len(), 1, "nobody misses it: {layers:?}");
    let without = load_tui_config(&sources).expect("it is optional");
    assert_eq!(without.start, TuiStart::New);
}

#[test]
fn a_mistake_in_the_shared_config_names_that_file() {
    for (shared, problem) in [("{\"tui\": {\"start\": 3}}", "start"), ("{", "")] {
        let (_dir, sources) = shared_and_own(shared, "{}");
        let error = load_tui_config(&sources).expect_err("a mistake");
        let said = error.to_string();
        assert!(said.contains(".agents/servo.json"), "{said}");
        assert!(said.contains(problem), "{said}");
    }
}

#[test]
fn without_a_home_there_is_no_shared_config() {
    let sources = Sources::new("/project").with_user_config("/etc/servo.json");
    let own = vec![PathBuf::from("/etc/servo.json")];
    assert_eq!(sources.user_files(), own);
    assert_eq!(sources.with_env("HOME", "").user_files(), own);
    // One file is one layer, also for somebody whose own config is the shared one.
    let same = Sources::new("/project")
        .with_env("HOME", "/me")
        .with_user_config("/me/.agents/servo.json");
    assert_eq!(same.user_files().len(), 1);
}

/// An edit is checked with what the shared file sets, and is of the user's own file.
#[test]
fn an_edit_holds_with_the_shared_config_and_leaves_it_alone() {
    let shared = json!({"providers": {"mock": {
        "base_url": "https://api.example.com/v1",
        "api_key_env": "K",
    }}})
    .to_string();
    let (dir, sources) = shared_and_own(&shared, "{}");
    let sources = sources.with_env("K", "sk-test");
    let key = ["model".to_owned(), "default".to_owned()];
    let own = sources.user_config.clone().expect("a file");
    set_user_key_if(&sources, &key, &json!("mock/large"), |candidate| {
        check_user_settings(&sources, &own, candidate).map(drop)
    })
    .expect("its provider is in the shared file");
    let written = fs::read_to_string(&own).expect("written");
    assert!(written.contains("mock/large"), "{written}");
    let after = fs::read_to_string(dir.path().join("home/.agents/servo.json")).expect("kept");
    assert_eq!(after, shared);

    let provider = ["providers".to_owned(), "mock".to_owned()];
    let found = user_file_setting(&sources, &provider).expect("read");
    assert_eq!(found, sources.user_files().first().cloned());
    let found = user_file_setting(&sources, &key).expect("read");
    assert_eq!(found, Some(own));
}

/// The trust that is held is in what the file held, and not in what it holds since.
#[test]
fn a_project_file_that_changed_after_its_trust_was_read_is_refused() {
    let dir = tree(&[
        ("home/config.json", user_config_with_model()),
        (".git/HEAD", ""),
        (".servo.json", r#"{"hello": {"mine": 1}}"#),
    ]);
    grant_project(&dir);
    let mut sources = project_sources(&dir);
    LoadedConfig::read_reviewed(&mut sources).expect("it is trusted");
    std::fs::write(dir.path().join(".servo.json"), r#"{"hello": {"mine": 2}}"#).expect("written");
    let error = LoadedConfig::read(&sources).expect_err("it is another file");
    assert!(
        error.to_string().contains("changed while it was read"),
        "{error}"
    );
}
