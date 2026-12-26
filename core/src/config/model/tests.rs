use super::*;
use crate::config::{ModelProfile, ProviderCapabilities};
use serde_json::Map;
use servo_agent_sdk::CacheRates;

fn providers(names: &[&str]) -> BTreeMap<String, ProviderConfig> {
    names
        .iter()
        .map(|name| {
            (
                (*name).to_owned(),
                ProviderConfig {
                    cache_ttl: None,
                    api: "chat_completions".to_owned(),
                    base_url: Some(format!("https://{name}.test/v1")),
                    api_key_env: Some("KEY".to_owned()),
                    api_key_secret: None,
                    extra_body: Map::new(),
                    headers: BTreeMap::new(),
                    capabilities: ProviderCapabilities::default(),
                    pricing: None,
                    cache_rates: CacheRates::default(),
                    models: BTreeMap::<String, ModelProfile>::new(),
                    caching: None,
                },
            )
        })
        .collect()
}

#[test]
fn a_prefix_names_the_provider_explicitly() {
    let resolved =
        resolve("openai/gpt-5", &providers(&["openai"]), false, "model").expect("resolves");
    assert_eq!(resolved.provider, "openai");
    assert_eq!(resolved.id, "gpt-5");
}

#[test]
fn the_split_is_at_the_first_slash_so_namespaced_ids_survive() {
    let resolved = resolve(
        "openrouter/meta-llama/llama-4",
        &providers(&["openrouter"]),
        false,
        "model",
    )
    .expect("resolves");
    assert_eq!(resolved.provider, "openrouter");
    assert_eq!(resolved.id, "meta-llama/llama-4");
}

#[test]
fn the_family_table_covers_the_documented_prefixes() {
    for (id, provider) in [
        ("gpt-5", "openai"),
        ("gpt-4o", "openai"),
        ("o3", "openai"),
        ("o4-mini", "openai"),
        ("codex-1", "openai"),
        ("claude-sonnet-5", "anthropic"),
        ("sonnet-5", "anthropic"),
        ("opus-5", "anthropic"),
        ("haiku-5", "anthropic"),
        ("gemini-4", "google"),
    ] {
        assert_eq!(family(id), Some(provider), "{id}");
    }
    for id in ["llama-4", "mistral-large", "qwen3", "", " o"] {
        assert_eq!(family(id), None, "{id:?}");
    }
}

#[test]
fn a_bare_id_is_kept_whole_and_attributed_to_its_family() {
    let resolved = resolve("gpt-5", &providers(&["openai"]), false, "model").expect("resolves");
    assert_eq!(resolved.provider, "openai");
    assert_eq!(resolved.id, "gpt-5");
}

#[test]
fn an_unknown_prefix_lists_the_defined_providers() {
    let error = resolve(
        "nope/gpt-5",
        &providers(&["openai", "github"]),
        false,
        "model",
    )
    .expect_err("undefined provider");
    assert!(
        error
            .problem()
            .contains("provider nope, which is not defined"),
        "{}",
        error.problem()
    );
    assert!(
        error.problem().contains("defined: github, openai"),
        "{}",
        error.problem()
    );
}

#[test]
fn an_unplaceable_bare_id_hints_at_the_prefix_form() {
    let error =
        resolve("llama-4", &providers(&["openai"]), false, "model").expect_err("no family match");
    assert!(
        error.problem().contains("bare id this build cannot place"),
        "{}",
        error.problem()
    );
    assert!(
        error.hint().contains("<provider>/<model-id>"),
        "{}",
        error.hint()
    );
}

#[test]
fn a_family_that_names_an_undefined_provider_is_an_error() {
    let error = resolve("claude-sonnet-5", &providers(&["openai"]), false, "model")
        .expect_err("anthropic is not defined");
    assert!(
        error.problem().contains("provider anthropic"),
        "{}",
        error.problem()
    );
}

#[test]
fn an_unplaceable_bare_id_with_no_providers_at_all_says_so() {
    let error = resolve("llama-4", &BTreeMap::new(), false, "model").expect_err("nothing defined");
    assert!(
        error.hint().contains("none are defined"),
        "{}",
        error.hint()
    );
}

#[test]
fn an_empty_or_partial_model_string_names_what_is_missing() {
    let empty = resolve("", &providers(&["openai"]), false, "--model").expect_err("empty");
    assert_eq!(empty.problem(), "model is empty (from --model)");

    let no_id = resolve("openai/", &providers(&["openai"]), false, "model").expect_err("no id");
    assert!(no_id.problem().contains("no model id"));

    let no_provider =
        resolve("/gpt-5", &providers(&["openai"]), false, "model").expect_err("no provider");
    assert!(no_provider.problem().contains("no provider before the /"));
}

#[test]
fn surrounding_whitespace_is_ignored() {
    let resolved =
        resolve("  openai/gpt-5  ", &providers(&["openai"]), false, "model").expect("resolves");
    assert_eq!(resolved.id, "gpt-5");
}
