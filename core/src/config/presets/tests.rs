use std::collections::BTreeMap;

use serde_json::{Value, json};
use servo_agent_plugin_sdk::ListedModel;

use super::*;
use crate::config::{Config, ConfigError, KeySource, Sources, load};

/// A config whose one provider is `entry`, called `name`, on `model`.
fn config(name: &str, entry: Value, model: &str) -> Result<Config, ConfigError> {
    config_beside(name, entry, model, None)
}

/// [`config`], beside a models.dev cache that holds `catalog`.
fn config_beside(
    name: &str,
    entry: Value,
    model: &str,
    catalog: Option<Value>,
) -> Result<Config, ConfigError> {
    let dir = tempfile::tempdir().expect("temp dir");
    let path = dir.path().join("config.json");
    let mut providers = serde_json::Map::new();
    providers.insert(name.to_owned(), entry);
    let value = json!({"model": {"default": format!("{name}/{model}")}, "providers": providers});
    std::fs::write(&path, value.to_string()).expect("write");
    let home = dir.path().join("servo");
    if let Some(catalog) = catalog {
        let cache = crate::config::ModelCatalog::cache_path(&home);
        std::fs::create_dir_all(cache.parent().expect("a directory")).expect("cache dir");
        crate::config::ModelCatalog::from_catalog(&catalog.to_string(), 1)
            .expect("a catalog")
            .save(&cache)
            .expect("saves");
    }
    let sources = Sources::new(dir.path())
        .with_user_config(path)
        .with_env("SERVO_HOME", &home.display().to_string())
        .with_env("K", "sk-test");
    load(&sources, None)
}

fn preset(name: &str, model: &str) -> Config {
    config(name, json!({"preset": name}), model).expect("loads")
}

/// The API, address, and cache mode of the session's model, and whether a request
/// names its conversation.
fn route(config: &Config) -> (&str, &str, CacheMode, bool) {
    let profile = config.reasoning_profile(&config.model);
    let endpoint = &config.endpoint;
    (
        &endpoint.api,
        &endpoint.base_url,
        profile.caching,
        profile.cache_key,
    )
}

#[test]
fn each_preset_brings_the_api_address_and_caching_of_its_provider() {
    use CacheMode::{Markers, Prefix};
    let cases = [
        (
            "anthropic",
            "messages",
            "https://api.anthropic.com/v1",
            Markers,
            false,
        ),
        (
            "openai",
            "responses",
            "https://api.openai.com/v1",
            Prefix,
            true,
        ),
        (
            "google",
            "interactions",
            "https://generativelanguage.googleapis.com/v1",
            Prefix,
            false,
        ),
        ("xai", "responses", "https://api.x.ai/v1", Prefix, true),
        (
            "deepseek",
            "chat_completions",
            "https://api.deepseek.com",
            Prefix,
            false,
        ),
        (
            "mistral",
            "chat_completions",
            "https://api.mistral.ai/v1",
            Prefix,
            true,
        ),
        (
            "moonshot",
            "chat_completions",
            "https://api.moonshot.ai/v1",
            Prefix,
            false,
        ),
        (
            "zai",
            "chat_completions",
            "https://api.z.ai/api/paas/v4",
            Prefix,
            false,
        ),
        (
            "zai-coding",
            "chat_completions",
            "https://api.z.ai/api/coding/paas/v4",
            Prefix,
            false,
        ),
        (
            "minimax",
            "messages",
            "https://api.minimax.io/anthropic/v1",
            Markers,
            false,
        ),
        (
            "groq",
            "chat_completions",
            "https://api.groq.com/openai/v1",
            Prefix,
            false,
        ),
        (
            "cerebras",
            "chat_completions",
            "https://api.cerebras.ai/v1",
            Prefix,
            true,
        ),
        (
            "ollama",
            "chat_completions",
            "http://127.0.0.1:11434/v1",
            Prefix,
            false,
        ),
        (
            "lmstudio",
            "chat_completions",
            "http://127.0.0.1:1234/v1",
            Prefix,
            false,
        ),
        (
            "llamacpp",
            "chat_completions",
            "http://127.0.0.1:8080/v1",
            Prefix,
            false,
        ),
        ("copilot", "copilot", "https://github.com", Prefix, false),
    ];
    for (name, api, base_url, caching, cache_key) in cases {
        let config = preset(name, "a-model");
        assert_eq!(
            route(&config),
            (api, base_url, caching, cache_key),
            "{name}"
        );
    }
    let elsewhere = PRESETS
        .iter()
        .filter(|preset| preset.by_maker || preset.only_decides())
        .count();
    assert_eq!(
        cases.len() + elsewhere,
        PRESETS.len(),
        "every preset is covered"
    );
}

