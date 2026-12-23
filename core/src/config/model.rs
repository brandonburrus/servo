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
mod tests;
