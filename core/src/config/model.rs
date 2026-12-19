//! Turning one `model` string into a provider name plus the id sent on the wire.

use std::collections::BTreeMap;

use super::ProviderConfig;
use super::error::ConfigError;

/// A model string after resolution: which configured endpoint, and what to send it.
///
/// Both halves are recorded in `meta.json` and in every `model.request` event, so a
/// session can be replayed against the same endpoint.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedModel {
    /// The `providers.<name>` key this request goes to.
    pub provider: String,
    /// The model id as it goes on the wire, which may itself contain slashes.
    pub id: String,
}

/// Resolve `spec` against the provider names defined so far.
///
/// `source` labels where the string came from (a file path, `$SERVO_MODEL`, or
/// `--model`) so the error can point at the thing to edit. `env_provides` says the
/// environment supplies an endpoint, which is enough to define the provider the
/// model resolves to: `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` can stand in for a
/// `providers.<name>` block.
pub(super) fn resolve(
    spec: &str,
    defined: &BTreeMap<String, ProviderConfig>,
    env_provides: bool,
    source: &str,
) -> Result<ResolvedModel, ConfigError> {
    resolve_with_env_hint(spec, defined, env_provides, source, true)
}

/// Resolve a secondary role's model string.
///
/// `SERVO_BASE_URL` and `SERVO_API_KEY_ENV` can only define the selected default
/// provider, so an undefined provider error for another role instructs the reader
/// to define it in config instead of pointing at variables that cannot help.
pub(super) fn resolve_role(
    spec: &str,
    defined: &BTreeMap<String, ProviderConfig>,
    env_provides: bool,
    source: &str,
) -> Result<ResolvedModel, ConfigError> {
    resolve_with_env_hint(spec, defined, env_provides, source, false)
}

fn resolve_with_env_hint(
    spec: &str,
    defined: &BTreeMap<String, ProviderConfig>,
    env_provides: bool,
    source: &str,
    env_hint: bool,
) -> Result<ResolvedModel, ConfigError> {
    let spec = spec.trim();
    if spec.is_empty() {
        return Err(ConfigError::global(
            format!("model is empty (from {source})"),
            "give it a value, or unset it so the next layer decides",
        ));
    }

    // Split at the first slash: the rest belongs to the model id, because some
    // endpoints namespace their ids (`meta-llama/llama-4`).
    if let Some((provider, id)) = spec.split_once('/') {
        if provider.is_empty() {
            return Err(ConfigError::global(
                format!("model `{spec}` (from {source}) has no provider before the `/`"),
                "write it as <provider>/<model-id>, or as a bare model id",
            ));
        }
        if id.is_empty() {
            return Err(ConfigError::global(
                format!("model `{spec}` (from {source}) names no model id after the `/`"),
                "write it as <provider>/<model-id>",
            ));
        }
        if !defined.contains_key(provider) && !env_provides {
            return Err(undefined(provider, defined, source, env_hint));
        }
        return Ok(ResolvedModel {
            provider: provider.to_owned(),
            id: id.to_owned(),
        });
    }

    let Some(provider) = family(spec) else {
        return Err(ConfigError::global(
            format!("model `{spec}` (from {source}) is a bare id this build cannot place"),
            format!(
                "write it as <provider>/<model-id>, choosing from: {}",
                names(defined)
            ),
        ));
    };

    if !defined.contains_key(provider) && !env_provides {
        return Err(undefined(provider, defined, source, env_hint));
    }
    Ok(ResolvedModel {
        provider: provider.to_owned(),
        id: spec.to_owned(),
    })
}

fn undefined(
    provider: &str,
    defined: &BTreeMap<String, ProviderConfig>,
    source: &str,
    env_hint: bool,
) -> ConfigError {
    let hint = if env_hint {
        format!(
            "add providers.{provider} to ~/.servo/config.json, or set SERVO_BASE_URL and \
             SERVO_API_KEY_ENV, or write model as <provider>/<model-id> naming a defined provider"
        )
    } else {
        format!(
            "add providers.{provider} to ~/.servo/config.json, or write model as \
             <provider>/<model-id> naming a defined provider"
        )
    };
    ConfigError::global(
        format!(
            "model (from {source}) needs provider `{provider}`, which is not defined; defined: {}",
            names(defined)
        ),
        hint,
    )
}

fn names(defined: &BTreeMap<String, ProviderConfig>) -> String {
    match defined.is_empty() {
        true => "none are defined".to_owned(),
        false => defined.keys().cloned().collect::<Vec<_>>().join(", "),
    }
}

/// The provider a bare model id implies.
///
/// A guess only ever has to be right about the family, because a bare id whose
/// family names a provider the user has not defined is an error either way.
pub(super) fn family(model_id: &str) -> Option<&'static str> {
    let id = model_id.trim();
    if id.is_empty() {
        return None;
    }
    let mut chars = id.chars();
    let first = chars.next()?;
    let second = chars.next();

    // `o3`, `o4-mini`: one letter and a digit, no separator.
    if first == 'o' && second.is_some_and(|c| c.is_ascii_digit()) {
        return Some("openai");
    }
    if id.starts_with("gpt-") || id.starts_with("codex-") {
        return Some("openai");
    }
    if ["claude-", "sonnet-", "opus-", "haiku-"]
        .iter()
        .any(|prefix| id.starts_with(prefix))
    {
        return Some("anthropic");
    }
    if id.starts_with("gemini-") {
        return Some("google");
    }
    None
}

#[cfg(test)]
mod tests {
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
                .contains("provider `nope`, which is not defined"),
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
        let error = resolve("llama-4", &providers(&["openai"]), false, "model")
            .expect_err("no family match");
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
            error.problem().contains("provider `anthropic`"),
            "{}",
            error.problem()
        );
    }

    #[test]
    fn an_unplaceable_bare_id_with_no_providers_at_all_says_so() {
        let error =
            resolve("llama-4", &BTreeMap::new(), false, "model").expect_err("nothing defined");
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
        assert!(no_provider.problem().contains("no provider before the `/`"));
    }

    #[test]
    fn surrounding_whitespace_is_ignored() {
        let resolved =
            resolve("  openai/gpt-5  ", &providers(&["openai"]), false, "model").expect("resolves");
        assert_eq!(resolved.id, "gpt-5");
    }
}