#[test]
fn a_provider_that_signs_in_by_itself_needs_no_key_and_is_no_local_server() {
    let copilot = Preset::named("copilot").expect("a preset");
    assert!(copilot.signs_in && !copilot.needs_key() && !copilot.is_local());
    let ollama = Preset::named("ollama").expect("a preset");
    assert!(ollama.is_local() && !ollama.needs_key());
    assert!(Preset::named("openai").expect("a preset").needs_key());
}

#[test]
fn copilots_models_have_names_before_and_after_it_lists_them() {
    let named = |entry: Value, id: &str, listed: Option<&str>| {
        let config = config("copilot", entry, "fusion").expect("a config");
        let entry = config.provider("copilot").into_owned();
        let listed = ListedModel::new(id).with_name(listed.map(str::to_owned));
        (
            config.provider_title("copilot", &entry).expect("a name"),
            config.model_title("copilot", &entry, id, Some(&listed)),
        )
    };
    for (id, listed, name) in [
        ("fusion", None, Some("Fusion")),
        ("auto", Some("Auto (10% off)"), Some("Auto")),
        ("gemini-99", Some("Gemini 99"), Some("Gemini 99")),
        ("claude-instant", Some("Claude Instant"), Some("Instant")),
        ("raptor", None, None),
    ] {
        let (provider, model) = named(json!({ "preset": "copilot" }), id, listed);
        assert_eq!((provider.as_str(), model.as_deref()), ("Copilot", name));
    }
    let own = json!({
        "preset": "copilot",
        "display_name": "Work",
        "models": { "fusion": { "display_name": "Mix" } },
    });
    let (provider, model) = named(own, "fusion", None);
    assert_eq!((provider.as_str(), model.as_deref()), ("Work", Some("Mix")));
}

#[test]
fn a_gateway_uses_the_api_of_the_models_maker() {
    use CacheMode::{Markers, Prefix};
    let cases = [
        (
            "openrouter",
            "anthropic/claude-opus-5.6",
            "messages",
            Markers,
        ),
        (
            "openrouter",
            "~anthropic/claude-opus-latest",
            "messages",
            Markers,
        ),
        ("openrouter", "openai/gpt-6.2-sol", "responses", Prefix),
        (
            "openrouter",
            "openai/gpt-oss-120b:free",
            "chat_completions",
            Prefix,
        ),
        ("openrouter", "x-ai/grok-4.7", "responses", Prefix),
        (
            "openrouter",
            "qwen/qwen3.8-flash",
            "chat_completions",
            Markers,
        ),
        (
            "openrouter",
            "google/gemini-4-argon",
            "chat_completions",
            Prefix,
        ),
        ("vercel", "xai/grok-4.7", "responses", Prefix),
        ("vercel", "alibaba/qwen3.8-max", "chat_completions", Markers),
        (
            "vercel",
            "deepseek/deepseek-v4.1-flash",
            "chat_completions",
            Prefix,
        ),
        ("opencode", "claude-opus-5-6", "messages", Markers),
        ("opencode", "gpt-6.2-sol", "responses", Prefix),
        ("opencode", "grok-4.7", "responses", Prefix),
        ("opencode", "kimi-k3", "chat_completions", Prefix),
        // It has an address of its own there, and none at the other gateways.
        ("opencode", "gemini-4-argon", "generate_content", Prefix),
        ("opencode-go", "gemini-4-argon", "generate_content", Prefix),
        ("opencode-go", "claude-haiku-5-5", "messages", Markers),
        ("opencode-go", "deepseek-v4-pro", "chat_completions", Prefix),
    ];
    for (name, model, api, caching) in cases {
        let config = preset(name, model);
        let (used, _, mode, _) = route(&config);
        assert_eq!((used, mode), (api, caching), "{name}/{model}");
    }
    assert_eq!(
        preset("opencode", "claude-opus-5-6").endpoint.base_url,
        "https://opencode.ai/inference/anthropic/v1"
    );
    assert_eq!(
        preset("opencode-go", "claude-haiku-5-5").endpoint.base_url,
        "https://opencode.ai/inference/go/anthropic/v1"
    );
}

#[test]
fn the_catalog_says_which_api_a_gateway_serves_a_model_over() {
    let catalog = json!({"opencode": {"models": {
        "gemini-4-argon": {"provider": {"npm": "@ai-sdk/google"}},
        "qwen3.8-max": {"provider": {"npm": "@ai-sdk/anthropic"}},
        "gpt-6.2-sol": {"provider": {"npm": "@ai-sdk/openai", "shape": "completions"}},
        "kimi-k3": {"provider": {"npm": "@ai-sdk/openai-compatible", "shape": "responses"}},
        "glm-5.3": {"provider": {"npm": "@ai-sdk/something-new"}},
    }}});
    let cases = [
        (
            "gemini-4-argon",
            "generate_content",
            "https://opencode.ai/inference/google/v1beta",
        ),
        (
            "qwen3.8-max",
            "messages",
            "https://opencode.ai/inference/anthropic/v1",
        ),
        (
            "gpt-6.2-sol",
            "chat_completions",
            "https://opencode.ai/inference/openai/v1",
        ),
        (
            "kimi-k3",
            "responses",
            "https://opencode.ai/inference/openai/v1",
        ),
        (
            "glm-5.3",
            "chat_completions",
            "https://opencode.ai/inference/openai/v1",
        ),
    ];
    for (model, api, base_url) in cases {
        let entry = json!({"preset": "opencode"});
        let config = config_beside("opencode", entry, model, Some(catalog.clone())).expect("loads");
        assert_eq!(
            (
                config.endpoint.api.as_str(),
                config.endpoint.base_url.as_str()
            ),
            (api, base_url),
            "{model}"
        );
    }
}

#[test]
fn jev_is_asked_over_systemone_wherever_a_preset_serves_it() {
    let reviewed_by = |entry: Value, model: &str, catalog: Option<Value>| {
        let config = config_beside("p", entry, "ordinary", catalog).expect("loads");
        let spec = format!("p/{model}");
        let endpoint = config.resolve_again(&spec, &BTreeMap::new(), "a test");
        let endpoint = endpoint.expect("resolves").1;
        (endpoint.api, endpoint.base_url)
    };
    let typesafe = "https://api.typesafe.ai/v1";
    let openrouter = "https://openrouter.ai/api/v1";
    let opencode = "https://opencode.ai/inference/systemone/v1";
    let go = "https://opencode.ai/inference/go/systemone/v1";
    for (name, model, url) in [
        ("openrouter", "typesafe/jev-1.16", openrouter),
        ("openrouter", "~typesafe/jev-latest", openrouter),
        ("opencode", "jev-1.16", opencode),
        ("opencode", "jev-1.13-free", opencode),
        ("opencode-go", "jev-1.14", go),
    ] {
        let used = reviewed_by(json!({"preset": name}), model, None);
        assert_eq!(used, ("systemone".to_owned(), url.to_owned()), "{name}");
    }
    let known = Preset::named("typesafe").expect("built in");
    assert!(known.only_decides());
    assert_eq!((known.api, known.base_url), ("systemone", typesafe));

    let catalog = json!({"opencode": {"models": {
        "jev-1.16": {"provider": {"npm": "@ai-sdk/openai-compatible"}},
    }}});
    let used = reviewed_by(json!({"preset": "opencode"}), "jev-1.16", Some(catalog));
    assert_eq!(used.0, "systemone", "a catalog that lacks the API is wrong");

    for (entry, model) in [
        // An ordinary model that chooses others.
        (json!({"preset": "openrouter"}), "typesafe/jev-router"),
        (json!({"preset": "openrouter"}), "someone/jev-1.16"),
        // It serves Jev on a path nobody has confirmed.
        (json!({"preset": "vercel"}), "typesafe-ai/jev-1.16.0"),
        (
            json!({"preset": "openrouter", "api": "chat_completions"}),
            "typesafe/jev-1.16",
        ),
    ] {
        let (api, _) = reviewed_by(entry.clone(), model, None);
        assert_eq!(api, "chat_completions", "{model} with {entry}");
    }
}

#[test]
fn jev_has_a_price_where_a_preset_serves_it() {
    let price = |entry: Value, model: &str, catalog: Option<Value>| {
        let config = config_beside("p", entry, "ordinary", catalog).expect("loads");
        let price = config.price_table().get("p", model);
        price.map(|price| (price.input_per_mtok(), price.output_per_mtok()))
    };
    let known = Some((0.042, 0.0));
    let at = |url: &str| json!({"base_url": url, "api": "systemone"});
    let gateway = |name: &str| json!({"preset": name});
    assert_eq!(
        price(gateway("openrouter"), "typesafe/jev-1.16", None),
        known
    );
    assert_eq!(price(gateway("opencode"), "jev-1.16", None), known);
    assert_eq!(price(gateway("opencode-go"), "jev-1.14", None), known);
    assert_eq!(price(gateway("opencode"), "kimi-k3", None), None);
    assert_eq!(price(gateway("vercel"), "typesafe-ai/jev", None), None);

    let mut own = gateway("openrouter");
    own["pricing"] = json!({"input_per_mtok": 1, "output_per_mtok": 2});
    assert_eq!(price(own, "typesafe/jev-1.16", None), Some((1.0, 2.0)));
    let mut own = gateway("openrouter");
    own["models"] = json!({"typesafe/jev-1.16": {
        "pricing": {"input_per_mtok": 3, "output_per_mtok": 0},
    }});
    assert_eq!(price(own, "typesafe/jev-1.16", None), Some((3.0, 0.0)));
    let newer = json!({"opencode": {"models": {
        "jev-1.16": {"cost": {"input": 0.05, "output": 0}},
    }}});
    assert_eq!(
        price(gateway("opencode"), "jev-1.16", Some(newer)),
        Some((0.05, 0.0)),
        "a catalog that lists it knows of a change"
    );

    // Where every model decides there is none to start a session on.
    let reviewer = |entry: Value| {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("config.json");
        let value = json!({
            "model": {"default": "main/big", "permissions": "p/jev-1.16.0"},
            "providers": {"p": entry, "main": {"base_url": "http://main.test/v1"}},
        });
        std::fs::write(&path, value.to_string()).expect("write");
        let sources = Sources::new(dir.path()).with_user_config(path);
        let config = load(&sources, None).expect("loads");
        let price = config.price_table().get("p", "jev-1.16.0");
        price.map(|price| (price.input_per_mtok(), price.output_per_mtok()))
    };
    assert_eq!(reviewer(gateway("typesafe")), known);
    assert_eq!(reviewer(at("https://api.typesafe.ai/v1")), known);
    assert_eq!(
        reviewer(at("https://api.us.typesafe.ai/v1")),
        None,
        "it costs more there"
    );
}

#[test]
fn an_entry_at_a_known_address_gets_that_providers_defaults() {
    for url in [
        "https://api.anthropic.com/v1",
        "https://API.anthropic.com:443/v1/",
    ] {
        let config = config("claude", json!({"base_url": url}), "claude-opus-5-6").expect("loads");
        assert_eq!(
            route(&config),
            ("messages", url, CacheMode::Markers, false),
            "the address stays as it was written"
        );
    }
    let config = config(
        "zen",
        json!({"base_url": "https://opencode.ai/inference/openai/v1"}),
        "claude-opus-5-6",
    )
    .expect("loads");
    assert_eq!(
        config.endpoint.base_url, "https://opencode.ai/inference/anthropic/v1",
        "a gateway is recognized by any of its addresses, and keeps them all"
    );
}

#[test]
fn an_entry_that_says_its_api_or_is_at_another_address_keeps_what_it_had() {
    let cases = [
        json!({"base_url": "https://api.anthropic.com/v1", "api": "chat_completions"}),
        json!({"base_url": "https://api.anthropic.com/v2"}),
        json!({"base_url": "https://api.anthropic.com/v1?beta=1"}),
        json!({"base_url": "https://me@api.anthropic.com/v1"}),
        json!({"base_url": "http://api.anthropic.com/v1"}),
        json!({"base_url": "https://api.anthropic.com.example.com/v1"}),
        json!({"base_url": "not a url"}),
    ];
    for entry in cases {
        let config = config("claude", entry.clone(), "claude-opus-5-6").expect("loads");
        assert_eq!(config.endpoint.api, "chat_completions", "{entry}");
        assert_eq!(config.providers["claude"].preset, None, "{entry}");
    }
}

#[test]
fn what_the_entry_says_wins_over_its_preset() {
    let entry = json!({
        "preset": "opencode",
        "base_url": "https://llm.example.com/v1",
        "api": "chat_completions",
        "api_by_model": {"claude-*": "messages"},
        "caching": {"mode": "none"},
    });
    for (model, api) in [
        ("claude-opus-5-6", "messages"),
        ("gpt-6.2-sol", "chat_completions"),
    ] {
        let config = config("work", entry.clone(), model).expect("loads");
        assert_eq!(
            route(&config),
            (api, "https://llm.example.com/v1", CacheMode::None, false),
            "another address is another server, so none of the preset's go with it"
        );
    }
}

#[test]
fn a_provider_can_serve_each_api_at_its_own_address() {
    let entry = json!({
        "base_url": "https://llm.example.com/v1",
        "api_by_model": {"claude-*": "messages"},
        "base_url_by_api": {"messages": "https://llm.example.com/anthropic/v1"},
        "caching": {"mode": "markers", "ttl": "1h"},
    });
    let claude = config("work", entry.clone(), "claude-opus-5-6").expect("loads");
    assert_eq!(claude.endpoint.api, "messages");
    assert_eq!(
        claude.endpoint.base_url,
        "https://llm.example.com/anthropic/v1"
    );
    let other = claude
        .resolve_again("work/kimi-k3", &BTreeMap::new(), "a test")
        .expect("resolves")
        .1;
    assert_eq!(other.api, "chat_completions");
    assert_eq!(other.base_url, "https://llm.example.com/v1");
    let provider = claude
        .provider_endpoint("work", &BTreeMap::new())
        .expect("an endpoint");
    assert_eq!(
        claude.providers["work"].list_endpoint(&claude.endpoint),
        provider,
        "whichever model is asked about, the provider has one list"
    );
}

#[test]
fn markers_for_a_gateway_reach_only_the_apis_that_have_them() {
    let entry = json!({"preset": "openrouter", "caching": {"mode": "markers", "ttl": "1h"}});
    let gpt = config("openrouter", entry.clone(), "openai/gpt-6.2-sol").expect("loads");
    let profile = gpt.reasoning_profile(&gpt.model);
    assert_eq!(
        (profile.caching, profile.cache_ttl),
        (CacheMode::Prefix, None)
    );
    let claude = config("openrouter", entry, "anthropic/claude-opus-5.6").expect("loads");
    let profile = claude.reasoning_profile(&claude.model);
    assert_eq!(profile.caching, CacheMode::Markers);
    assert!(profile.cache_ttl.is_some());
}

#[test]
fn the_most_specific_glob_wins_and_a_tie_names_both() {
    let globs = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(glob, api)| ((*glob).to_owned(), (*api).to_owned()))
            .collect()
    };
    let several = globs(&[("*", "a"), ("claude-*", "b"), ("claude-opus-*", "c")]);
    assert_eq!(by_glob(&several, "claude-opus-5"), Ok(Some("c")));
    assert_eq!(by_glob(&several, "claude-haiku-5"), Ok(Some("b")));
    assert_eq!(by_glob(&several, "kimi"), Ok(Some("a")));
    assert_eq!(by_glob(&globs(&[("gpt-*", "a")]), "kimi"), Ok(None));
    let tied = globs(&[("*-mini", "a"), ("gpt-6*", "a"), ("gpt-*", "b"), ("*", "c")]);
    assert_eq!(by_glob(&tied, "gpt-6"), Ok(Some("a")));
    assert_eq!(
        by_glob(&globs(&[("*-pro", "a"), ("gpt-*", "b")]), "gpt-6-pro"),
        Err(("*-pro", "gpt-*"))
    );

    let entry = json!({
        "base_url": "https://llm.example.com/v1",
        "api_by_model": {"*-pro": "messages", "gpt-*": "responses"},
    });
    let error = config("work", entry, "gpt-6-pro").expect_err("a tie");
    assert!(error.problem().contains("*-pro and gpt-*"), "{error}");
    assert!(error.problem().contains("work/gpt-6-pro"), "{error}");
}

#[test]
fn a_star_is_any_run_of_characters_a_slash_included() {
    for (glob, text, expected) in [
        ("claude-*", "claude-opus", true),
        ("claude-*", "claude-", true),
        ("claude-*", "anthropic/claude-opus", false),
        ("*claude-*", "anthropic/claude-opus", true),
        ("a*b*c", "a/b/c", true),
        ("a*b*c", "acb", false),
        ("ab*ba", "aba", false),
        ("exact", "exact", true),
        ("exact", "exactly", false),
        ("*", "", true),
    ] {
        assert_eq!(matches(glob, text), expected, "{glob} on {text}");
    }
}

#[test]
fn a_server_on_this_machine_needs_no_key_unless_the_entry_names_one() {
    let at_home = preset("ollama", "qwen3.8:32b");
    assert_eq!(at_home.endpoint.key, KeySource::Unneeded);
    let recognized = config(
        "home",
        json!({"base_url": "http://localhost:1234/v1"}),
        "qwen3.8:32b",
    )
    .expect("loads");
    assert_eq!(recognized.endpoint.key, KeySource::Unneeded);
    let guarded = config(
        "llamacpp",
        json!({"preset": "llamacpp", "api_key_env": "K"}),
        "qwen3.8:32b",
    )
    .expect("loads");
    assert_eq!(guarded.endpoint.key, KeySource::Env("K".to_owned()));
    let hosted = preset("openai", "gpt-6.2-sol");
    assert_eq!(
        hosted.endpoint.key,
        KeySource::Secret("provider/openai".to_owned())
    );
}

#[test]
fn a_renamed_provider_keeps_its_catalog_facts_and_prices() {
    let model = |window: u64, input: f64| json!({"limit": {"context": window}, "cost": {"input": input, "output": 2.0}});
    // The two disagree, so nothing could be looked up under any other name.
    let catalog = json!({
        "anthropic": {"models": {"claude-opus-5-6": model(1_000_000, 4.0)}},
        "resold": {"models": {"claude-opus-5-6": model(200_000, 9.0)}},
    });
    let entry = json!({"preset": "anthropic"});
    let config = config_beside("work", entry, "claude-opus-5-6", Some(catalog)).expect("loads");
    let profile = config.reasoning_profile(&config.model);
    assert_eq!(profile.context_window, Some(1_000_000));
    let price = config.price_table().get("work", "claude-opus-5-6");
    assert_eq!(
        price.map(|price| price.rates().input_micros_per_mtok),
        Some(4_000_000)
    );
}

#[test]
fn a_preset_or_an_address_nothing_uses_is_refused_with_what_to_write() {
    let unknown = config("a", json!({"preset": "antropic"}), "m").expect_err("no such preset");
    assert!(
        unknown.problem().contains("providers.a.preset is antropic"),
        "{unknown}"
    );
    assert!(unknown.hint().contains("anthropic, openai"), "{unknown}");
    assert!(unknown.hint().contains("providers.a.base_url"), "{unknown}");

    let unused = json!({
        "base_url": "https://llm.example.com/v1",
        "base_url_by_api": {"messages": "https://llm.example.com/anthropic/v1"},
    });
    let unused = config("a", unused, "m").expect_err("nothing speaks messages");
    assert!(
        unused.hint().contains("providers.a.api_by_model"),
        "{unused}"
    );
}

#[test]
fn an_address_from_the_environment_serves_every_api() {
    let config = preset("opencode", "claude-opus-5-6");
    let env = BTreeMap::from([(
        "SERVO_BASE_URL".to_owned(),
        "https://env.test/v1".to_owned(),
    )]);
    let (_, endpoint) = config
        .resolve_again("opencode/claude-opus-5-6", &env, "a test")
        .expect("resolves");
    assert_eq!(endpoint.base_url, "https://env.test/v1");
    assert_eq!(endpoint.api, "messages");
}

#[test]
fn a_setting_the_preferred_api_does_not_take_names_the_way_back() {
    let entry = json!({"base_url": "https://api.openai.com/v1", "caching": {"mode": "markers"}});
    let error = config("openai", entry.clone(), "gpt-6.2-sol").expect_err("no markers");
    assert!(
        error
            .hint()
            .contains("set providers.openai.api to \"chat_completions\""),
        "{error}"
    );
    let mut stated = entry;
    stated["api"] = json!("responses");
    let error = config("openai", stated, "gpt-6.2-sol").expect_err("no markers");
    assert!(!error.hint().contains("chat_completions"), "{error}");
}

/// A gateway sends commands only to the maker of the model that has the conversation.
#[test]
fn the_small_model_is_of_the_same_maker() {
    let small = |preset: &str, model: &str| Preset::named(preset).expect("one").small_for(model);
    assert_eq!(
        small("openrouter", "anthropic/claude-opus-5.6"),
        Some("anthropic/claude-haiku-5.5")
    );
    assert_eq!(
        small("openrouter", "openai/gpt-6.2-sol"),
        Some("openai/gpt-6-luna")
    );
    assert_eq!(small("openrouter", "openai/gpt-oss-120b"), None);
    assert_eq!(small("openrouter", "x-ai/grok-5"), None);
    assert_eq!(small("opencode", "glm-5.3"), Some("glm-5.3-flash"));
    assert_eq!(small("anthropic", "claude-haiku-5-5"), None);
    assert_eq!(small("ollama", "qwen3-coder"), None);
    for preset in PRESETS {
        for (of, small) in preset.small {
            let same = of.split_once('/').is_none_or(|(maker, _)| {
                small.split_once('/').map(|(maker, _)| maker) == Some(maker)
            });
            assert!(same, "{}: {of} and {small}", preset.name);
            assert_eq!(preset.small_for(small), None, "{}: {small}", preset.name);
        }
    }
}
